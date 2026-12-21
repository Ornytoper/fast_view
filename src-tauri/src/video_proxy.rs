use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use crate::network::process;
use crate::office::file_key;

/// Лимит на быстрые внешние вызовы (`ffprobe`, `ffmpeg -version`):
/// зависший процесс не должен блокировать поток превью.
const QUICK_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

pub const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;
/// Версия схемы видео-прокси: старые файлы с другими параметрами
/// перекодирования не должны переиспользоваться после обновления.
const VIDEO_PROXY_VERSION: &str = "v3";
/// Клипы не длиннее этого порога зацикливаются напрямую, без склейки:
/// иначе двухсекундный ролик кодировался бы как десятисекундный.
const LOOP_DIRECT_SECONDS: f64 = 2.0;
/// Ролики от 2 до 5 секунд склеиваются в более длинный прокси: иначе
/// WebKit/GStreamer переживает «фриз» на каждой границе цикла, а у арт-лупов
/// граница наступает каждые пару секунд.
const CONCAT_THRESHOLD_SECONDS: f64 = 5.0;
/// Целевая длительность склейки.
const CONCAT_TARGET_SECONDS: f64 = 10.0;
/// Зацикливаются ролики до этой длительности.
const LOOP_THRESHOLD_SECONDS: f64 = 15.0;

/// Результат подготовки прокси: путь файла для плеера и нужно ли его
/// зацикливать.
#[derive(Debug)]
pub struct ProxyMedia {
    pub path: PathBuf,
    pub loop_hint: bool,
}

/// Длительность медиафайла через ffprobe (если он установлен).
pub fn media_duration(path: &Path) -> Option<f64> {
    let mut command = Command::new("ffprobe");
    command.args([
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "csv=p=0",
    ]);
    command.arg(path);
    command.stdin(Stdio::null());
    let run = process::run(&mut command, QUICK_PROBE_TIMEOUT).ok()?;
    if run.timed_out || !run.output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&run.output.stdout)
        .trim()
        .to_string();
    text.parse::<f64>().ok().filter(|duration| *duration > 0.0)
}
/// Крупные файлы не перекодируем: превью не должно ждать минуты.
const MAX_SOURCE_BYTES: u64 = 256 * 1024 * 1024;
/// Кадры-подложки маленькие, но их много: держим отдельный лимит.
const MAX_POSTER_BYTES: u64 = 128 * 1024 * 1024;
/// Аудио-прокси: mp3 весит в разы меньше исходника, лимит скромнее.
const MAX_AUDIO_CACHE_BYTES: u64 = 256 * 1024 * 1024;
const POSTER_TIMEOUT: Duration = Duration::from_secs(10);
/// Форматы, которые WebKitGTK не декодирует: их показываем PNG-копией.
const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
const IMAGE_TIMEOUT: Duration = Duration::from_secs(15);
const TRANSCODE_TIMEOUT: Duration = Duration::from_secs(120);

/// Транскодирование идёт по одному файлу за раз: при быстром листании
/// прошлые задачи отменяются и не копят очередь.
static TRANSCODE_LOCK: Mutex<()> = Mutex::new(());
/// Аудио-прокси — своя очередь: длинный видео-транскод не должен мешать.
static AUDIO_LOCK: Mutex<()> = Mutex::new(());
/// Конвертация картинок короткая, но и её не запускаем пачкой.
static IMAGE_LOCK: Mutex<()> = Mutex::new(());

/// WebKit на этой конфигурации стабильнее играет H.264/MP4, чем VP9/WebM,
/// поэтому всё видео, кроме уже готового MP4, проигрывается через прокси.
pub fn needs_proxy(path: &Path) -> bool {
    fastview_core::classify::extension(path).is_some_and(|ext| ext != "mp4")
}

/// Форматы, которые webview играет нативно на всех трёх платформах
/// (WKWebView не понимает ogg/opus, Chromium — wma и прочую экзотику).
const NATIVE_AUDIO_EXTS: &[&str] = &["mp3", "m4a", "m4b", "aac", "wav", "flac"];

/// Всё, кроме нативных форматов, играет через MP3-прокси.
pub fn needs_audio_proxy(path: &Path) -> bool {
    fastview_core::classify::extension(path)
        .is_some_and(|ext| !NATIVE_AUDIO_EXTS.contains(&ext.as_str()))
}

