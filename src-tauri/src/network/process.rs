//! Запуск системных утилит с таймаутом (macOS/Windows).
//!
//! Часть утилит (например, `dns-sd -B`) работает бесконечно и печатает
//! результаты по мере поступления. Поэтому при таймауте процесс
//! останавливается, но уже накопленный stdout всё равно возвращается.

use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

pub struct CommandRun {
    pub output: Output,
    pub timed_out: bool,
}

pub fn run(cmd: &mut Command, timeout: Duration) -> Result<CommandRun, String> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("не удалось запустить {program}: {e}"))?;

    let started = Instant::now();
    loop {
        match child.try_wait().map_err(|e| format!("{program}: {e}"))? {
            Some(_) => break,
            None if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                let output = child
                    .wait_with_output()
                    .map_err(|e| format!("{program}: {e}"))?;
                return Ok(CommandRun {
                    output,
                    timed_out: true,
                });
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("{program}: {e}"))?;
    Ok(CommandRun {
        output,
        timed_out: false,
    })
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
}
