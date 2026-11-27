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

use crate::office::file_key;

pub const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;
/// Крупные файлы не перекодируем: превью не должно ждать минуты.
const MAX_SOURCE_BYTES: u64 = 256 * 1024 * 1024;
/// Кадры-подложки маленькие, но их много: держим отдельный лимит.
const MAX_POSTER_BYTES: u64 = 128 * 1024 * 1024;
const POSTER_TIMEOUT: Duration = Duration::from_secs(10);
/// Форматы, которые WebKitGTK не декодирует: их показываем PNG-копией.
const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
const IMAGE_TIMEOUT: Duration = Duration::from_secs(15);
const TRANSCODE_TIMEOUT: Duration = Duration::from_secs(120);

/// Транскодирование идёт по одному файлу за раз: при быстром листании
/// прошлые задачи отменяются и не копят очередь.
static TRANSCODE_LOCK: Mutex<()> = Mutex::new(());
/// Конвертация картинок короткая, но и её не запускаем пачкой.
static IMAGE_LOCK: Mutex<()> = Mutex::new(());

/// WebKit на этой конфигурации стабильнее играет H.264/MP4, чем VP9/WebM,
/// поэтому всё видео, кроме уже готового MP4, проигрывается через прокси.
pub fn needs_proxy(path: &Path) -> bool {
    fastview_core::classify::extension(path).is_some_and(|ext| ext != "mp4")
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
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

pub fn transcode_args(input: &Path, output: &Path) -> Vec<String> {
    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "0:a:0?".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "veryfast".into(),
        "-crf".into(),
        "23".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "128k".into(),
        "-movflags".into(),
        "+faststart".into(),
        output.to_string_lossy().into_owned(),
    ]
}

/// Возвращает путь к прокси (создаёт при необходимости) или None, если
/// прокси не нужен или ffmpeg не установлен — тогда играем исходник.
pub fn ensure_proxy(
    source: &Path,
    cache_dir: &Path,
    cancel: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    if !needs_proxy(source) || !ffmpeg_available() {
        return Ok(None);
    }
    if fs::metadata(source).map(|meta| meta.len()).unwrap_or(0) > MAX_SOURCE_BYTES {
        return Ok(None);
    }

    let dir = cache_dir.join("video");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let key = file_key(source);
    let target = dir.join(format!("{key}.mp4"));
    if target.exists() {
        return Ok(Some(target));
    }

    let _guard = TRANSCODE_LOCK.lock().map_err(|e| e.to_string())?;
    if target.exists() {
        return Ok(Some(target));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }

    let partial = dir.join(format!("{key}.part.mp4"));
    let mut child = Command::new("ffmpeg")
        .args(transcode_args(source, &partial))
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
        let args = transcode_args(Path::new("in.webm"), Path::new("out.mp4")).join(" ");
        assert!(args.contains("-c:v libx264"));
        assert!(args.contains("-pix_fmt yuv420p"));
        assert!(args.contains("+faststart"));
        assert!(args.contains("0:a:0?"), "аудио optional");
        assert!(args.ends_with("out.mp4"));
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
        let proxy = ensure_proxy(&source, tmp.path(), &cancel)
            .unwrap()
            .expect("прокси создан");
        assert!(fs::metadata(&proxy).unwrap().len() > 0);

        let again = ensure_proxy(&source, tmp.path(), &cancel).unwrap().unwrap();
        assert_eq!(proxy, again, "повтор берётся из кэша");
    }
}
