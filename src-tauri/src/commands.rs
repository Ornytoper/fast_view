use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    sync::{Arc, atomic::AtomicBool},
    time::UNIX_EPOCH,
};

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use fastview_core::classify::classify;
use fastview_core::formats::{ArchiveData, TableData};
use fastview_core::listing::Entry;
use fastview_core::listing::list_dir as core_list_dir;
use fastview_core::preview::{HexPreview, MAX_HEX_BYTES, read_head, read_hex_preview};
use fastview_core::preview_cache::CacheKey;
use fastview_core::render::{RenderContext, RenderedPreview, render_preview};

use crate::cli;
use crate::network::types::{
    DiscoveredService, MountHandle, MountOptions, NetworkCredentials, NetworkShare,
};
use crate::office::Office;
use crate::settings::Settings;
use crate::state::AppState;
use crate::video_proxy;
use crate::watcher::DirWatcher;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub dir: String,
    pub file: Option<String>,
    pub open_preview: bool,
    /// Сетевой URL из CLI/D-Bus: фронт открывает диалог подключения.
    pub network_url: Option<String>,
}

/// Стартовое состояние: `--preview <file>`, путь из argv, `FASTVIEW_DIR` или `$HOME`.
/// Выбор стартовой папки: аргумент командной строки важнее
/// `FASTVIEW_DIR`, тот — важнее последней открытой папки, а она —
/// важнее домашнего каталога. Несуществующие пути пропускаются.
fn choose_initial_dir(
    request: Option<&cli::OpenRequest>,
    fastview_dir: Option<PathBuf>,
    last_dir: Option<String>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = request.and_then(|request| request.dir()) {
        return Some(dir);
    }
    fastview_dir
        .filter(|path| path.is_dir())
        .or_else(|| last_dir.map(PathBuf::from).filter(|path| path.is_dir()))
        .or_else(|| home.filter(|path| path.is_dir()))
}

#[tauri::command]
pub fn bootstrap(state: State<'_, AppState>) -> Result<Bootstrap, String> {
    let args: Vec<String> = std::env::args().collect();
    let request = cli::parse_target(&args);

    let fastview_dir = std::env::var("FASTVIEW_DIR").ok().map(PathBuf::from);
    let last_dir = Settings::load().last_dir;
    let home = dirs::home_dir();

    // Жестом ОС считается аргумент командной строки и `FASTVIEW_DIR` — их
    // задаёт не вебвью. `lastDir` пишет вебвью в настройки, поэтому из него
    // whitelist не расширяем (ADR 0002, §1): папка всё равно откроется как
    // текущая, и её поддерево доступно превью через `is_in_current`.
    let gesture = request.as_ref().and_then(|request| request.dir()).is_some()
        || fastview_dir.as_ref().is_some_and(|path| path.is_dir());
    let dir = choose_initial_dir(request.as_ref(), fastview_dir, Some(last_dir), home)
        .ok_or_else(|| "cannot determine initial directory".to_string())?;
    crate::debug_log(&format!(
        "bootstrap dir={} gesture={gesture}",
        dir.display()
    ));
    let dir = if gesture { state.allow(&dir) } else { dir };

    Ok(Bootstrap {
        dir: dir.to_string_lossy().into_owned(),
        file: request
            .as_ref()
            .filter(|request| !request.is_dir && !request.is_network)
            .map(|request| request.path.clone()),
        open_preview: request
            .as_ref()
            .map(|request| request.open_preview)
            .unwrap_or(false),
        network_url: request
            .as_ref()
            .filter(|request| request.is_network)
            .map(|request| request.path.clone()),
    })
}
/// Один логический диск для селектора в топ-панели.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveInfo {
    /// Буква с двоеточием, например `C:`.
    pub letter: String,
    /// Метка тома, если её удалось прочитать без риска блокировки.
    pub label: Option<String>,
    /// Тип диска: fixed, removable, cdrom, network, ramdisk, unknown.
    pub kind: String,
}

/// Логические диски Windows: список для выпадающего меню.
#[cfg(target_os = "windows")]
#[tauri::command]
pub fn list_drives() -> Vec<DriveInfo> {
    windows_drives()
}

/// На Linux и macOS дисков-букв нет — селектор просто не показывается.
#[cfg(not(target_os = "windows"))]
#[tauri::command]
pub fn list_drives() -> Vec<DriveInfo> {
    Vec::new()
}

#[cfg(target_os = "windows")]
fn windows_drives() -> Vec<DriveInfo> {
    use std::iter::once;

    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    use windows_sys::Win32::System::WindowsProgramming::{
        DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE,
    };

    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return Vec::new();
    }

    let mut drives = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = char::from(b'A' + index as u8);
        let root: Vec<u16> = format!("{letter}:\\")
            .encode_utf16()
            .chain(once(0))
            .collect();
        let kind = match unsafe { GetDriveTypeW(root.as_ptr()) } {
            DRIVE_REMOVABLE => "removable",
            DRIVE_FIXED => "fixed",
            DRIVE_REMOTE => "network",
            DRIVE_CDROM => "cdrom",
            DRIVE_RAMDISK => "ramdisk",
            _ => "unknown",
        };
        // Метку спрашиваем только у несменяемых носителей: у сетевого
        // диска и пустого привода запрос может подвиснуть.
        let label = if kind == "fixed" || kind == "ramdisk" {
            let mut name = [0u16; 261];
            let ok = unsafe {
                GetVolumeInformationW(
                    root.as_ptr(),
                    name.as_mut_ptr(),
                    name.len() as u32,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                )
            };
            if ok != 0 {
                let len = name.iter().position(|&c| c == 0).unwrap_or(0);
                let label = String::from_utf16_lossy(&name[..len]);
                (!label.is_empty()).then_some(label)
            } else {
                None
            }
        } else {
            None
        };
        drives.push(DriveInfo {
            letter: format!("{letter}:"),
            label,
            kind: kind.to_string(),
        });
    }
    drives
}

