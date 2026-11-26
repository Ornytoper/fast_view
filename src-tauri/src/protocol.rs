use std::path::PathBuf;

use tauri::http::{Response, StatusCode, header};
use tauri::{AppHandle, Manager};

use fastview_core::classify::mime_for_path;

use crate::state::AppState;

const MAX_INLINE_BYTES: u64 = 64 * 1024 * 1024;

pub fn handle(app: &AppHandle, uri: &tauri::http::Uri) -> Response<Vec<u8>> {
    let path = match uri
        .query()
        .and_then(|q| url::form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "p"))
        .map(|(_, v)| PathBuf::from(v.into_owned()))
    {
        Some(path) => path,
        None => return plain(StatusCode::BAD_REQUEST, "missing p"),
    };

    let Ok(canonical) = path.canonicalize() else {
        return plain(StatusCode::NOT_FOUND, "not found");
    };

    if !app.state::<AppState>().is_allowed(&canonical) {
        return plain(StatusCode::FORBIDDEN, "outside allowed roots");
    }

    let meta = match std::fs::metadata(&canonical) {
        Ok(meta) => meta,
        Err(_) => return plain(StatusCode::NOT_FOUND, "unreadable"),
    };
    if meta.len() > MAX_INLINE_BYTES {
        return plain(StatusCode::PAYLOAD_TOO_LARGE, "too large");
    }

    let data = match std::fs::read(&canonical) {
        Ok(data) => data,
        Err(_) => return plain(StatusCode::NOT_FOUND, "unreadable"),
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_for_path(&canonical))
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(data)
        .unwrap()
}

fn plain(status: StatusCode, message: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(message.as_bytes().to_vec())
        .unwrap()
}
