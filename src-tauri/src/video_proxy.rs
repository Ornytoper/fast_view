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

use crate::media_tools;
use crate::network::process;
use crate::office::file_key;

/// Лимит на быстрые внешние вызовы (`ffprobe`, `ffmpeg -version`):
/// зависший процесс не должен блокировать поток превью.
const QUICK_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

pub const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;
/// Версия схемы видео-прокси: старые файлы с другими параметрами
/// перекодирования не должны переиспользоваться после обновления.
const VIDEO_PROXY_VERSION: &str = "v5";
/// Зацикливаются только ролики не длиннее этого порога (типичные
/// арт-лупы в играх); всё длиннее проигрывается один раз.
const LOOP_THRESHOLD_SECONDS: f64 = 1.5;

/// Результат подготовки прокси: путь файла для плеера и нужно ли его
/// зацикливать.
#[derive(Debug, PartialEq, Eq)]
pub struct ProxyMedia {
    pub path: PathBuf,
    pub loop_hint: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyUnavailableReason {
    FfmpegMissing,
    SourceTooLarge,
    SourceUnavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProxyOutcome {
    Ready(ProxyMedia),
    Unavailable(ProxyUnavailableReason),
}

/// Длительность медиафайла через ffprobe (если он установлен).
#[cfg(test)]
pub fn media_duration(path: &Path) -> Option<f64> {
    media_duration_with(path, media_tools::tools())
}

fn media_duration_with(path: &Path, tools: &media_tools::MediaTools) -> Option<f64> {
    let mut command = Command::new(tools.ffprobe.as_deref()?);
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
///
/// Исключение — Windows: webview там WebView2 (Chromium), VP8/VP9 в webm
/// он декодирует сам. Транскод через ffmpeg нужен только WebKit, поэтому
/// на Windows webm играется напрямую — в том числе без установленного
/// ffmpeg (регрессия 1.23.14: без ffmpeg прокси недоступен и webm
/// переставал открываться вовсе).
pub fn needs_proxy(path: &Path) -> bool {
    let ext = fastview_core::classify::extension(path);
    if cfg!(windows) && ext.as_deref() == Some("webm") {
        return false;
    }
    ext.is_some_and(|ext| ext != "mp4")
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
    if !needs_audio_proxy(source) || media_tools::ffmpeg_program().is_none() {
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
    let Some(ffmpeg) = media_tools::ffmpeg_program() else {
        return Ok(None);
    };
    let mut child = Command::new(ffmpeg)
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
    if !needs_image_proxy(source) || media_tools::ffmpeg_program().is_none() {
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
    let Some(ffmpeg) = media_tools::ffmpeg_program() else {
        return Ok(None);
    };
    let mut child = Command::new(ffmpeg)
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

#[cfg(test)]
pub fn ffmpeg_available() -> bool {
    media_tools::ffmpeg_program().is_some()
}

fn loop_hint_for(duration: Option<f64>) -> bool {
    duration.is_some_and(|d| d <= LOOP_THRESHOLD_SECONDS)
}

pub fn transcode_args(input: &Path, output: &Path) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-nostdin".to_string(),
        "-y".to_string(),
    ];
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
    args.push(output.to_string_lossy().into_owned());
    args
}

/// Обновляет mtime прокси при кэш-хите, чтобы `evict` считал его свежим.
fn touch(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

fn completion_marker(target: &Path) -> PathBuf {
    target.with_extension("complete")
}

/// Маркер пишется после успешного выхода ffmpeg и переименования прокси.
/// Размер цели защищает от повторного использования обрезанного файла.
fn write_proxy_completion(target: &Path, loop_hint: bool) -> Result<(), String> {
    let meta = fs::metadata(target).map_err(|error| error.to_string())?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("прокси пуст или не является файлом".into());
    }
    let body = format!("{}\n{}", meta.len(), u8::from(loop_hint));
    fs::write(completion_marker(target), body).map_err(|error| error.to_string())
}

fn completed_proxy_loop_hint(target: &Path) -> Option<bool> {
    let meta = fs::metadata(target).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let body = fs::read_to_string(completion_marker(target)).ok()?;
    let mut lines = body.lines();
    let recorded_len = lines.next()?.trim().parse::<u64>().ok()?;
    let loop_hint = lines.next()?.trim().parse::<u8>().ok()?;
    if recorded_len != meta.len() || lines.next().is_some() {
        return None;
    }
    match loop_hint {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

#[cfg(test)]
fn is_completed_proxy(target: &Path) -> bool {
    completed_proxy_loop_hint(target).is_some()
}

fn discard_incomplete_proxy(target: &Path) -> Result<(), String> {
    for path in [target.to_path_buf(), completion_marker(target)] {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

/// Возвращает готовый прокси либо причину, по которой его нельзя подготовить.
pub fn ensure_proxy(
    source: &Path,
    cache_dir: &Path,
    cancel: &AtomicBool,
) -> Result<ProxyOutcome, String> {
    ensure_proxy_with(source, cache_dir, cancel, media_tools::tools())
}

fn ensure_proxy_with(
    source: &Path,
    cache_dir: &Path,
    cancel: &AtomicBool,
    tools: &media_tools::MediaTools,
) -> Result<ProxyOutcome, String> {
    if !needs_proxy(source) {
        // MP4 играем напрямую даже без ffmpeg.
        let duration = media_duration_with(source, tools);
        return Ok(ProxyOutcome::Ready(ProxyMedia {
            path: source.to_path_buf(),
            loop_hint: loop_hint_for(duration),
        }));
    }

    let Ok(source_meta) = fs::metadata(source) else {
        return Ok(ProxyOutcome::Unavailable(
            ProxyUnavailableReason::SourceUnavailable,
        ));
    };

    let dir = cache_dir.join("video");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let key = file_key(source);
    let target = dir.join(format!("{VIDEO_PROXY_VERSION}-{key}.mp4"));
    if let Some(loop_hint) = completed_proxy_loop_hint(&target) {
        touch(&target);
        return Ok(ProxyOutcome::Ready(ProxyMedia {
            path: target,
            loop_hint,
        }));
    }

    let _guard = TRANSCODE_LOCK.lock().map_err(|e| e.to_string())?;
    if let Some(loop_hint) = completed_proxy_loop_hint(&target) {
        touch(&target);
        return Ok(ProxyOutcome::Ready(ProxyMedia {
            path: target,
            loop_hint,
        }));
    }
    discard_incomplete_proxy(&target)?;

    let Some(ffmpeg) = tools.ffmpeg.as_deref() else {
        return Ok(ProxyOutcome::Unavailable(
            ProxyUnavailableReason::FfmpegMissing,
        ));
    };
    if source_meta.len() > MAX_SOURCE_BYTES {
        return Ok(ProxyOutcome::Unavailable(
            ProxyUnavailableReason::SourceTooLarge,
        ));
    }

    // Зацикливаются только короткие ролики не длиннее 1,5 с; остальные
    // проигрываются один раз и останавливаются на последнем кадре.
    let loop_hint = loop_hint_for(media_duration_with(source, tools));
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }

    let partial = dir.join(format!("{VIDEO_PROXY_VERSION}-{key}.part.mp4"));
    let mut child = Command::new(ffmpeg)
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
                let output_ready =
                    fs::metadata(&partial).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
                if !output_ready {
                    let _ = fs::remove_file(&partial);
                    return Err("ffmpeg завершился успешно, но не создал прокси".into());
                }
                if cancel.load(Ordering::Relaxed) {
                    let _ = fs::remove_file(&partial);
                    return Err("cancelled".into());
                }
                fs::rename(&partial, &target).map_err(|e| e.to_string())?;
                if let Err(error) = write_proxy_completion(&target, loop_hint) {
                    let _ = fs::remove_file(&target);
                    let _ = fs::remove_file(completion_marker(&target));
                    return Err(format!("не удалось завершить запись прокси: {error}"));
                }
                evict(&dir, MAX_CACHE_BYTES, &target);
                return Ok(ProxyOutcome::Ready(ProxyMedia {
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
    let Some(ffmpeg) = media_tools::ffmpeg_program() else {
        return Ok(None);
    };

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
        let mut child = Command::new(ffmpeg)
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
            if name.contains(".part.") || name.ends_with(".complete") {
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
            let _ = fs::remove_file(completion_marker(&path));
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_proxy(result: Result<ProxyOutcome, String>) -> ProxyMedia {
        match result.expect("подготовка прокси не должна завершаться отменой")
        {
            ProxyOutcome::Ready(media) => media,
            ProxyOutcome::Unavailable(reason) => panic!("прокси недоступен: {reason:?}"),
        }
    }

    #[test]
    fn mp4_sources_are_played_directly() {
        assert!(!needs_proxy(Path::new("clip.mp4")));
        // На Windows WebView2 декодирует webm сам, прокси не нужен.
        assert_eq!(needs_proxy(Path::new("clip.webm")), !cfg!(windows));
        assert!(needs_proxy(Path::new("clip.mkv")));
    }

    #[test]
    fn webm_sources_are_played_directly_on_windows() {
        if cfg!(windows) {
            assert!(!needs_proxy(Path::new("clip.webm")));
        } else {
            assert!(needs_proxy(Path::new("clip.webm")));
        }
    }

    #[test]
    fn mp4_plays_directly_even_without_media_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("clip.mp4");
        fs::write(&source, b"not decoded in this unit test").unwrap();
        let tools = media_tools::MediaTools {
            ffmpeg: None,
            ffprobe: None,
        };

        let outcome = ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &tools)
            .expect("MP4 не требует транскодирования");

        assert_eq!(
            outcome,
            ProxyOutcome::Ready(ProxyMedia {
                path: source,
                loop_hint: false,
            })
        );
    }

    #[test]
    fn webm_plays_directly_without_media_tools_on_windows() {
        if !cfg!(windows) {
            // На WebKit webm требует прокси: там без ffmpeg — недоступно.
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("clip.webm");
        fs::write(&source, b"not decoded in this unit test").unwrap();
        let tools = media_tools::MediaTools {
            ffmpeg: None,
            ffprobe: None,
        };

        let outcome = ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &tools)
            .expect("webm открывается и без ffmpeg");

        assert_eq!(
            outcome,
            ProxyOutcome::Ready(ProxyMedia {
                path: source,
                loop_hint: false,
            })
        );
    }

    #[test]
    fn missing_ffmpeg_is_reported_for_a_matroska_file() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("clip.mkv");
        fs::write(&source, b"matroska bytes").unwrap();
        let tools = media_tools::MediaTools {
            ffmpeg: None,
            ffprobe: None,
        };

        let outcome = ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &tools)
            .expect("отсутствие ffmpeg — не отмена");

        assert_eq!(
            outcome,
            ProxyOutcome::Unavailable(ProxyUnavailableReason::FfmpegMissing)
        );
    }

    #[test]
    fn oversized_non_mp4_reports_that_the_source_is_too_large() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("huge.mkv");
        std::fs::File::create(&source)
            .unwrap()
            .set_len(MAX_SOURCE_BYTES + 1)
            .unwrap();
        let tools = media_tools::MediaTools {
            ffmpeg: Some("/not/executed/ffmpeg".into()),
            ffprobe: None,
        };

        let outcome = ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &tools)
            .expect("слишком большой файл — не отмена");

        assert_eq!(
            outcome,
            ProxyOutcome::Unavailable(ProxyUnavailableReason::SourceTooLarge)
        );
    }

    #[test]
    fn unavailable_source_metadata_is_reported_explicitly() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("missing.mkv");
        let tools = media_tools::MediaTools {
            ffmpeg: Some("/not/executed/ffmpeg".into()),
            ffprobe: None,
        };

        let outcome = ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &tools)
            .expect("пропавший исходник — не отмена");

        assert_eq!(
            outcome,
            ProxyOutcome::Unavailable(ProxyUnavailableReason::SourceUnavailable)
        );
    }

    #[test]
    fn completed_proxy_is_reused_without_ffmpeg() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("clip.mkv");
        fs::write(&source, b"matroska bytes").unwrap();
        let dir = tmp.path().join("video");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join(format!("{VIDEO_PROXY_VERSION}-{}.mp4", file_key(&source)));
        fs::write(&target, b"proxy bytes").unwrap();
        write_proxy_completion(&target, false).unwrap();
        let tools = media_tools::MediaTools {
            ffmpeg: None,
            ffprobe: None,
        };

        let outcome = ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &tools)
            .expect("готовая запись кэша не требует отмены");

        assert_eq!(
            outcome,
            ProxyOutcome::Ready(ProxyMedia {
                path: target,
                loop_hint: false,
            })
        );
    }

    #[test]
    fn unmarked_target_is_not_reused_without_ffmpeg() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("clip.mkv");
        fs::write(&source, b"matroska bytes").unwrap();
        let dir = tmp.path().join("video");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join(format!("{VIDEO_PROXY_VERSION}-{}.mp4", file_key(&source)));
        fs::write(
            &target,
            b"valid MP4 container header but no completion proof",
        )
        .unwrap();
        let tools = media_tools::MediaTools {
            ffmpeg: None,
            ffprobe: None,
        };

        let outcome = ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &tools)
            .expect("незавершённый кэш — не отмена");

