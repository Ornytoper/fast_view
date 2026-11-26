use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, State};

use fastview_core::classify::{FileKind, classify};
use fastview_core::listing::Entry;
use fastview_core::listing::list_dir as core_list_dir;
use fastview_core::preview::{
    HexPreview, MAX_HEX_BYTES, MAX_TEXT_BYTES, TextPreview, read_head, read_hex_preview,
    read_text_preview,
};

use crate::cli;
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
        text: TextPreview,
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

    tauri::async_runtime::spawn_blocking(move || build_preview(&canonical))
        .await
        .map_err(|e| e.to_string())?
}

fn build_preview(path: &Path) -> Result<PreviewPayload, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    let head = read_head(path, 8192).map_err(|e| e.to_string())?;
    let classification = classify(path, &head, false);

    match classification.kind {
        FileKind::Text => {
            let text = read_text_preview(path, MAX_TEXT_BYTES).map_err(|e| e.to_string())?;
            Ok(PreviewPayload::Text {
                text,
                mime: classification.mime,
            })
        }
        FileKind::Image => Ok(PreviewPayload::Image {
            url: image_url(path),
            mime: classification.mime,
            size,
        }),
        kind => Ok(PreviewPayload::Unsupported {
            mime: classification.mime,
            binary: classification.binary,
            size,
            reason: format!("{kind:?}: превью появится на следующем шаге"),
        }),
    }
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

fn image_url(path: &Path) -> String {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    let path = path.to_string_lossy();
    let encoded = utf8_percent_encode(&path, NON_ALPHANUMERIC);
    format!("fastview://localhost/?p={encoded}")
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