/// Читает папку в фоновом потоке и ставит её под наблюдение.
#[tauri::command]
pub async fn list_dir(
    app: AppHandle,
    state: State<'_, AppState>,
    watcher: State<'_, DirWatcher>,
    path: String,
) -> Result<Vec<Entry>, String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !canonical.is_dir() {
        return Err(format!("not a directory: {path}"));
    }

    // Навигация не расширяет whitelist: превью разрешено в поддереве
    // папки на экране и в корнях, выданных жестами ОС (CLI, D-Bus,
    // drag&drop, нативный диалог).
    state.set_current(&canonical);

    let listed = canonical.clone();
    let entries = tauri::async_runtime::spawn_blocking(move || core_list_dir(&listed))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;

    let _ = watcher.watch(&app, &canonical);
    Ok(entries)
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PreviewPayload {
    Text {
        #[serde(flatten)]
        text: fastview_core::preview::TextPreview,
        mime: String,
    },
    Image {
        url: String,
        mime: String,
        size: u64,
    },
    Hex {
        #[serde(flatten)]
        hex: HexPreview,
        mime: String,
        binary: bool,
    },
    Table {
        #[serde(flatten)]
        data: TableData,
        mime: String,
        size: u64,
    },
    Archive {
        #[serde(flatten)]
        data: ArchiveData,
        mime: String,
        size: u64,
    },
    Html {
        url: String,
        mime: String,
        size: u64,
    },
    Font {
        url: String,
        mime: String,
        size: u64,
    },
    Media {
        url: String,
        mime: String,
        size: u64,
        video: bool,
        /// Зацикливать ролик (короткие арт-лупы).
        #[serde(rename = "loop")]
        loop_hint: bool,
    },
    #[serde(rename = "mediaUnavailable")]
    MediaUnavailable {
        mime: String,
        size: u64,
        reason: MediaUnavailableReason,
    },
    Pdf {
        url: String,
        mime: String,
        size: u64,
    },
    Unsupported {
        mime: String,
        binary: bool,
        size: u64,
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaUnavailableReason {
    FfmpegMissing,
    SourceTooLarge,
    SourceUnavailable,
    TranscodeFailed,
}

impl From<video_proxy::ProxyUnavailableReason> for MediaUnavailableReason {
    fn from(reason: video_proxy::ProxyUnavailableReason) -> Self {
        use video_proxy::ProxyUnavailableReason as Proxy;

        match reason {
            Proxy::FfmpegMissing => Self::FfmpegMissing,
            Proxy::SourceTooLarge => Self::SourceTooLarge,
            Proxy::SourceUnavailable => Self::SourceUnavailable,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum VideoPlayback {
    Play { path: PathBuf, loop_hint: bool },
    Unavailable(MediaUnavailableReason),
}

fn video_playback(
    result: Result<video_proxy::ProxyOutcome, String>,
) -> Result<VideoPlayback, String> {
    match result {
        Ok(video_proxy::ProxyOutcome::Ready(media)) => Ok(VideoPlayback::Play {
            path: media.path,
            loop_hint: media.loop_hint,
        }),
        Ok(video_proxy::ProxyOutcome::Unavailable(reason)) => {
            Ok(VideoPlayback::Unavailable(reason.into()))
        }
        Err(error) if error == "cancelled" => Err(error),
        Err(error) => {
            crate::debug_log(&format!("proxy failed: {error}"));
            Ok(VideoPlayback::Unavailable(
                MediaUnavailableReason::TranscodeFailed,
            ))
        }
    }
}

fn video_playback_after(
    result: Result<video_proxy::ProxyOutcome, String>,
    cancel: &AtomicBool,
) -> Result<VideoPlayback, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    video_playback(result)
}

#[tauri::command]
pub async fn preview(state: State<'_, AppState>, path: String) -> Result<PreviewPayload, String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }

    let meta = std::fs::metadata(&canonical).map_err(|e| e.to_string())?;
    let key = cache_key(&canonical, &meta);
    let cancel = state.begin_preview();
    if let Some(hit) = state.cached(&key) {
        let payload = to_payload(hit, &canonical, &state);
        return finish_media(payload, &canonical, &state, cancel).await;
    }

    let render_path = canonical.clone();
    let cache_dir = state.cache_dir().to_path_buf();
    let office_lock = state.office_lock();
    let render_cancel = cancel.clone();
    let rendered = tauri::async_runtime::spawn_blocking(move || {
        // LibreOffice есть не везде: без него офисные документы показываются
        // нативным извлечением текста, а не ошибкой.
        let office = Office::new(cache_dir.clone(), office_lock);
        let ctx = RenderContext {
            cancel: Some(render_cancel),
            office: office.available().then_some(&office),
            ..Default::default()
        };
        render_preview(&render_path, &ctx)
    })
    .await
    .map_err(|e| e.to_string())??;

    state.store(key, rendered.clone());
    let payload = to_payload(rendered, &canonical, &state);
    finish_media(payload, &canonical, &state, cancel).await
}

/// Для видео подменяет источник на H.264-прокси. Прокси создаётся в фоне
/// (несколько секунд на клип); если пользователь уже перешёл к другому
/// файлу, работа отменяется и вызов возвращает "cancelled".
async fn finish_media(
    payload: PreviewPayload,
    source: &Path,
    state: &AppState,
    cancel: Arc<AtomicBool>,
) -> Result<PreviewPayload, String> {
    let (mime, size, video) = match payload {
        PreviewPayload::Media {
            mime, size, video, ..
        } => (mime, size, video),
        PreviewPayload::Image { size, .. } if video_proxy::needs_image_proxy(source) => {
            // WebKitGTK не умеет AVIF/TIFF: показываем PNG-копию из кэша.
            let source_path = source.to_path_buf();
            let cache_dir = state.cache_dir().to_path_buf();
            let converted = tauri::async_runtime::spawn_blocking(move || {
                video_proxy::ensure_image_proxy(&source_path, &cache_dir)
            })
            .await
            .map_err(|e| e.to_string())?;

            let url = match converted {
                Ok(Some(path)) => file_url(&path),
                Ok(None) => file_url(source),
                Err(error) => {
                    crate::debug_log(&format!("image proxy failed: {error}"));
                    file_url(source)
                }
            };
            return Ok(PreviewPayload::Image {
                url,
                mime: "image/png".into(),
                size,
            });
        }
        other => return Ok(other),
    };

    if !video {
        // RPG Maker MV/MZ: аудио зашифровано — расшифровываем в кэш,
        // дальше играет расшифрованный .ogg/.m4a (нативно или через MP3-прокси).
        let source_path = source.to_path_buf();
        let cache_dir = state.cache_dir().to_path_buf();
        let search_roots = state.allowed_ancestors(source);
        let decrypted = tauri::async_runtime::spawn_blocking(move || {
            crate::rpgm::ensure_audio(&source_path, &cache_dir, Some(&search_roots))
        })
        .await
        .map_err(|e| e.to_string())?;
        let source = match decrypted {
            Ok(Some(path)) => path,
            Ok(None) => source.to_path_buf(),
            Err(error) => {
                crate::debug_log(&format!("rpgm audio failed: {error}"));
                source.to_path_buf()
            }
        };

        // Аудио, которое webview не играет нативно (ogg/opus в WKWebView,
        // wma/ape/экзотика везде), перекодируется в MP3.
        let source_path = source.to_path_buf();
        let cache_dir = state.cache_dir().to_path_buf();
        let proxy = tauri::async_runtime::spawn_blocking(move || {
            video_proxy::ensure_audio_proxy(&source_path, &cache_dir, &cancel)
        })
        .await
        .map_err(|e| e.to_string())?;

        let target = match proxy {
            Err(error) if error == "cancelled" => return Err(error),
            Err(error) => {
                crate::debug_log(&format!("audio proxy failed: {error}"));
                source.to_path_buf()
            }
            Ok(Some(path)) => path,
            Ok(None) => source.to_path_buf(),
        };

        return Ok(PreviewPayload::Media {
            url: media_url_with_nonce(state, &target),
            mime,
            size,
            video: false,
            loop_hint: false,
        });
    }

    let source_path = source.to_path_buf();
    let cache_dir = state.cache_dir().to_path_buf();
    let task_cancel = cancel.clone();
    let proxy = tauri::async_runtime::spawn_blocking(move || {
        video_proxy::ensure_proxy(&source_path, &cache_dir, &task_cancel)
    })
    .await
    .map_err(|e| e.to_string())?;

    let (target, loop_hint) = match video_playback_after(proxy, &cancel)? {
        VideoPlayback::Play { path, loop_hint } => (path, loop_hint),
        VideoPlayback::Unavailable(reason) => {
            crate::debug_log(&format!("video unavailable: {reason:?}"));
            return Ok(PreviewPayload::MediaUnavailable { mime, size, reason });
        }
    };

    Ok(PreviewPayload::Media {
        url: media_url_with_nonce(state, &target),
        mime,
        size,
        video: true,
        loop_hint,
    })
}

fn media_url_with_nonce(state: &AppState, path: &Path) -> String {
    let base = state.media_url(path).unwrap_or_else(|| file_url(path));
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{base}?cb={nonce}")
}

/// Фоновый воркер прерывается между задачами, если префетч отменён или
/// началось новое превью: незавершённая задача не отменяется, но следующая
/// не встаёт в очередь перед актуальным превью.
fn prefetch_should_stop(
    cancel: &AtomicBool,
    generation: &std::sync::atomic::AtomicU64,
    expected: u64,
) -> bool {
    cancel.load(Ordering::Relaxed) || generation.load(Ordering::SeqCst) != expected
}

/// Готовит превью соседних файлов в фоне; не блокирует UI.
#[tauri::command]
pub async fn prefetch(state: State<'_, AppState>, paths: Vec<String>) -> Result<(), String> {
    let prefetch_cancel = state.begin_prefetch();
    let generation = state.generation_handle();
    let expected = generation.load(Ordering::SeqCst);
    let worker_generation = generation.clone();

    let mut jobs: Vec<(PathBuf, CacheKey)> = Vec::new();
    let mut video_jobs: Vec<PathBuf> = Vec::new();
    for path in paths {
        let Ok(canonical) = Path::new(&path).canonicalize() else {
            continue;
        };
        if !state.is_allowed(&canonical) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&canonical) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        match prefetch_class(&canonical) {
            Some(PrefetchClass::Video) => video_jobs.push(canonical),
            Some(PrefetchClass::Render) => {
                let key = cache_key(&canonical, &meta);
                if state.cached(&key).is_some() {
                    continue;
                }
                jobs.push((canonical, key));
            }
            None => continue,
        }
    }

    if jobs.is_empty() && video_jobs.is_empty() {
        return Ok(());
    }

    let prefetch_cache = state.cache_dir().to_path_buf();
    let rendered = tauri::async_runtime::spawn_blocking(move || {
        for path in video_jobs {
            if prefetch_should_stop(&prefetch_cancel, &worker_generation, expected) {
                break;
            }
            let _ = video_proxy::ensure_proxy(&path, &prefetch_cache, &prefetch_cancel);
        }
        let mut ready = Vec::new();
        for (path, key) in jobs {
            if prefetch_should_stop(&prefetch_cancel, &worker_generation, expected) {
                break;
            }
            if video_proxy::needs_image_proxy(&path) {
                let _ = video_proxy::ensure_image_proxy(&path, &prefetch_cache);
            }
            if let Ok(value) = render_preview(&path, &RenderContext::default())
                && matches!(
                    value,
                    RenderedPreview::Text { .. }
                        | RenderedPreview::Image { .. }
                        | RenderedPreview::Table { .. }
                )
            {
                ready.push((key, value));
            }
        }
        ready
    })
    .await
    .map_err(|e| e.to_string())?;

    if generation.load(Ordering::SeqCst) != expected {
        return Ok(());
    }
    for (key, value) in rendered {
        state.store(key, value);
    }
    Ok(())
}

#[tauri::command]
pub async fn hex_preview(
    state: State<'_, AppState>,
    path: String,
) -> Result<PreviewPayload, String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }

    tauri::async_runtime::spawn_blocking(move || build_hex_preview(&canonical))
        .await
        .map_err(|e| e.to_string())?
}

fn build_hex_preview(path: &Path) -> Result<PreviewPayload, String> {
    let head = read_head(path, 8192).map_err(|e| e.to_string())?;
    let classification = classify(path, &head, false);
    let hex = read_hex_preview(path, MAX_HEX_BYTES).map_err(|e| e.to_string())?;

    Ok(PreviewPayload::Hex {
        hex,
        mime: classification.mime,
        binary: classification.binary,
    })
}

fn cache_key(path: &Path, meta: &std::fs::Metadata) -> CacheKey {
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);

    CacheKey {
        path: path.to_path_buf(),
        modified_ms,
        size: meta.len(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrefetchClass {
    Render,
    Video,
}

fn prefetch_class(path: &Path) -> Option<PrefetchClass> {
    use fastview_core::classify::FileKind;

    let head = read_head(path, 8192).ok()?;
    match fastview_core::classify::classify(path, &head, false).kind {
        FileKind::Text | FileKind::Image | FileKind::Table => Some(PrefetchClass::Render),
        FileKind::Video if video_proxy::needs_proxy(path) => Some(PrefetchClass::Video),
        _ => None,
    }
}

fn to_payload(rendered: RenderedPreview, path: &Path, state: &AppState) -> PreviewPayload {
    match rendered {
        RenderedPreview::Text { text, mime } => PreviewPayload::Text { text, mime },
        RenderedPreview::Image { mime, size } => PreviewPayload::Image {
            url: file_url(path),
            mime,
            size,
        },
        RenderedPreview::Table { data, mime, size } => PreviewPayload::Table { data, mime, size },
        RenderedPreview::Archive { data, mime, size } => {
            PreviewPayload::Archive { data, mime, size }
        }
        RenderedPreview::Html { mime, size } => PreviewPayload::Html {
            url: file_url(path),
            mime,
            size,
        },
        RenderedPreview::Font { mime, size } => PreviewPayload::Font {
            url: file_url(path),
            mime,
            size,
        },
        RenderedPreview::Media { mime, size, video } => {
            let base = state.media_url(path).unwrap_or_else(|| file_url(path));
            // cache-busting: уникальный URL принудительно создаёт
            // новый GStreamer-пайплайн в WebKit
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            PreviewPayload::Media {
                url: format!("{base}?cb={nonce}"),
                mime,
                size,
                video,
                loop_hint: false,
            }
        }
        RenderedPreview::Pdf {
            pdf_path,
            mime,
            size,
        } => PreviewPayload::Pdf {
            url: file_url(&pdf_path),
            mime,
            size,
        },
        RenderedPreview::Unsupported {
            mime,
            binary,
            size,
            reason,
        } => PreviewPayload::Unsupported {
            mime,
            binary,
            size,
            reason,
        },
    }
}

fn file_url(path: &Path) -> String {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    let path = path.to_string_lossy();
    let encoded = utf8_percent_encode(&path, NON_ALPHANUMERIC);
    // WebView2 (Windows) не поддерживает кастомные схемы в подресурсах:
    // wry перехватывает только http://fastview.localhost (см. его
    // custom_protocol_workaround). WebKitGTK и WKWebView понимают
    // fastview:// напрямую.
    if cfg!(windows) {
        format!("http://fastview.localhost/?p={encoded}")
    } else {
        format!("fastview://localhost/?p={encoded}")
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractResult {
    pub dest: String,
    pub files: usize,
}

/// Распаковка архива или ресурсов Unity рядом с исходником:
/// <name>/ или <name> (1)/.
#[tauri::command]
pub async fn extract_archive(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    dest: Option<String>,
    password: Option<String>,
) -> Result<ExtractResult, String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }

    let unity = fastview_core::unity::handles(&canonical);
    let ext = fastview_core::classify::extension(&canonical).unwrap_or_default();
    if !unity && !matches!(ext.as_str(), "rpa" | "zip" | "7z" | "rar" | "pck") {
        return Err(
            "распаковка поддерживается для .rpa, .zip, .7z, .rar, .pck и ресурсов Unity3D".into(),
        );
    }

    let parent = canonical
        .parent()
        .ok_or_else(|| "у архива нет родительской папки".to_string())?;
    let stem = if unity {
        fastview_core::unity::output_dir_name(&canonical)
    } else if canonical.is_dir() {
        canonical
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "archive".into())
    } else {
        canonical
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "archive".into())
    };

    let dest = match dest.filter(|value| !value.trim().is_empty()) {
        Some(chosen) => {
            let chosen = PathBuf::from(chosen);
            let absolute = if chosen.is_absolute() {
                chosen
            } else {
                parent.join(chosen)
            };
            if absolute.exists() && !absolute.is_dir() {
                return Err("выбранный путь не является папкой".into());
            }
            if absolute
                .components()
                .any(|component| component == std::path::Component::ParentDir)
            {
                return Err("небезопасный путь назначения".into());
            }

            // Проверяем whitelist ДО создания каталога. Если папки ещё нет,
            // канонизируем ближайшего существующего предка и добавляем
            // остаток пути — так создание вне разрешённых корней невозможно.
            let canonical = canonical_future_path(&absolute)?;
            if !state.is_allowed(&canonical) {
                return Err(
                    "папка назначения вне разрешённых корней — выберите её через «Обзор…»".into(),
                );
            }
            std::fs::create_dir_all(&absolute).map_err(|e| e.to_string())?;
            absolute.canonicalize().map_err(|e| e.to_string())?
        }
        None => fastview_core::paths::unique_dir(parent, &stem),
    };

    // Для пути по умолчанию (рядом с архивом) проверка остаётся здесь:
    // каталог ещё не создан, поэтому она ничего не нарушает.
    if !state.is_allowed(&dest) {
        return Err("папка назначения вне разрешённых корней — выберите её через «Обзор…»".into());
    }

    let source = canonical.clone();
    let target = dest.clone();
    let password = password.filter(|value| !value.is_empty());
    let files = tauri::async_runtime::spawn_blocking(move || {
        fastview_core::archive_extract::extract_with_password(
            &source,
            &target,
            password.as_deref(),
            |progress| {
                let _ = app.emit("extract-progress", progress);
            },
        )
    })
    .await
    .map_err(|e| e.to_string())??;

    Ok(ExtractResult {
        dest: dest.to_string_lossy().into_owned(),
        files,
    })
}

/// Кадр-подложка для видео: панель показывает его, пока идёт транскод
/// или пока WebKit не выдал первый кадр.
#[tauri::command]
pub async fn video_poster(
    state: State<'_, AppState>,
    path: String,
) -> Result<Option<String>, String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }
    if !fastview_core::classify::mime_for_path(&canonical).starts_with("video/") {
        return Ok(None);
    }

    let cache_dir = state.cache_dir().to_path_buf();
    let poster = tauri::async_runtime::spawn_blocking(move || {
        video_proxy::ensure_poster(&canonical, &cache_dir)
    })
    .await
    .map_err(|e| e.to_string())?;

    let url = match poster {
        Ok(Some(path)) => state.media_url(&path),
        Ok(None) => None,
        Err(error) => {
            crate::debug_log(&format!("poster failed: {error}"));
            None
        }
    };
    Ok(url)
}

