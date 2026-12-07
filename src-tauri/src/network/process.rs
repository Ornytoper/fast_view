//! Запуск системных утилит с таймаутом (macOS/Windows).
//!
//! Часть утилит (например, `dns-sd -B`) работает бесконечно и печатает
//! результаты по мере поступления. Поэтому при таймауте процесс
//! останавливается, но уже накопленный stdout всё равно возвращается.
//!
//! Вывод каждой пайпы ограничен MAX_OUTPUT_BYTES: враждебный сервер не
//! должен через гигантский вывод утилиты раздуть память процесса. Лимит
//! применяется к накопленному выводу и не мешает таймауту возвращать
//! частичный результат.

use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Максимальный объём stdout/stderr одной команды: дальше чтение
/// обрывается и возвращается ошибка (защита от гигантского вывода).
const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

/// Сколько жать закрытие пайп после выхода процесса: сын, унаследовавший
/// stdout, может держать его открытым — вечно ждать нельзя.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Размер куска чтения пайпы.
const CHUNK_SIZE: usize = 8 * 1024;

#[derive(Debug)]
pub struct CommandRun {
    pub output: Output,
    pub timed_out: bool,
}

/// Читатель одной пайпы: копит вывод в общий буфер с лимитом
/// MAX_OUTPUT_BYTES и флаг переполнения.
struct PipeReader {
    buffer: Arc<Mutex<Vec<u8>>>,
    overflow: Arc<AtomicBool>,
    /// Сигнал «чтение закончено» (EOF, ошибка пайпы или лимит).
    done: mpsc::Receiver<()>,
}

pub fn run(cmd: &mut Command, timeout: Duration) -> Result<CommandRun, String> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("не удалось запустить {program}: {e}"))?;

    let stdout = child.stdout.take().expect("stdout назначен piped");
    let stderr = child.stderr.take().expect("stderr назначен piped");
    let stdout_reader = spawn_reader(stdout);
    let stderr_reader = spawn_reader(stderr);

    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        // Лимит вывода превышен — обрываем команду и сообщаем вызывающему
        // (читатели уже перестали наполнять буферы).
        if stdout_reader.overflow.load(Ordering::Relaxed)
            || stderr_reader.overflow.load(Ordering::Relaxed)
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err("вывод команды слишком большой".into());
        }
        match child.try_wait().map_err(|e| format!("{program}: {e}"))? {
            Some(status) => break status,
            None if started.elapsed() >= timeout => {
                timed_out = true;
                let _ = child.kill();
                break child.wait().map_err(|e| format!("{program}: {e}"))?;
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };

    // Дренаж с дедлайном: если сын унаследовал пайпу, EOF может не прийти —
    // берём накопленное и не виснем вечно.
    let stdout = collect_output(&stdout_reader);
    let stderr = collect_output(&stderr_reader);
    if stdout.1 || stderr.1 {
        return Err("вывод команды слишком большой".into());
    }

    Ok(CommandRun {
        output: Output {
            status,
            stdout: stdout.0,
            stderr: stderr.0,
        },
        timed_out,
    })
}

fn spawn_reader(pipe: impl Read + Send + 'static) -> PipeReader {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let overflow = Arc::new(AtomicBool::new(false));
    let (sender, done) = mpsc::channel();

    let shared = Arc::clone(&buffer);
    let flag = Arc::clone(&overflow);
    std::thread::spawn(move || {
        let mut pipe = pipe;
        let mut chunk = [0u8; CHUNK_SIZE];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break, // EOF или ошибка пайпы
                Ok(read) => {
                    // Блокировку берём на кусок: читатель не должен держать
                    // её, пока заблокирован на read.
                    let mut buf = shared.lock().unwrap_or_else(|e| e.into_inner());
                    buf.extend_from_slice(&chunk[..read]);
                    let overflowed = buf.len() > MAX_OUTPUT_BYTES;
                    drop(buf);
                    if overflowed {
                        flag.store(true, Ordering::Relaxed);
                        break; // Лимит превышен — читаем дальше не надо.
                    }
                }
            }
        }
        let _ = sender.send(());
    });

    PipeReader {
        buffer,
        overflow,
        done,
    }
}

/// Забирает содержимое пайпы после выхода процесса: ждёт читателя не дольше
/// DRAIN_TIMEOUT, затем берёт что накопилось (второй элемент — флаг
/// переполнения).
fn collect_output(reader: &PipeReader) -> (Vec<u8>, bool) {
    let _ = reader.done.recv_timeout(DRAIN_TIMEOUT);
    let mut buf = reader.buffer.lock().unwrap_or_else(|e| e.into_inner());
    (
        std::mem::take(&mut *buf),
        reader.overflow.load(Ordering::Relaxed),
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn collects_output() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "printf hello"]);
        let run = run(&mut cmd, Duration::from_secs(5)).unwrap();
        assert!(!run.timed_out);
        assert_eq!(run.output.stdout, b"hello");
    }

    #[test]
    fn timeout_keeps_partial_output() {
        let mut cmd = Command::new("sh");
        // exec: sleep должен стать самим процессом, иначе kill оставит
        // дочерний sleep держать pipe открытым и тест ждал бы 5 секунд.
        cmd.args(["-c", "printf part; exec sleep 5"]);
        let run = run(&mut cmd, Duration::from_millis(200)).unwrap();
        assert!(run.timed_out, "процесс должен быть остановлен по таймауту");
        assert_eq!(run.output.stdout, b"part");
    }

    #[test]
    fn oversized_output_is_rejected() {
        // 9 МБ вывода при лимите 8 МБ: чтение обрывается, возвращается
        // ошибка, процесс не виснет.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "yes | head -c 9000000"]);
        let error = run(&mut cmd, Duration::from_secs(30)).unwrap_err();
        assert!(
            error.contains("слишком большой"),
            "ожидали ошибку лимита, получили: {error}"
        );
    }

    #[test]
    fn drain_deadline_survives_grandchild_holder() {
        // Внук унаследовал stdout и держит его открытым после смерти
        // родителя: дренаж не должен висеть вечно, накопленный вывод
        // всё равно возвращается.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "printf part; sleep 3 & exit 0"]);
        let run = run(&mut cmd, Duration::from_secs(10)).unwrap();
        assert!(!run.timed_out);
        assert_eq!(run.output.stdout, b"part");
    }
}
