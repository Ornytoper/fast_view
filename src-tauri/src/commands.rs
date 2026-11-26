use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::UNIX_EPOCH,
};

use serde::Serialize;
use tauri::{AppHandle, State};

use fastview_core::classify::classify;
use fastview_core::formats::{ArchiveData, TableData};
use fastview_core::listing::Entry;
use fastview_core::listing::list_dir as core_list_dir;
use fastview_core::preview::{HexPreview, MAX_HEX_BYTES, read_head, read_hex_preview};
use fastview_core::preview_cache::CacheKey;
use fastview_core::render::{RenderContext, RenderedPreview, render_preview};
use fastview_core::rpa::RpaArchive;

use crate::cli;
use crate::office::Office;
use crate::pdf::PdfPages;
use crate::settings::Settings;
use crate::state::AppState;
use crate::watcher::DirWatcher;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub dir: String,
    pub file: Option<String>,
    pub open_preview: bool,
}

/// Стартовое состояние: `--preview <file>`, путь из argv, `FASTVIEW_DIR` или `$HOME`.
#[tauri::command]
pub fn bootstrap(state: State<'_, AppState>) -> Result<Bootstrap, String> {
    let args: Vec<String> = std::env::args().collect();

    if let Some(request) = cli::parse_target(&args)
        && let Some(dir) = request.dir()
    {
        let dir = state.allow(&dir);
        return Ok(Bootstrap {
            dir: dir.to_string_lossy().into_owned(),
            file: if request.is_dir {
                None
            } else {
                Some(request.path)
            },
            open_preview: request.open_preview,
        });
    }

    let dir = std::env::var("FASTVIEW_DIR")
        .ok()
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
        .filter(|path| path.is_dir())
        .ok_or_else(|| "cannot determine initial directory".to_string())?;

    let dir = state.allow(&dir);
    Ok(Bootstrap {
        dir: dir.to_string_lossy().into_owned(),
        file: None,
        open_preview: false,
    })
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

    state.allow(&canonical);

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
    },
    Pdf {
        pages: Vec<String>,
        page_count: u32,
        truncated_pages: bool,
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
        return Ok(to_payload(hit, &canonical, &state));
    }

    let render_path = canonical.clone();
    let cache_dir = state.cache_dir().to_path_buf();
    let office_lock = state.office_lock();
    let rendered = tauri::async_runtime::spawn_blocking(move || {
        let office = Office::new(cache_dir.clone(), office_lock);
        let pages = PdfPages::new(cache_dir);
        let ctx = RenderContext {
            cancel: Some(cancel),
            office: Some(&office),
            pdf: Some(&pages),
            ..Default::default()
        };
        render_preview(&render_path, &ctx)
    })
    .await
    .map_err(|e| e.to_string())??;

    state.store(key, rendered.clone());
    Ok(to_payload(rendered, &canonical, &state))
}

/// Готовит превью соседних файлов в фоне; не блокирует UI.
#[tauri::command]
pub async fn prefetch(state: State<'_, AppState>, paths: Vec<String>) -> Result<(), String> {
    let generation = state.generation_handle();
    let expected = generation.load(Ordering::SeqCst);
    let worker_generation = generation.clone();

    let mut jobs: Vec<(PathBuf, CacheKey)> = Vec::new();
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
        if !is_prefetchable(&canonical) {
            continue;
        }
        let key = cache_key(&canonical, &meta);
        if state.cached(&key).is_some() {
            continue;
        }
        jobs.push((canonical, key));
    }

    if jobs.is_empty() {
        return Ok(());
    }

    let rendered = tauri::async_runtime::spawn_blocking(move || {
        let mut ready = Vec::new();
        for (path, key) in jobs {
            if worker_generation.load(Ordering::SeqCst) != expected {
                break;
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

fn is_prefetchable(path: &Path) -> bool {
    const HEAVY: &[&str] = &[
        "pdf", "doc", "docx", "odt", "rtf", "ppt", "pptx", "odp", "zip", "tar", "gz", "tgz", "bz2",
        "xz", "7z", "rar", "zst", "ttf", "otf", "woff", "woff2", "html", "htm", "mp3", "wav",
        "ogg", "flac", "mp4", "webm", "mkv", "avi", "mov",
    ];
    fastview_core::classify::extension(path).is_none_or(|ext| !HEAVY.contains(&ext.as_str()))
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
        RenderedPreview::Media { mime, size, video } => PreviewPayload::Media {
            url: state.media_url(path).unwrap_or_else(|| file_url(path)),
            mime,
            size,
            video,
        },
        RenderedPreview::Pdf {
            pages,
            page_count,
            truncated_pages,
            mime,
            size,
        } => PreviewPayload::Pdf {
            pages: pages.iter().map(|page| file_url(page)).collect(),
            page_count,
            truncated_pages,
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
    format!("fastview://localhost/?p={encoded}")
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractResult {
    pub dest: String,
    pub files: usize,
}

/// Распаковка Ren'Py RPA рядом с архивом: <name>/ или <name> (1)/.
#[tauri::command]
pub async fn extract_archive(
    state: State<'_, AppState>,
    path: String,
) -> Result<ExtractResult, String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }

    let ext = fastview_core::classify::extension(&canonical).unwrap_or_default();
    if ext != "rpa" {
        return Err("распаковка поддерживается только для .rpa".into());
    }

    let archive = RpaArchive::open(&canonical)?;
    let parent = canonical
        .parent()
        .ok_or_else(|| "у архива нет родительской папки".to_string())?;
    let stem = canonical
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive".into());
    let dest = unique_dir(parent, &stem);

    let source = canonical.clone();
    let target = dest.clone();
    let files = tauri::async_runtime::spawn_blocking(move || archive.extract(&source, &target))
        .await
        .map_err(|e| e.to_string())??;

    Ok(ExtractResult {
        dest: dest.to_string_lossy().into_owned(),
        files,
    })
}

fn unique_dir(parent: &Path, stem: &str) -> PathBuf {
    let mut candidate = parent.join(stem);
    let mut index = 1;
    while candidate.exists() {
        candidate = parent.join(format!("{stem} ({index})"));
        index += 1;
    }
    candidate
}

#[tauri::command]
pub fn get_settings() -> Settings {
    Settings::load()
}

#[tauri::command]
pub fn set_settings(settings: Settings) -> Result<(), String> {
    settings.normalized().save()
}

/// Превращает путь из drag&drop в запрос на открытие.
#[tauri::command]
pub fn resolve_path(state: State<'_, AppState>, path: String) -> Result<cli::OpenRequest, String> {
    let request = cli::OpenRequest::from_path(Path::new(&path), true)
        .ok_or_else(|| format!("path not found: {path}"))?;
    if let Some(dir) = request.dir() {
        state.allow(&dir);
    }
    Ok(request)
}

#[tauri::command]
pub fn open_external(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }
    std::process::Command::new("xdg-open")
        .arg(canonical)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::unique_dir;

    #[test]
    fn extract_dir_avoids_collisions() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path();

        assert_eq!(unique_dir(parent, "game"), parent.join("game"));

        std::fs::create_dir(parent.join("game")).unwrap();
        assert_eq!(unique_dir(parent, "game"), parent.join("game (1)"));

        std::fs::create_dir(parent.join("game (1)")).unwrap();
        assert_eq!(unique_dir(parent, "game"), parent.join("game (2)"));
    }
}