#[tauri::command]
pub fn debug_log(message: String) {
    crate::debug_log(&format!("ui: {message}"));
}

/// Канонизирует путь, которого ещё может не быть: находит ближайшего
/// существующего предка и добавляет оставшиеся компоненты. Нужен, чтобы
/// проверить whitelist до `create_dir_all`, а не после.
fn canonical_future_path(path: &Path) -> Result<PathBuf, String> {
    let mut existing = path;
    let mut suffix: Vec<&std::ffi::OsStr> = Vec::new();

    while !existing.exists() {
        let name = existing
            .file_name()
            .ok_or_else(|| "некорректный путь назначения".to_string())?;
        suffix.push(name);
        existing = existing
            .parent()
            .ok_or_else(|| "некорректный путь назначения".to_string())?;
    }

    let mut canonical = existing.canonicalize().map_err(|e| e.to_string())?;
    for name in suffix.into_iter().rev() {
        canonical.push(name);
    }
    Ok(canonical)
}

fn allowed_path(state: &AppState, path: &Path) -> Result<PathBuf, String> {
    let canonical = path.canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }
    Ok(canonical)
}

fn allowed_dir(state: &AppState, path: &Path) -> Result<PathBuf, String> {
    let canonical = allowed_path(state, path)?;
    if !canonical.is_dir() {
        return Err("not a directory".into());
    }
    Ok(canonical)
}