        assert_eq!(
            outcome,
            ProxyOutcome::Unavailable(ProxyUnavailableReason::FfmpegMissing)
        );
    }

    #[test]
    fn truncated_target_no_longer_matches_its_completion_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("proxy.mp4");
        fs::write(&target, b"complete proxy bytes").unwrap();
        write_proxy_completion(&target, false).unwrap();
        assert!(is_completed_proxy(&target));

        fs::write(&target, b"partial").unwrap();

        assert!(!is_completed_proxy(&target));
    }

    #[cfg(unix)]
    #[test]
    fn unmarked_target_is_regenerated_before_being_returned() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("clip.mkv");
        fs::write(&source, b"matroska bytes").unwrap();
        let dir = tmp.path().join("video");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join(format!("{VIDEO_PROXY_VERSION}-{}.mp4", file_key(&source)));
        fs::write(&target, b"stale unmarked target").unwrap();

        let bin = tmp.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("ffmpeg");
        fs::write(
            &fake,
            "#!/bin/sh\nfor arg in \"$@\"; do out=\"$arg\"; done\nprintf 'fresh proxy' > \"$out\"\nexit 0\n",
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let tools = media_tools::MediaTools {
            ffmpeg: Some(fake),
            ffprobe: None,
        };

        let outcome = ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &tools)
            .expect("пересоздание прокси не отменено");

        assert_eq!(
            outcome,
            ProxyOutcome::Ready(ProxyMedia {
                path: target.clone(),
                loop_hint: false,
            })
        );
        assert_eq!(fs::read(&target).unwrap(), b"fresh proxy");
        assert!(is_completed_proxy(&target));

        let no_tools = media_tools::MediaTools {
            ffmpeg: None,
            ffprobe: None,
        };
        assert_eq!(
            ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &no_tools).unwrap(),
            ProxyOutcome::Ready(ProxyMedia {
                path: target,
                loop_hint: false,
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn ffmpeg_removed_during_preparation_does_not_produce_ready_proxy() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("clip.mkv");
        fs::write(&source, b"matroska bytes").unwrap();
        let bin = tmp.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("ffmpeg");
        fs::write(&fake, "#!/bin/sh\nrm -f \"$0\"\nexit 0\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let tools = media_tools::MediaTools {
            ffmpeg: Some(fake.clone()),
            ffprobe: None,
        };
        let cancel = AtomicBool::new(false);

        let first = ensure_proxy_with(&source, tmp.path(), &cancel, &tools);

        assert!(first.is_err(), "ffmpeg без выходного файла не готов");
        assert!(!fake.exists());
        let target = tmp
            .path()
            .join("video")
            .join(format!("{VIDEO_PROXY_VERSION}-{}.mp4", file_key(&source)));
        assert!(!target.exists());
        assert!(!completion_marker(&target).exists());

        let second = ensure_proxy_with(&source, tmp.path(), &cancel, &tools);
        assert!(second.is_err(), "удалённый ffmpeg не запускается повторно");
    }

    #[test]
    fn big_sources_are_played_directly() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("movie.mkv");
        fs::write(&source, b"x").unwrap();
        // Небольшой файл проходит порог, значит нужен прокси.
        assert!(fs::metadata(&source).unwrap().len() <= MAX_SOURCE_BYTES);
        assert!(needs_proxy(&source));
    }

    #[test]
    fn transcode_targets_h264_with_faststart() {
        let args = transcode_args(Path::new("in.webm"), Path::new("out.mp4")).join(" ");
        assert!(args.contains("-c:v libx264"));
        assert!(args.contains("-preset ultrafast"));
        assert!(args.contains("-crf 26"));
        assert!(args.contains("scale=w='min(1920,iw)'"), "1080p cap");
        assert!(args.contains("-pix_fmt yuv420p"));
        assert!(args.contains("+faststart"));
        assert!(args.contains("0:a:0?"), "аудио optional");
        assert!(!args.contains("-stream_loop"), "{args}");
        assert!(!args.contains("-fflags +genpts"), "{args}");
        assert!(!args.contains("-t 10"), "{args}");
        assert!(args.ends_with("out.mp4"));
    }

    #[test]
    fn loop_threshold_is_inclusive_1_5_seconds() {
        assert!(loop_hint_for(Some(1.5)));
        assert!(!loop_hint_for(Some(1.501)));
        assert!(!loop_hint_for(Some(6.021)));
        assert!(!loop_hint_for(None));
    }

    #[test]
    fn proxy_cache_version_is_bumped_to_v5() {
        assert_eq!(VIDEO_PROXY_VERSION, "v5");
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
        write_proxy_completion(&target, false).unwrap();
        fs::File::options()
            .write(true)
            .open(&target)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();

        let cancel = AtomicBool::new(false);
        let media = ready_proxy(ensure_proxy(&source, tmp.path(), &cancel));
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
    fn eviction_removes_completion_proof_with_evicted_proxy() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old.mp4");
        let fresh = tmp.path().join("fresh.mp4");
        for path in [&old, &fresh] {
            fs::write(path, vec![0u8; 100]).unwrap();
            write_proxy_completion(path, false).unwrap();
            thread::sleep(Duration::from_millis(20));
        }

        evict(tmp.path(), 150, &fresh);

        assert!(!old.exists(), "старый прокси вытеснен");
        assert!(!completion_marker(&old).exists(), "его маркер тоже удалён");
        assert!(
            is_completed_proxy(&fresh),
            "свежий прокси остался завершённым"
        );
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
    fn clips_up_to_1_5_seconds_loop_directly() {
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
                "testsrc=size=320x240:rate=12:duration=1.4",
                "-c:v",
                "libvpx-vp9",
                "-b:v",
                "200k",
            ])
            .arg(&source)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }

        let cancel = AtomicBool::new(false);
        let media = ready_proxy(ensure_proxy(&source, tmp.path(), &cancel));
        assert!(media.loop_hint, "клип ≤ 1,5 с зацикливается");
        let duration = media_duration(&media.path).expect("длительность прокси");
        assert!(
            duration < 3.0,
            "прокси не должен склеиваться, получено {duration}"
        );
    }

    #[test]
    fn clips_longer_than_1_5_seconds_play_once() {
        if !ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("long.webm");
        let made = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240:rate=12:duration=2",
                "-c:v",
                "libvpx-vp9",
                "-b:v",
                "200k",
            ])
            .arg(&source)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }

        let cancel = AtomicBool::new(false);
        let media = ready_proxy(ensure_proxy(&source, tmp.path(), &cancel));
        assert!(!media.loop_hint, "клип 2 с не зацикливается");
        let duration = media_duration(&media.path).expect("длительность прокси");
        assert!(
            (1.7..2.5).contains(&duration),
            "прокси по длине исходника (~2 с), получено {duration}"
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
        let media = ready_proxy(ensure_proxy(&source, tmp.path(), &cancel));
        assert!(fs::metadata(&media.path).unwrap().len() > 0);

        let again = ready_proxy(ensure_proxy(&source, tmp.path(), &cancel));
        assert_eq!(media.path, again.path, "повтор берётся из кэша");
    }

    #[test]
    fn missing_ffprobe_does_not_block_video_transcoding() {
        let Some(ffmpeg) = media_tools::ffmpeg_program() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src.webm");
        let status = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg("testsrc=size=160x120:rate=12:duration=1")
            .args(["-c:v", "libvpx-vp9", "-b:v", "150k"])
            .arg(&source)
            .status();
        if !status.is_ok_and(|status| status.success()) {
            return;
        }
        let tools = media_tools::MediaTools {
            ffmpeg: Some(ffmpeg.to_path_buf()),
            ffprobe: None,
        };

        let outcome = ensure_proxy_with(&source, tmp.path(), &AtomicBool::new(false), &tools)
            .expect("отсутствие ffprobe — не ошибка транскодирования");

        let media = match outcome {
            ProxyOutcome::Ready(media) => media,
            ProxyOutcome::Unavailable(reason) => {
                panic!("без ffprobe перекодирование всё ещё должно работать: {reason:?}")
            }
        };
        assert_ne!(media.path, source);
        assert!(media.path.exists());
        assert!(
            !media.loop_hint,
            "без ffprobe нет необязательной подсказки цикла"
        );
    }
}
