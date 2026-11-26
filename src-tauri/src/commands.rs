use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::State;

use fastview_core::classify::{FileKind, classify};
use fastview_core::listing::Entry;
use fastview_core::listing::list_dir as core_list_dir;
use fastview_core::preview::{MAX_TEXT_BYTES, TextPreview, read_head, read_text_preview};

use crate::state::AppState;

#[tauri::command]
pub fn initial_dir(state: State<'_, AppState>) -> Result<String, String> {
    let candidate = std::env::var("FASTVIEW_DIR")
        .ok()
        .map(PathBuf::from)
        .or_else(|| {
            std::env::args()
                .skip(1)
                .find(|arg| !arg.starts_with('-'))
                .map(PathBuf::from)
        })
        .or_else(|| std::env::var("HOME").ok().map(PathBuf::from));

    let dir = candidate
        .filter(|p| p.is_dir())
        .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
        .ok_or_else(|| "cannot determine home directory".to_string())?;

    let canonical = state.allow(&dir);
    Ok(canonical.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn list_dir(state: State<'_, AppState>, path: String) -> Result<Vec<Entry>, String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }
    core_list_dir(&canonical).map_err(|e| e.to_string())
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
    Unsupported {
        mime: String,
        binary: bool,
        size: u64,
        reason: String,
    },
}

#[tauri::command]
pub fn preview(state: State<'_, AppState>, path: String) -> Result<PreviewPayload, String> {
    let canonical = Path::new(&path).canonicalize().map_err(|e| e.to_string())?;
    if !state.is_allowed(&canonical) {
        return Err("path outside opened folder".into());
    }

    let size = std::fs::metadata(&canonical)
        .map_err(|e| e.to_string())?
        .len();
    let head = read_head(&canonical, 8192).map_err(|e| e.to_string())?;
    let classification = classify(&canonical, &head, false);

    match classification.kind {
        FileKind::Text => {
            let text = read_text_preview(&canonical, MAX_TEXT_BYTES).map_err(|e| e.to_string())?;
            Ok(PreviewPayload::Text {
                text,
                mime: classification.mime,
            })
        }
        FileKind::Image => Ok(PreviewPayload::Image {
            url: image_url(&canonical),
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