fn sanitize_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err("недопустимое имя".into());
    }
    #[cfg(target_os = "windows")]
    {
        // Windows: двоеточие — альтернативный поток (NTFS ADS); зарезервированные
        // имена (CON, NUL, COM1–COM9, LPT1–LPT9…) не создаются как файлы
        // вообще — и с расширением, и без.
        if trimmed.contains(':') {
            return Err("недопустимое имя".into());
        }
        let stem = trimmed
            .split('.')
            .next()
            .unwrap_or(trimmed)
            .to_ascii_uppercase();
        let is_device = (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0';
        if matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || is_device
        {
            return Err("недопустимое имя".into());
        }
    }
    Ok(trimmed.to_string())
}

fn unique_target(dir: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }

    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().into_owned());

    for index in 1..10_000 {
        let candidate = match &extension {
            Some(extension) => dir.join(format!("{stem} ({index}).{extension}")),
            None => dir.join(format!("{stem} ({index})")),
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem} (copy)"))
}

fn copy_recursive(source: &Path, target: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(source).map_err(|e| e.to_string())?;

    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            let link = std::fs::read_link(source).map_err(|e| e.to_string())?;
            std::os::unix::fs::symlink(link, target).map_err(|e| e.to_string())?;
            return Ok(());
        }
        #[cfg(not(unix))]
        {
            std::fs::copy(source, target).map_err(|e| e.to_string())?;
            return Ok(());
        }
    }

    if meta.is_dir() {
        std::fs::create_dir_all(target).map_err(|e| e.to_string())?;
        for entry in std::fs::read_dir(source).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            copy_recursive(&entry.path(), &target.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(source, target).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn remove_path(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        std::fs::remove_dir_all(path).map_err(|e| e.to_string())
    } else {
        std::fs::remove_file(path).map_err(|e| e.to_string())
    }
}

/// Разрешает папку, выбранную пользователем в нативном диалоге:
/// только такой жест открывает путь вне текущих корней.
#[tauri::command]
pub fn allow_dialog_dir(state: State<'_, AppState>, path: String) -> Result<String, String> {
    let canonical = PathBuf::from(&path)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !canonical.is_dir() {
        return Err("выбранный путь не является папкой".into());
    }
    state.allow(&canonical);
    // Сохраняем в зашифрованный блоб, чтобы папка восстановилась при
    // следующем запуске (bootstrap). Сбой записи не ломает сессию: список —
    // подсказка, а не обязательное условие.
    let mut settings = Settings::load();
    settings.add_extract_dir(&canonical.to_string_lossy());
    if let Err(error) = settings.save() {
        crate::debug_log(&format!("extract dirs not saved: {error}"));
    }
    Ok(canonical.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn create_dir(
    state: State<'_, AppState>,
    parent: String,
    name: String,
) -> Result<String, String> {
    let parent = allowed_dir(&state, Path::new(&parent))?;
    let name = sanitize_name(&name)?;
    let target = parent.join(&name);
    if target.exists() {
        return Err("имя уже занято".into());
    }
    std::fs::create_dir(&target).map_err(|e| e.to_string())?;
    Ok(target.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn rename_path(
    state: State<'_, AppState>,
    path: String,
    new_name: String,
) -> Result<String, String> {
    let source = allowed_path(&state, Path::new(&path))?;
    if !state.is_in_current(&source) {
        return Err("можно переименовывать только внутри открытой папки".into());
    }
    let name = sanitize_name(&new_name)?;
    let parent = source
        .parent()
        .ok_or_else(|| "нет родительской папки".to_string())?;
    let target = parent.join(&name);

    if target == source {
        return Ok(source.to_string_lossy().into_owned());
    }
    if target.exists() {
        return Err("имя уже занято".into());
    }

    std::fs::rename(&source, &target).map_err(|e| e.to_string())?;
    Ok(target.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn trash_paths(state: State<'_, AppState>, paths: Vec<String>) -> Result<(), String> {
    let mut errors = Vec::new();
    let mut targets: Vec<PathBuf> = Vec::new();
    for raw in paths {
        let source = match allowed_path(&state, Path::new(&raw)) {
            Ok(path) => path,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        // Удалять можно только внутри папки, показанной на экране.
        if !state.is_in_current(&source) {
            errors.push(format!(
                "{}: можно удалять только внутри открытой папки",
                source.display()
            ));
            continue;
        }
        if state.is_protected(&source) {
            errors.push(format!(
                "нельзя удалить открытую папку: {}",
                source.display()
            ));
            continue;
        }
        targets.push(source);
    }

    // Один пакетный вызов: на macOS каждый `trash::delete` — это отдельный
    // osascript к Finder со своим звуком удаления, поэтому за выделение
    // из N объектов звук играет N раз. `delete_all` отправляет всё одним
    // батчем — один звук на всех платформах.
    if let Err(error) = trash::delete_all(&targets) {
        errors.push(error.to_string());
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

/// Фиксирует жест копирования/вырезания (`Ctrl+C`/`Ctrl+X`): запоминает
/// в бэкенде папку, в которой он был сделан. Вставка затем разрешает
/// источники из этой папки, даже если пользователь уже перешёл в папку
/// назначения — иначе скопировать/перенести файл в другую папку нельзя.
fn record_clipboard_dir(state: &AppState, paths: &[String], cut: bool) -> Result<(), String> {
    for raw in paths {
        let source = allowed_path(state, Path::new(raw))?;
        if !state.is_in_current(&source) {
            let verb = if cut {
                "вырезать"
            } else {
                "копировать"
            };
            return Err(format!(
                "{}: {verb} можно только внутри открытой папки",
                source.display()
            ));
        }
    }
    if paths.is_empty() {
        return Ok(());
    }
    let current = state
        .current_dir()
        .ok_or_else(|| "нет открытой папки".to_string())?;
    if cut {
        state.set_cut_dir(&current);
    } else {
        state.set_copy_dir(&current);
    }
    Ok(())
}

#[tauri::command]
pub fn cut_paths(state: State<'_, AppState>, paths: Vec<String>) -> Result<(), String> {
    record_clipboard_dir(&state, &paths, true)
}

#[tauri::command]
pub fn copy_paths(state: State<'_, AppState>, paths: Vec<String>) -> Result<(), String> {
    record_clipboard_dir(&state, &paths, false)
}

/// Собственно перенос/копирование: путь-назначение и источники уже
/// проверены (`allowed_dir`, whitelist, правила переноса).
fn transfer_paths(dest: &Path, sources: &[PathBuf], cut: bool) -> Result<Vec<String>, String> {
    let mut created = Vec::new();

    for source in sources {
        if source.is_dir() && dest.starts_with(source) {
            return Err("нельзя вложить папку в саму себя".into());
        }
        if cut && source.parent() == Some(dest) {
            continue;
        }
        let name = source
            .file_name()
            .ok_or_else(|| "у файла нет имени".to_string())?;
        let target = unique_target(dest, name);

        if cut {
            if std::fs::rename(source, &target).is_err() {
                copy_recursive(source, &target)?;
                remove_path(source)?;
            }
        } else {
            copy_recursive(source, &target)?;
        }

        created.push(target.to_string_lossy().into_owned());
    }

    Ok(created)
}

/// Проверяет источники вставки. Назначение и `is_in_current(dest)`
/// проверяет `paste_into`; здесь:
/// - cut: источник в whitelist или текущей папке и в папке последнего
///   Ctrl+X (без жеста — в текущей папке);
/// - copy: источник в whitelist или в папке последнего Ctrl+C.
fn paste_sources(state: &AppState, paths: &[String], cut: bool) -> Result<Vec<PathBuf>, String> {
    let mut sources = Vec::new();
    for raw in paths {
        let source = Path::new(raw).canonicalize().map_err(|e| e.to_string())?;
        if cut {
            if !state.is_allowed(&source) {
                return Err("path outside opened folder".into());
            }
            if !state.cut_source_allowed(&source) {
                return Err(format!(
                    "{}: перемещать можно только файлы, вырезанные в открытой папке",
                    source.display()
                ));
            }
        } else if !state.is_allowed(&source) && !state.copy_source_allowed(&source) {
            return Err("path outside opened folder".into());
        }
        sources.push(source);
    }
    Ok(sources)
}

/// Полная проверка и выполнение вставки: назначение (`allowed_dir` +
/// `is_in_current`), источники (`paste_sources`), затем перенос/копирование.
fn paste_into(
    state: &AppState,
    paths: &[String],
    dest_dir: &str,
    cut: bool,
) -> Result<Vec<String>, String> {
    let dest = allowed_dir(state, Path::new(dest_dir))?;
    if !state.is_in_current(&dest) {
        return Err("вставлять можно только в открытую папку".into());
    }
    let sources = paste_sources(state, paths, cut)?;
    transfer_paths(&dest, &sources, cut)
}

#[tauri::command]
pub fn paste_paths(
    state: State<'_, AppState>,
    paths: Vec<String>,
    dest_dir: String,
    cut: bool,
) -> Result<Vec<String>, String> {
    paste_into(&state, &paths, &dest_dir, cut)
}

#[tauri::command]
pub fn get_settings() -> Settings {
    Settings::load()
}

#[tauri::command]
pub fn set_settings(settings: Settings) -> Result<(), String> {
    settings.normalized().save()
}

#[tauri::command]
pub fn network_supported_schemes(state: State<'_, AppState>) -> Vec<String> {
    state
        .network()
        .supported_schemes()
        .into_iter()
        .map(String::from)
        .collect()
}

#[tauri::command]
pub async fn network_mount(
    state: State<'_, AppState>,
    url: String,
    username: Option<String>,
    domain: Option<String>,
    password: Option<String>,
    options: Option<MountOptions>,
) -> Result<MountHandle, String> {
    let creds = NetworkCredentials {
        username,
        domain,
        password,
    };
    // Монтирование — блокирующая внешняя команда (до десятков секунд):
    // не занимаем ею поток async-рантайма.
    let manager = state.network().clone();
    let handle = tauri::async_runtime::spawn_blocking(move || {
        manager.mount(&url, creds, options.unwrap_or_default())
    })
    .await
    .map_err(|e| e.to_string())??;
    state.allow_mount(&handle);
    Ok(handle)
}

#[tauri::command]
pub fn network_unmount(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let handle = state.network().get_mount(&id);
    state.network().unmount(&id)?;
    if let Some(handle) = handle {
        state.remove_mount(&handle.mount_point);
    }
    Ok(())
}

#[tauri::command]
pub async fn network_list_shares(
    state: State<'_, AppState>,
    url: String,
    username: Option<String>,
    domain: Option<String>,
    password: Option<String>,
) -> Result<Vec<NetworkShare>, String> {
    // Браузинг — блокирующие внешние команды gio (до десятков секунд).
    // Учётные данные нужны уже на монтировании корня сервера.
    let manager = state.network().clone();
    let creds = NetworkCredentials {
        username,
        domain,
        password,
    };
    tauri::async_runtime::spawn_blocking(move || manager.list_shares(&url, creds))
        .await
        .map_err(|e| e.to_string())?
}

/// Компьютеры, доступные в текущей сети (GVfs `network:///`).
#[tauri::command]
pub async fn network_discover(
    state: State<'_, AppState>,
) -> Result<Vec<DiscoveredService>, String> {
    // Обнаружение запускает `gio` и ждёт ответа Avahi/WSDD — не занимаем
    // этим поток async-рантайма.
    let manager = state.network().clone();
    tauri::async_runtime::spawn_blocking(move || manager.discover())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn network_list_mounts(state: State<'_, AppState>) -> Vec<MountHandle> {
    state.network().list_mounts()
}

/// Превращает путь из drag&drop в запрос на открытие.
/// Сетевые URI распознаёт без монтирования — фронтенд сам решит,
/// подключать шару или открыть уже смонтированную.
#[tauri::command]
pub fn resolve_path(state: State<'_, AppState>, path: String) -> Result<cli::OpenRequest, String> {
    let request = if crate::network::is_supported(&path) {
        cli::OpenRequest::from_url(&path, true)
            .ok_or_else(|| format!("unsupported network URL: {path}"))?
    } else {
        cli::OpenRequest::from_path(Path::new(&path), true)
            .ok_or_else(|| format!("path not found: {path}"))?
    };
    if let Some(dir) = request.dir() {
        state.allow(&dir);
    }
    Ok(request)
}

/// Расширения, которые могут исполниться или подменить открытие: запуск
/// только после явного подтверждения пользователя. Список намеренно широк:
/// лишнее подтверждение дешевле unintended-запуска.
const EXECUTABLE_EXTS: &[&str] = &[
    "desktop", "sh", "bash", "zsh", "fish", "csh", "ksh", "appimage", "run", "py", "pl", "rb",
    "exe", "bat", "cmd", "msi", "msc", "scr", "com", "pif", "lnk", "hta", "vbs", "vbe", "jse",
    "js", "wsf", "wsh", "ps1", "psm1", "cpl", "app", "deb", "rpm",
];

/// Файл опасен, если расширение из списка или (unix) у него есть хотя бы
/// один бит исполнения: системный опенер может запустить скрипт без
/// расширения.
fn is_dangerous(canonical: &Path) -> bool {
    let ext = fastview_core::classify::extension(canonical).unwrap_or_default();
    if EXECUTABLE_EXTS.contains(&ext.as_str()) {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(canonical) {
            return meta.permissions().mode() & 0o111 != 0;
        }
    }
    false
}

#[tauri::command]
pub fn open_external(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<(), String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }

    if canonical.is_dir() {
        return open::that(&canonical).map_err(|e| e.to_string());
    }

    if is_dangerous(&canonical) {
        // Подтверждение принадлежит бэкенду: диалог вебвью подделываем
        // скомпрометированным фронтом, а нативный диалог — жест пользователя
        // (ADR 0002, §3). Команда возвращает управление сразу, результат
        // обрабатывает callback.
        confirm_and_open(app, &canonical);
        return Ok(());
    }

    open::that(&canonical).map_err(|e| e.to_string())
}

fn confirm_and_open(app: AppHandle, path: &Path) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let path = path.to_path_buf();
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let message =
        format!("Файл «{name}» может быть исполняемым или запускать команды.\nОткрыть его?");
    app.dialog()
        .message(message)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancel)
        .show(move |confirmed| {
            if confirmed && let Err(error) = open::that(path) {
                crate::debug_log(&format!("open_external failed: {error}"));
            }
        });
}

/// Текст буфера обмена для вставки в поле ввода из Edit-меню macOS.
///
/// Клик по нативному меню не является жестом webview, поэтому
/// `document.execCommand("paste")` и `navigator.clipboard.readText()`
/// в WKWebView могут быть отклонены. Читаем pasteboard на стороне Rust —
/// это работает всегда (macOS не запрашивает разрешение на чтение).
#[cfg(target_os = "macos")]
#[tauri::command]
pub fn clipboard_read() -> Result<String, String> {
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.get_text())
        .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub fn clipboard_read() -> Result<String, String> {
    Err("clipboard read is only wired up for the macOS Edit menu".into())
}

/// Запись текста в буфер обмена для Copy/Cut в полях ввода из меню.
/// Заодно не зависит от жеста: execCommand('copy') из обработчика
/// меню-события WKWebView тоже может отклонить.
#[cfg(target_os = "macos")]
#[tauri::command]
pub fn clipboard_write(text: String) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_text(text))
        .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub fn clipboard_write(_text: String) -> Result<(), String> {
    Err("clipboard write is only wired up for the macOS Edit menu".into())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        AppState, MediaUnavailableReason, PrefetchClass, VideoPlayback, canonical_future_path,
        choose_initial_dir, cli, copy_recursive, paste_into, paste_sources, prefetch_class,
        record_clipboard_dir, sanitize_name, transfer_paths, unique_target, video_playback,
        video_playback_after,
    };
    use crate::video_proxy::{ProxyMedia, ProxyOutcome, ProxyUnavailableReason};

    #[test]
    fn prepared_video_is_the_only_playable_proxy_outcome() {
        let result = video_playback(Ok(ProxyOutcome::Ready(ProxyMedia {
            path: "/cache/v4-clip.mp4".into(),
            loop_hint: true,
        })))
        .unwrap();

        assert_eq!(
            result,
            VideoPlayback::Play {
                path: "/cache/v4-clip.mp4".into(),
                loop_hint: true,
            }
        );
    }

    #[test]
    fn failed_video_preparation_is_not_returned_as_raw_source() {
        let failed = video_playback(Err("ffmpeg завершился с кодом 1".into())).unwrap();
        let missing = video_playback(Ok(ProxyOutcome::Unavailable(
            ProxyUnavailableReason::FfmpegMissing,
        )))
        .unwrap();
        let too_large = video_playback(Ok(ProxyOutcome::Unavailable(
            ProxyUnavailableReason::SourceTooLarge,
        )))
        .unwrap();

        assert_eq!(
            failed,
            VideoPlayback::Unavailable(MediaUnavailableReason::TranscodeFailed)
        );
        assert_eq!(
            missing,
            VideoPlayback::Unavailable(MediaUnavailableReason::FfmpegMissing)
        );
        assert_eq!(
            too_large,
            VideoPlayback::Unavailable(MediaUnavailableReason::SourceTooLarge)
        );
    }

    #[test]
    fn cancelled_video_preparation_is_not_a_playback_error() {
        assert_eq!(
            video_playback(Err("cancelled".into())).unwrap_err(),
            "cancelled"
        );
    }

    #[test]
    fn stale_async_preparation_result_is_cancelled() {
        let cancel = std::sync::atomic::AtomicBool::new(true);
        let result = Ok(ProxyOutcome::Ready(ProxyMedia {
            path: "/cache/v4-clip.mp4".into(),
            loop_hint: false,
        }));

        assert_eq!(
            video_playback_after(result, &cancel).unwrap_err(),
            "cancelled"
        );
    }

    /// Регрессия: Ctrl+C в папке без whitelist → переход в другую папку →
    /// вставка должен копировать файл, оставляя источник на месте.
    #[test]
    fn copy_from_previous_folder_passes_paste_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("from");
        let into = tmp.path().join("into");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&into).unwrap();
        let file = from.join("a.txt");
        std::fs::write(&file, b"copy-me").unwrap();
        let paths = vec![file.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.set_current(&from);
        record_clipboard_dir(&state, &paths, false).unwrap();
        state.set_current(&into);

        // Без жеста Ctrl+C источник вне whitelist отклоняется, как раньше.
        let bare = AppState::default();
        bare.set_current(&into);
        assert_eq!(
            paste_sources(&bare, &paths, false).unwrap_err(),
            "path outside opened folder"
        );

        let sources = paste_sources(&state, &paths, false).unwrap();
        let created = transfer_paths(&into, &sources, false).unwrap();
        assert_eq!(
            created,
            vec![into.join("a.txt").to_string_lossy().into_owned()]
        );
        assert!(file.exists(), "источник остаётся на месте");
        assert_eq!(std::fs::read(into.join("a.txt")).unwrap(), b"copy-me");
    }

    /// Новый Ctrl+C в другой папке заменяет папку копирования: старые
    /// источники из первой папки больше не разрешены.
    #[test]
    fn new_copy_gesture_replaces_copy_source() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        let c = tmp.path().join("c");
        for dir in [&a, &b, &c] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let from_a = a.join("a.txt");
        let from_c = c.join("c.txt");
        std::fs::write(&from_a, b"a").unwrap();
        std::fs::write(&from_c, b"c").unwrap();
        let paths_a = vec![from_a.to_string_lossy().into_owned()];
        let paths_c = vec![from_c.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.set_current(&a);
        record_clipboard_dir(&state, &paths_a, false).unwrap();
        state.set_current(&c);
        record_clipboard_dir(&state, &paths_c, false).unwrap();
        state.set_current(&b);

        assert_eq!(
            paste_sources(&state, &paths_a, false).unwrap_err(),
            "path outside opened folder",
            "старая папка копирования больше не разрешена"
        );
        assert!(paste_sources(&state, &paths_c, false).is_ok());
    }

    /// Пустой список путей — no-op: уже зафиксированная папка копирования
    /// не сбрасывается, и открытая папка для этого не требуется.
    #[test]
    fn empty_copy_gesture_preserves_copy_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("from");
        let into = tmp.path().join("into");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&into).unwrap();
        let file = from.join("a.txt");
        std::fs::write(&file, b"a").unwrap();
        let paths = vec![file.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.set_current(&from);
        record_clipboard_dir(&state, &paths, false).unwrap();
        state.set_current(&into);

        let fresh = AppState::default();
        assert!(
            record_clipboard_dir(&fresh, &[], false).is_ok(),
            "пустой жест не падает без открытой папки"
        );
        assert!(
            record_clipboard_dir(&state, &[], false).is_ok(),
            "пустой жест с открытой папкой тоже no-op"
        );
        let sources = paste_sources(&state, &paths, false).unwrap();
        assert_eq!(sources, vec![file.canonicalize().unwrap()]);
    }

    /// Повторная вставка одного и того же скопированного файла без нового
    /// Ctrl+C работает и в первой, и во второй папке назначения, а в той же
    /// папке создаёт копию с суффиксом ` (1)`.
    #[test]
    fn repeated_copy_paste_works_without_new_gesture() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let from = root.join("from");
        let first = root.join("first");
        let second = root.join("second");
        for dir in [&from, &first, &second] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let file = from.join("a.txt");
        std::fs::write(&file, b"copy-me").unwrap();
        let paths = vec![file.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.set_current(&from);
        record_clipboard_dir(&state, &paths, false).unwrap();

        state.set_current(&first);
        let created_first = paste_into(&state, &paths, &first.to_string_lossy(), false).unwrap();
        assert_eq!(
            created_first,
            vec![first.join("a.txt").to_string_lossy().into_owned()]
        );

        state.set_current(&second);
        let created_second = paste_into(&state, &paths, &second.to_string_lossy(), false).unwrap();
        assert_eq!(
            created_second,
            vec![second.join("a.txt").to_string_lossy().into_owned()]
        );
        // Ещё одна вставка в первую папку получает суффикс ` (1)`.
        state.set_current(&first);
        let created_again = paste_into(&state, &paths, &first.to_string_lossy(), false).unwrap();
        assert_eq!(
            created_again,
            vec![first.join("a (1).txt").to_string_lossy().into_owned()]
        );
        assert!(file.exists(), "источник остаётся на месте");
        assert_eq!(std::fs::read(first.join("a.txt")).unwrap(), b"copy-me");
        assert_eq!(std::fs::read(second.join("a.txt")).unwrap(), b"copy-me");
        assert_eq!(std::fs::read(first.join("a (1).txt")).unwrap(), b"copy-me");
    }

    /// Назначение внутри whitelist, но не текущая папка, отклоняется
    /// отдельным сообщением до любых операций с файлами.
    #[test]
    fn paste_destination_outside_current_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let current = root.join("current");
        let sibling = root.join("sibling");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let source = current.join("a.txt");
        std::fs::write(&source, b"copy-me").unwrap();
        let paths = vec![source.to_string_lossy().into_owned()];

        let state = AppState::default();
        state.allow(&root);
        state.set_current(&current);
        assert_eq!(
            paste_into(&state, &paths, &sibling.to_string_lossy(), false).unwrap_err(),
            "вставлять можно только в открытую папку"
        );
        assert!(
            !sibling.join("a.txt").exists(),
            "файл в sibling не создаётся при отклонённой вставке"
        );
    }

    /// Приоритет ошибок cut: сначала whitelist (`path outside opened folder`),
    /// затем принадлежность папке последнего Ctrl+X.
    #[test]
    fn cut_source_errors_keep_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let from = root.join("from");
        let other = root.join("other");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let allowed_file = from.join("a.txt");
        std::fs::write(&allowed_file, b"a").unwrap();

        let state = AppState::default();
        state.allow(&root);
        state.set_current(&from);
        state.set_cut_dir(&from);
        state.set_current(&other);

        let allowed_paths = vec![allowed_file.to_string_lossy().into_owned()];
        assert!(
            paste_sources(&state, &allowed_paths, true).is_ok(),
            "источник из whitelist и cut_dir проходит проверку"
        );

        // Отдельный tempdir вне whitelist `root`.
        let outside_dir = tempfile::tempdir().unwrap();
        let outside = outside_dir.path().join("outside.txt");
        std::fs::write(&outside, b"x").unwrap();
        let outside_paths = vec![outside.to_string_lossy().into_owned()];
        assert_eq!(
            paste_sources(&state, &outside_paths, true).unwrap_err(),
            "path outside opened folder",
            "источник вне whitelist отклоняется первым"
        );

        let other_file = other.join("b.txt");
        std::fs::write(&other_file, b"b").unwrap();
        let wrong_cut_dir = vec![other_file.to_string_lossy().into_owned()];
        assert_eq!(
            paste_sources(&state, &wrong_cut_dir, true).unwrap_err(),
            format!(
                "{}: перемещать можно только файлы, вырезанные в открытой папке",
                other_file.canonicalize().unwrap().display()
            ),
            "источник из whitelist вне cut_dir даёт сообщение о вырезании"
        );
    }

    /// Селектор дисков: буквы валидные, метки не пустые.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_drive_list_is_sane() {
        let drives = super::windows_drives();
        assert!(!drives.is_empty(), "в системе есть хотя бы один диск");
        for drive in &drives {
            let mut chars = drive.letter.chars();
            let letter = chars.next().unwrap();
            assert_eq!(chars.next(), Some(':'));
            assert_eq!(chars.next(), None);
            assert!(letter.is_ascii_uppercase());
            assert!(drive.label.as_deref().is_none_or(|label| !label.is_empty()));
        }
    }

    #[test]
    fn initial_dir_priority() {
        let tmp = tempfile::tempdir().unwrap();
        let fastview = tmp.path().join("fv");
        let last = tmp.path().join("last");
        let home = tmp.path().join("home");
        for path in [&fastview, &last, &home] {
            std::fs::create_dir_all(path).unwrap();
        }

        let file_request = cli::OpenRequest {
            path: tmp.path().join("a.txt").to_string_lossy().into_owned(),
            open_preview: true,
            is_dir: false,
            is_network: false,
        };

        // Аргумент CLI выигрывает у всех.
        assert_eq!(
            choose_initial_dir(
                Some(&file_request),
                Some(fastview.clone()),
                Some(last.to_string_lossy().into_owned()),
                Some(home.clone()),
            ),
            Some(tmp.path().join("a.txt").parent().unwrap().to_path_buf())
        );

        // FASTVIEW_DIR важнее последней папки.
        assert_eq!(
            choose_initial_dir(
                None,
                Some(fastview.clone()),
                Some(last.to_string_lossy().into_owned()),
                Some(home.clone()),
            ),
            Some(fastview.clone())
        );

        // Затем идёт последняя открытая папка.
        assert_eq!(
            choose_initial_dir(
                None,
                None,
                Some(last.to_string_lossy().into_owned()),
                Some(home.clone())
            ),
            Some(last.clone())
        );

        // Несуществующая последняя папка пропускается.
        assert_eq!(
            choose_initial_dir(
                None,
                None,
                Some(tmp.path().join("nope").to_string_lossy().into_owned()),
                Some(home.clone()),
            ),
            Some(home.clone())
        );

        // Ничего нет — старт невозможен.
        assert_eq!(choose_initial_dir(None, None, None, None), None);
    }

    #[test]
    fn prefetch_stops_on_generation_change_or_cancel() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

        let cancel = AtomicBool::new(false);
        let generation = AtomicU64::new(1);
        assert!(!super::prefetch_should_stop(&cancel, &generation, 1));

        generation.store(2, Ordering::SeqCst);
        assert!(super::prefetch_should_stop(&cancel, &generation, 1));

        let generation = AtomicU64::new(1);
        cancel.store(true, Ordering::Relaxed);
        assert!(super::prefetch_should_stop(&cancel, &generation, 1));
    }

    #[test]
    fn prefetch_class_accepts_rendered_formats_and_video_proxies() {
        let tmp = tempfile::tempdir().unwrap();

        let text = tmp.path().join("note.txt");
        std::fs::write(&text, "hello").unwrap();
        assert_eq!(prefetch_class(&text), Some(PrefetchClass::Render));

        let png = tmp.path().join("pixel.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\n").unwrap();
        assert_eq!(prefetch_class(&png), Some(PrefetchClass::Render));

        for name in ["clip.avi", "clip.mkv"] {
            let path = tmp.path().join(name);
            std::fs::write(&path, b"RIFF").unwrap();
            assert_eq!(prefetch_class(&path), Some(PrefetchClass::Video), "{name}");
        }

        // webm проксируется только там, где webview не декодирует его сам.
        let webm = tmp.path().join("clip.webm");
        std::fs::write(&webm, b"RIFF").unwrap();
        assert_eq!(
            prefetch_class(&webm),
            if cfg!(windows) {
                None
            } else {
                Some(PrefetchClass::Video)
            }
        );

        for name in ["doc.docx", "movie.mp4", "archive.zip", "font.ttf"] {
            let path = tmp.path().join(name);
            std::fs::write(&path, b"PK\x03\x04").unwrap();
            assert_eq!(prefetch_class(&path), None, "{name} не предзагружается");
        }
    }

    #[test]
    fn sanitize_rejects_paths() {
        assert!(sanitize_name("..").is_err());
        assert!(sanitize_name("a/b").is_err());
        assert!(sanitize_name("a\\b").is_err());
        assert!(sanitize_name("  ").is_err());
        assert_eq!(sanitize_name("  name.txt ").unwrap(), "name.txt");
    }

    #[test]
    fn unique_target_adds_suffix() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert_eq!(unique_target(dir, "a.txt".as_ref()), dir.join("a.txt"));
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        assert_eq!(unique_target(dir, "a.txt".as_ref()), dir.join("a (1).txt"));
    }

    #[test]
    fn copies_directories_recursively() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/file.txt"), b"data").unwrap();

        let dst = tmp.path().join("dst");
        copy_recursive(&src, &dst).unwrap();

        assert_eq!(std::fs::read(dst.join("sub/file.txt")).unwrap(), b"data");
    }

    /// Перенос файла из папки, где он был вырезан, в подпапку: бэкенд
    /// запоминает папку вырезания, поэтому источник больше не обязан
    /// лежать в папке назначения (регрессия «можно перемещать только
    /// внутри открытой папки» при Ctrl+X → переход в подпапку → Ctrl+V).
    #[test]
    fn cut_moves_file_into_subfolder() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path();
        let file = parent.join("images.rpa");
        std::fs::write(&file, b"RPA-3.0").unwrap();
        let subdir = parent.join("111");
        std::fs::create_dir(&subdir).unwrap();

        let created = transfer_paths(&subdir, &[file], true).unwrap();

        assert_eq!(
            created,
            vec![subdir.join("images.rpa").to_string_lossy().into_owned()]
        );
        assert!(!parent.join("images.rpa").exists(), "исходник перенесён");
        assert_eq!(
            std::fs::read(subdir.join("images.rpa")).unwrap(),
            b"RPA-3.0",
        );
    }

    /// Вставка в ту же папку, где файл и лежит, ничего не делает.
    #[test]
    fn cut_into_same_parent_is_noop() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();

        let created = transfer_paths(tmp.path(), &[file], true).unwrap();

        assert!(created.is_empty());
        assert!(tmp.path().join("a.txt").exists());
    }

    /// Папку нельзя вложить в саму себя.
    #[test]
    fn cut_rejects_folder_into_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("out");
        let child = parent.join("111");
        std::fs::create_dir_all(&child).unwrap();

        let error = transfer_paths(&child, &[parent], true).unwrap_err();

        assert!(error.contains("нельзя вложить"), "{error}");
    }

    /// Копирование оставляет источник на месте.
    #[test]
    fn copy_keeps_source() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let subdir = tmp.path().join("dest");
        std::fs::create_dir(&subdir).unwrap();

        let created = transfer_paths(&subdir, &[file], false).unwrap();

        assert_eq!(created.len(), 1);
        assert!(tmp.path().join("a.txt").exists());
        assert!(subdir.join("a.txt").exists());
    }

    #[test]
    fn canonical_future_path_resolves_missing_tail() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("a/b/c");
        let canonical = canonical_future_path(&target).unwrap();

        assert!(canonical.ends_with(Path::new("a").join("b").join("c")));
        assert!(!target.exists(), "проверка не должна создавать каталог");
    }
}
