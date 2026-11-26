use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use tauri::http::{Response, StatusCode, header};
use tauri::{AppHandle, Manager};

use fastview_core::classify::mime_for_path;

use crate::state::AppState;

const MAX_INLINE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_THUMB_PIXELS: u64 = 80_000_000;
const MAX_THUMB_SIDE: u32 = 512;
const MAX_RANGE_BYTES: u64 = 16 * 1024 * 1024;

pub fn handle(app: &AppHandle, request: &tauri::http::Request<Vec<u8>>) -> Response<Vec<u8>> {
    let params: Vec<(String, String)> = request
        .uri()
        .query()
        .map(|query| {
            url::form_urlencoded::parse(query.as_bytes())
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect()
        })
        .unwrap_or_default();

    let Some(path) = params
        .iter()
        .find(|(key, _)| key == "p")
        .map(|(_, value)| PathBuf::from(value))
    else {
        return plain(StatusCode::BAD_REQUEST, "missing p");
    };

    let thumb = params
        .iter()
        .find(|(key, _)| key == "thumb")
        .and_then(|(_, value)| value.parse::<u32>().ok())
        .filter(|size| (16..=MAX_THUMB_SIDE).contains(size));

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

    if let Some(size) = thumb {
        return match thumbnail(&canonical, size) {
            Some(data) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "image/png")
                .header(header::CACHE_CONTROL, "private, max-age=300")
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(data)
                .unwrap(),
            None => plain(StatusCode::UNSUPPORTED_MEDIA_TYPE, "no thumbnail"),
        };
    }

    let mime = mime_for_path(&canonical);
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| parse_range(value, meta.len()));

    if let Some((start, end)) = range {
        return match read_range(&canonical, start, end) {
            Ok(data) => Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{}", meta.len()),
                )
                .header(header::CACHE_CONTROL, "no-store")
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(data)
                .unwrap(),
            Err(_) => plain(StatusCode::NOT_FOUND, "unreadable"),
        };
    }

    let data = match std::fs::read(&canonical) {
        Ok(data) => data,
        Err(_) => return plain(StatusCode::NOT_FOUND, "unreadable"),
    };

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime.clone())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");

    if mime == "text/html" {
        builder = builder.header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:",
        );
    }

    builder.body(data).unwrap()
}

/// Поддержка `Range: bytes=start-end` (включая `start-` и `-suffix`).
fn parse_range(value: &str, size: u64) -> Option<(u64, u64)> {
    let spec = value.strip_prefix("bytes=")?;
    let (start, end) = spec.split_once('-')?;
    if size == 0 {
        return None;
    }

    if start.is_empty() {
        let suffix: u64 = end.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = size.saturating_sub(suffix);
        return Some((start, size - 1));
    }

    let start: u64 = start.parse().ok()?;
    if start >= size {
        return None;
    }

    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().ok()?.min(size - 1)
    };
    if end < start {
        return None;
    }

    Some((start, end.min(start + MAX_RANGE_BYTES - 1)))
}

fn read_range(path: &Path, start: u64, end: u64) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(start))?;

    let length = (end - start + 1) as usize;
    let mut buffer = vec![0u8; length];
    let read = file.read(&mut buffer)?;
    buffer.truncate(read);
    Ok(buffer)
}

/// Уменьшенная PNG-копия для списка файлов.
fn thumbnail(path: &Path, size: u32) -> Option<Vec<u8>> {
    let (width, height) = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if u64::from(width) * u64::from(height) > MAX_THUMB_PIXELS {
        return None;
    }

    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;

    let mut buffer = std::io::Cursor::new(Vec::new());
    image
        .thumbnail(size, size)
        .write_to(&mut buffer, image::ImageFormat::Png)
        .ok()?;
    Some(buffer.into_inner())
}

fn plain(status: StatusCode, message: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(message.as_bytes().to_vec())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::{parse_range, thumbnail};

    #[test]
    fn parses_full_range() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
    }

    #[test]
    fn parses_open_ended_range() {
        assert_eq!(parse_range("bytes=100-", 1000), Some((100, 999)));
    }

    #[test]
    fn parses_suffix_range() {
        assert_eq!(parse_range("bytes=-100", 1000), Some((900, 999)));
    }

    #[test]
    fn clamps_range_to_file_size() {
        assert_eq!(parse_range("bytes=0-5000", 1000), Some((0, 999)));
    }

    #[test]
    fn caps_large_range() {
        assert_eq!(
            parse_range("bytes=0-", 64 * 1024 * 1024),
            Some((0, 16 * 1024 * 1024 - 1))
        );
    }

    #[test]
    fn rejects_invalid_ranges() {
        assert_eq!(parse_range("items=0-1", 1000), None);
        assert_eq!(parse_range("bytes=1000-", 1000), None);
        assert_eq!(parse_range("bytes=500-100", 1000), None);
        assert_eq!(parse_range("bytes=0-10", 0), None);
    }

    #[test]
    fn makes_small_png_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big.png");
        let image = image::RgbImage::from_fn(400, 200, |x, y| image::Rgb([x as u8, y as u8, 0]));
        image.save(&path).unwrap();

        let data = thumbnail(&path, 48).expect("thumbnail");
        let decoded = image::load_from_memory(&data).unwrap();
        assert!(decoded.width() <= 48);
        assert!(decoded.height() <= 48);
    }

    #[test]
    fn non_image_has_no_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("note.txt");
        std::fs::write(&path, b"not an image").unwrap();
        assert!(thumbnail(&path, 48).is_none());
    }
}