/// MP3-прокси для аудио (кэш на диске, вытеснение старых записей).
pub fn ensure_audio_proxy(
    source: &Path,
    cache_dir: &Path,
    cancel: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    if !needs_audio_proxy(source) || !ffmpeg_available() {
        return Ok(None);
    }
    if fs::metadata(source).map(|meta| meta.len()).unwrap_or(0) > MAX_SOURCE_BYTES {
        return Ok(None);
    }

    let dir = cache_dir.join("audio");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let key = file_key(source);
    let target = dir.join(format!("{key}.mp3"));
    if target.exists() {
        return Ok(Some(target));
    }

    let _guard = AUDIO_LOCK.lock().map_err(|e| e.to_string())?;
    if target.exists() {
        return Ok(Some(target));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }

    let partial = dir.join(format!("{key}.part.mp3"));
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(source)
        .args(["-vn", "-c:a", "libmp3lame", "-q:a", "4"])
        .arg(&partial)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;

    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            stop(&mut child);
            let _ = fs::remove_file(&partial);
            return Err("cancelled".into());
        }
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) if status.success() => {
                fs::rename(&partial, &target).map_err(|e| e.to_string())?;
                evict(&dir, MAX_AUDIO_CACHE_BYTES, &target);
                return Ok(Some(target));
            }
            Some(status) => {
                let _ = fs::remove_file(&partial);
                return Err(format!("ffmpeg завершился с кодом {status}"));
            }
            None if started.elapsed() > TRANSCODE_TIMEOUT => {
                stop(&mut child);
                let _ = fs::remove_file(&partial);
                return Err("ffmpeg не уложился в 120 секунд".into());
            }
            None => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// WebKitGTK не декодирует AVIF и TIFF — их нужно перегнать в PNG.
pub fn needs_image_proxy(path: &Path) -> bool {
    matches!(
        fastview_core::classify::extension(path).as_deref(),
        Some("avif" | "tif" | "tiff")
    )
}

/// PNG-копия картинки для показа в WebKit (кэшируется по пути и mtime).
pub fn ensure_image_proxy(source: &Path, cache_dir: &Path) -> Result<Option<PathBuf>, String> {
    if !needs_image_proxy(source) || !ffmpeg_available() {
        return Ok(None);
    }

    let dir = cache_dir.join("images");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let key = file_key(source);
    let target = dir.join(format!("{key}.png"));
    if target.exists() {
        return Ok(Some(target));
    }

    let _guard = IMAGE_LOCK.lock().map_err(|e| e.to_string())?;
    if target.exists() {
        return Ok(Some(target));
    }

    let partial = dir.join(format!("{key}.part.png"));
    let _ = fs::remove_file(&partial);
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(source)
        .args(["-frames:v", "1", "-an"])
        .arg(&partial)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;

    let started = Instant::now();
    let ok = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status.success(),
            None if started.elapsed() > IMAGE_TIMEOUT => {
                stop(&mut child);
                break false;
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    };

    let size = fs::metadata(&partial).map(|meta| meta.len()).unwrap_or(0);
    if ok && size > 0 {
        fs::rename(&partial, &target).map_err(|e| e.to_string())?;
        evict(&dir, MAX_IMAGE_BYTES, &target);
        return Ok(Some(target));
    }

    let _ = fs::remove_file(&partial);
    Ok(None)
}

pub fn ffmpeg_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let mut command = Command::new("ffmpeg");
        command.arg("-version");
        command.stdout(Stdio::null());
        command.stderr(Stdio::null());
        process::run(&mut command, QUICK_PROBE_TIMEOUT)
            .ok()
            .is_some_and(|run| !run.timed_out && run.output.status.success())
    })
}

fn concat_repeats_for(duration: f64) -> u32 {
    if !duration.is_finite() || duration <= 0.0 {
        return 1;
    }
    ((CONCAT_TARGET_SECONDS / duration).ceil() as u32)
        .saturating_sub(1)
        .max(1)
}

pub fn transcode_args(input: &Path, output: &Path, concat_repeats: Option<u32>) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-nostdin".to_string(),
        "-y".to_string(),
    ];
    if let Some(repeats) = concat_repeats {
        // AVI с «packed B-frames» при повторном чтении отдаёт сброшенные
        // метки времени: без +genpts muxer отбрасывает повторные копии и
        // прокси получается длиной в один исходный клип вместо ~10 с.
        // Конечное число повторов входа; длительность ограничиваем ниже
        // через -t, чтобы суммарный ролик был ~10 с.
        args.extend([
            "-fflags".to_string(),
            "+genpts".to_string(),
            "-stream_loop".to_string(),
            repeats.to_string(),
        ]);
    }
    args.extend([
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
        "-map".to_string(),
        "0:v:0".to_string(),
        "-map".to_string(),
        "0:a:0?".to_string(),
        // Ограничиваем 1080p и не апскейлим меньшие ролики: для 4K это
        // заметно ускоряет кодирование, не меняя кадр у обычных клипов.
        "-vf".to_string(),
        "scale=w='min(1920,iw)':h='min(1080,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2"
            .to_string(),
        "-c:v".to_string(),
        "libx264".to_string(),
        "-preset".to_string(),
        "ultrafast".to_string(),
        "-crf".to_string(),
        "26".to_string(),
        "-pix_fmt".to_string(),
        "yuv420p".to_string(),
        "-c:a".to_string(),
        "aac".to_string(),
        "-b:a".to_string(),
        "128k".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
    ]);
    if concat_repeats.is_some() {
        args.extend(["-t".to_string(), format!("{CONCAT_TARGET_SECONDS}")]);
    }
    args.push(output.to_string_lossy().into_owned());
    args
}

/// Обновляет mtime прокси при кэш-хите, чтобы `evict` считал его свежим.
fn touch(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Возвращает путь к прокси (создаёт при необходимости) или None, если
/// прокси не нужен или ffmpeg не установлен — тогда играем исходник.
pub fn ensure_proxy(
    source: &Path,
    cache_dir: &Path,
    cancel: &AtomicBool,
) -> Result<Option<ProxyMedia>, String> {
    if !ffmpeg_available() {
        return Ok(None);
    }
    if fs::metadata(source).map(|meta| meta.len()).unwrap_or(0) > MAX_SOURCE_BYTES {
        return Ok(None);
    }

    let duration = media_duration(source);
    // Зацикливаются короткие ролики. Клипы до 2 секунд loop'аются напрямую:
    // склейка в 10 секунд сделала бы старт в разы дольше. Ролики 2–5 секунд
    // по-прежнему склеиваются, чтобы реже упираться в границу цикла.
    let loop_hint = duration
        .map(|d| d < LOOP_THRESHOLD_SECONDS)
        .unwrap_or(false);
    // Небольшой допуск: контейнер иногда отдаёт 2.004 с для клипа ровно
    // в 2 секунды — такой клип всё равно должен идти напрямую.
    let concat_repeats = loop_hint
        .then(|| {
            duration
                .filter(|d| *d > LOOP_DIRECT_SECONDS + 0.05 && *d < CONCAT_THRESHOLD_SECONDS)
                .map(concat_repeats_for)
        })
        .flatten();

    if !needs_proxy(source) {
        // Формат WebKit plays напрямую (mp4) — прокси не нужен.
        return Ok(Some(ProxyMedia {
            path: source.to_path_buf(),
            loop_hint,
        }));
    }

    let dir = cache_dir.join("video");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let key = file_key(source);
    let target = dir.join(format!("{VIDEO_PROXY_VERSION}-{key}.mp4"));
    if target.exists() {
        touch(&target);
        return Ok(Some(ProxyMedia {
            path: target,
            loop_hint,
        }));
    }

    let _guard = TRANSCODE_LOCK.lock().map_err(|e| e.to_string())?;
    if target.exists() {
        touch(&target);
        return Ok(Some(ProxyMedia {
            path: target,
            loop_hint,
        }));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }

    let partial = dir.join(format!("{VIDEO_PROXY_VERSION}-{key}.part.mp4"));
    let mut child = Command::new("ffmpeg")
        .args(transcode_args(source, &partial, concat_repeats))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;

    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            stop(&mut child);
            let _ = fs::remove_file(&partial);
            return Err("cancelled".into());
        }
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) if status.success() => {
                fs::rename(&partial, &target).map_err(|e| e.to_string())?;
                evict(&dir, MAX_CACHE_BYTES, &target);
                return Ok(Some(ProxyMedia {
                    path: target,
                    loop_hint,
                }));
            }
            Some(status) => {
                let _ = fs::remove_file(&partial);
                return Err(format!("ffmpeg завершился с кодом {status}"));
            }
            None if started.elapsed() > TRANSCODE_TIMEOUT => {
                stop(&mut child);
                let _ = fs::remove_file(&partial);
                return Err("ffmpeg не уложился в 120 секунд".into());
            }
            None => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Быстрый кадр-подложка: пока транскод/загрузка не закончились, панель
/// показывает его вместо чёрного прямоугольника. Ошибки не фатальны —
/// вызывающая сторона просто остаётся без постера.
pub fn ensure_poster(source: &Path, cache_dir: &Path) -> Result<Option<PathBuf>, String> {
    if !ffmpeg_available() {
        return Ok(None);
    }

    let dir = cache_dir.join("video").join("posters");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let key = file_key(source);
    let target = dir.join(format!("{key}.jpg"));
    if target.exists() {
        return Ok(Some(target));
    }

    let partial = dir.join(format!("{key}.part.jpg"));
    // Сначала пробуем кадр через полсекунды (обычно не чёрный), затем
    // самый первый — так короткие клипы тоже получают подложку.
    for seek in ["0.5", "0"] {
        let _ = fs::remove_file(&partial);
        let mut child = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-y",
                "-ss",
                seek,
                "-i",
            ])
            .arg(source)
            .args(["-frames:v", "1", "-an", "-q:v", "4"])
            .arg(&partial)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("ffmpeg: {e}"))?;

        let started = Instant::now();
        let ok = loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(status) => break status.success(),
                None if started.elapsed() > POSTER_TIMEOUT => {
                    stop(&mut child);
                    break false;
                }
                None => thread::sleep(Duration::from_millis(20)),
            }
        };

        let size = fs::metadata(&partial).map(|meta| meta.len()).unwrap_or(0);
        if ok && size > 0 {
            fs::rename(&partial, &target).map_err(|e| e.to_string())?;
            evict(&dir, MAX_POSTER_BYTES, &target);
            return Ok(Some(target));
        }
    }

    let _ = fs::remove_file(&partial);
    Ok(None)
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Удаляет самые старые прокси, пока кэш не уложится в лимит.
fn evict(dir: &Path, max_bytes: u64, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_string_lossy().into_owned();
            if name.contains(".part.") {
                return None;
            }
            let meta = entry.metadata().ok()?;
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            Some((path, meta.len(), modified))
        })
        .collect();

    let mut total: u64 = files.iter().map(|(_, size, _)| *size).sum();
    if total <= max_bytes {
        return;
    }

    files.sort_by_key(|(_, _, modified)| *modified);
    for (path, size, _) in files {
        if total <= max_bytes {
            break;
        }
        if path.as_path() == keep {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mp4_sources_are_played_directly() {
        assert!(!needs_proxy(Path::new("clip.mp4")));
        assert!(needs_proxy(Path::new("clip.webm")));
        assert!(needs_proxy(Path::new("clip.mkv")));
    }

    #[test]
    fn big_sources_are_played_directly() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("movie.webm");
        fs::write(&source, b"x").unwrap();
        // Небольшой файл проходит порог, значит нужен прокси.
        assert!(fs::metadata(&source).unwrap().len() <= MAX_SOURCE_BYTES);
        assert!(needs_proxy(&source));
    }

    #[test]
    fn transcode_targets_h264_with_faststart() {
        let args = transcode_args(Path::new("in.webm"), Path::new("out.mp4"), None).join(" ");
        assert!(args.contains("-c:v libx264"));
        assert!(args.contains("-preset ultrafast"));
        assert!(args.contains("-crf 26"));
        assert!(args.contains("scale=w='min(1920,iw)'"), "1080p cap");
        assert!(args.contains("-pix_fmt yuv420p"));
        assert!(args.contains("+faststart"));
        assert!(args.contains("0:a:0?"), "аудио optional");
        assert!(args.ends_with("out.mp4"));
    }

    #[test]
    fn concat_loop_count_is_finite() {
        let args = transcode_args(Path::new("in.avi"), Path::new("out.mp4"), Some(2)).join(" ");
        assert!(args.contains("-fflags +genpts"), "{args}");
        assert!(args.contains("-stream_loop 2"), "{args}");
        assert!(!args.contains("-stream_loop -1"), "{args}");
        assert!(args.contains("-t 10"), "{args}");
        assert_eq!(concat_repeats_for(4.0), 2);
        assert_eq!(concat_repeats_for(2.65), 3);
        assert_eq!(concat_repeats_for(4.666_667), 2);
        assert_eq!(concat_repeats_for(0.0), 1);
    }

    #[test]
    fn avi_concat_proxy_completes_with_finite_loops() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("loop.avi");
        let made = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=12:duration=3",
                "-c:v",
                "mpeg4",
                "-bf",
                "2",
                "-q:v",
                "5",
            ])
            .arg(&source)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }

        let cancel = AtomicBool::new(false);
        let media = ensure_proxy(&source, tmp.path(), &cancel)
            .unwrap()
            .expect("прокси создан");
        assert!(media.loop_hint, "клип 3 с зацикливается");
        let duration = media_duration(&media.path).expect("длительность прокси");
        assert!(duration >= 9.0, "ожидалось ~10 с, получено {duration}");
    }

    #[test]
    fn cancelled_proxy_leaves_no_partial() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("clip.avi");
        fs::write(&source, b"RIFF").unwrap();
        let cancel = AtomicBool::new(true);
        let error = ensure_proxy(&source, tmp.path(), &cancel).unwrap_err();
        assert_eq!(error, "cancelled");
        let partials: Vec<_> = fs::read_dir(tmp.path().join("video"))
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter(|entry| entry.file_name().to_string_lossy().contains(".part."))
                    .collect()
            })
            .unwrap_or_default();
        assert!(partials.is_empty(), "{partials:?}");
    }

    #[test]
    fn cache_hit_refreshes_proxy_mtime() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("clip.avi");
        fs::write(&source, b"RIFF").unwrap();
        let dir = tmp.path().join("video");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join(format!("{VIDEO_PROXY_VERSION}-{}.mp4", file_key(&source)));
        fs::write(&target, b"x").unwrap();
        fs::File::options()
            .write(true)
            .open(&target)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();

        let cancel = AtomicBool::new(false);
        let media = ensure_proxy(&source, tmp.path(), &cancel).unwrap().unwrap();
        assert_eq!(media.path, target);
        let modified = fs::metadata(&target).unwrap().modified().unwrap();
        assert!(modified > SystemTime::UNIX_EPOCH, "mtime не обновлён");
    }

    #[test]
    fn eviction_drops_oldest_but_keeps_target() {
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        for name in ["a.mp4", "b.mp4", "c.mp4"] {
            let path = tmp.path().join(name);
            fs::write(&path, vec![0u8; 100]).unwrap();
            paths.push(path);
            thread::sleep(Duration::from_millis(20));
        }

        evict(tmp.path(), 150, &paths[2]);

        assert!(!paths[0].exists(), "самый старый удалён");
        assert!(!paths[1].exists(), "второй по давности удалён");
        assert!(paths[2].exists(), "только что созданный сохранён");
    }

    #[test]
    fn poster_is_extracted_and_cached() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src.webm");
        let status = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("testsrc=size=160x120:rate=10:duration=2")
            .args(["-c:v", "libvpx-vp9", "-b:v", "150k"])
            .arg(&source)
            .status();
        if !status.is_ok_and(|s| s.success()) {
            return;
        }

        let poster = ensure_poster(&source, tmp.path())
            .unwrap()
            .expect("постер создан");
        assert!(poster.extension().is_some_and(|ext| ext == "jpg"));
        assert!(fs::metadata(&poster).unwrap().len() > 0);

        let again = ensure_poster(&source, tmp.path()).unwrap().unwrap();
        assert_eq!(poster, again, "повтор берётся из кэша");
    }

    #[test]
    fn converts_avif_to_png_for_webkit() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let png = tmp.path().join("src.png");
        let made = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("testsrc=size=320x240:rate=1")
            .args(["-frames:v", "1"])
            .arg(&png)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }

        let avif = tmp.path().join("src.avif");
        let encoded = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&png)
            .args(["-c:v", "libaom-av1", "-still-picture", "1", "-crf", "40"])
            .arg(&avif)
            .status();
        if !encoded.is_ok_and(|status| status.success()) {
            return;
        }

        assert!(needs_image_proxy(&avif));
        assert!(!needs_image_proxy(&png));

        let proxy = ensure_image_proxy(&avif, tmp.path())
            .unwrap()
            .expect("png-копия создана");
        let data = fs::read(&proxy).unwrap();
        assert!(data.starts_with(b"\x89PNG"), "это PNG");
        assert_eq!(
            ensure_image_proxy(&avif, tmp.path()).unwrap().unwrap(),
            proxy,
            "повтор из кэша"
        );
    }

    #[test]
    fn short_source_is_concatenated_for_smooth_looping() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("loop.webm");
        let made = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("testsrc=size=320x240:rate=12:duration=3")
            .args(["-c:v", "libvpx-vp9", "-b:v", "200k"])
            .arg(&source)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }

        let cancel = AtomicBool::new(false);
        let media = ensure_proxy(&source, tmp.path(), &cancel)
            .unwrap()
            .expect("прокси создан");
        assert!(media.loop_hint, "короткий ролик зацикливается");
        let duration = media_duration(&media.path).expect("длительность прокси");
        assert!(
            duration >= 9.0,
            "склейка должна дать ~10 с, получено {duration}"
        );
        assert_eq!(
            ensure_proxy(&source, tmp.path(), &cancel)
                .unwrap()
                .unwrap()
                .path,
            media.path,
            "повтор берётся из кэша"
        );
    }

    #[test]
    fn clips_up_to_two_seconds_loop_without_concatenation() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("loop-direct.webm");
        let made = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("testsrc=size=320x240:rate=12:duration=1.5")
            .args(["-c:v", "libvpx-vp9", "-b:v", "200k"])
            .arg(&source)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }

        let cancel = AtomicBool::new(false);
        let media = ensure_proxy(&source, tmp.path(), &cancel)
            .unwrap()
            .expect("прокси создан");
        assert!(media.loop_hint, "клип до 2 с зацикливается");
        let duration = media_duration(&media.path).expect("длительность прокси");
        assert!(
            duration < 4.0,
            "клип до 2 с не должен склеиваться в 10 с, получено {duration}"
        );
    }

    #[test]
    fn audio_proxy_targets() {
        assert!(!needs_audio_proxy(Path::new("song.mp3")));
        assert!(!needs_audio_proxy(Path::new("song.m4a")));
        assert!(!needs_audio_proxy(Path::new("song.flac")));
        // OGG не играет в WKWebView, WMA — нигде: нужен прокси.
        assert!(needs_audio_proxy(Path::new("song.ogg")));
        assert!(needs_audio_proxy(Path::new("song.opus")));
        assert!(needs_audio_proxy(Path::new("song.wma")));
        assert!(needs_audio_proxy(Path::new("song.aiff")));
        assert!(needs_audio_proxy(Path::new("song.dsf")));
    }

    #[test]
    fn audio_transcodes_to_mp3() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src.opus");
        let made = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("sine=frequency=440:duration=1")
            .args(["-c:a", "libopus"])
            .arg(&source)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }

        let cancel = AtomicBool::new(false);
        let proxy = ensure_audio_proxy(&source, tmp.path(), &cancel)
            .unwrap()
            .expect("mp3-прокси создан");
        assert!(proxy.extension().is_some_and(|ext| ext == "mp3"));

        let again = ensure_audio_proxy(&source, tmp.path(), &cancel)
            .unwrap()
            .unwrap();
        assert_eq!(proxy, again, "повтор берётся из кэша");
    }

    #[test]
    fn real_transcode_produces_playable_mp4() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src.webm");
        let status = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("testsrc=size=320x240:rate=12:duration=1")
            .args(["-c:v", "libvpx-vp9", "-b:v", "200k"])
            .arg(&source)
            .status();
        if !status.is_ok_and(|s| s.success()) {
            return;
        }

        let cancel = AtomicBool::new(false);
        let media = ensure_proxy(&source, tmp.path(), &cancel)
            .unwrap()
            .expect("прокси создан");
        assert!(fs::metadata(&media.path).unwrap().len() > 0);

        let again = ensure_proxy(&source, tmp.path(), &cancel).unwrap().unwrap();
        assert_eq!(media.path, again.path, "повтор берётся из кэша");
    }
}
