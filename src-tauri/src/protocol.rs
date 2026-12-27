use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, UNIX_EPOCH},
};

use tauri::http::{Response, StatusCode, header};

/// CSP для активных типов (текст, SVG): внедрённый сценарий не выполняется.
const CONTENT_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:";
/// Политика для HTML (отдельный набор: iframe со своим sandbox).
const HTML_CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:";

use tauri::{AppHandle, Manager};

use fastview_core::classify::mime_for_path;
use fastview_core::{bgb, rpgmvp};

use crate::range::{parse_range, read_range};
use crate::state::AppState;

const MAX_INLINE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_THUMB_PIXELS: u64 = 24_000_000;
const MAX_THUMB_SIDE: u32 = 512;
/// В памяти держим последние миниатюры: перерисовка списка не должна
/// заново декодировать 1080p-картинки.
const THUMB_CACHE_BYTES: usize = 48 * 1024 * 1024;
/// Дисковый кэш миниатюр не должен расти бесконечно.
const THUMB_DISK_BYTES: u64 = 256 * 1024 * 1024;
/// Одновременных декодов немного: иначе прокрутка большой папки занимает
/// все ядра и превью открывается с задержкой.
const THUMB_PARALLEL: usize = 3;

/// Ограничитель одновременных декодов миниатюр.
struct Slots {
    free: Mutex<usize>,
    ready: Condvar,
}

impl Slots {
    fn acquire(&self) -> SlotGuard<'_> {
        let mut free = self.free.lock().unwrap();
        while *free == 0 {
            free = self.ready.wait(free).unwrap();
        }
        *free -= 1;
        SlotGuard { slots: self }
    }
}

struct SlotGuard<'a> {
    slots: &'a Slots,
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        *self.slots.free.lock().unwrap() += 1;
        self.slots.ready.notify_one();
    }
}

fn slots() -> &'static Slots {
    static SLOTS: OnceLock<Slots> = OnceLock::new();
    SLOTS.get_or_init(|| Slots {
        free: Mutex::new(THUMB_PARALLEL),
        ready: Condvar::new(),
    })
}

struct ThumbCache {
    limit: usize,
    entries: HashMap<String, (Arc<Vec<u8>>, Instant)>,
    order: VecDeque<String>,
    bytes: usize,
}

impl Default for ThumbCache {
    fn default() -> Self {
        Self::new(THUMB_CACHE_BYTES)
    }
}

impl ThumbCache {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
        }
    }

    fn get(&mut self, key: &str) -> Option<Arc<Vec<u8>>> {
        let (data, used) = self.entries.get_mut(key)?;
        *used = Instant::now();
        // Обновляем позицию в LRU-очереди за O(n), но при вытеснении ниже
        // мы уже не ищем минимум по всей карте.
        if let Some(position) = self.order.iter().position(|existing| existing == key) {
            self.order.remove(position);
            self.order.push_back(key.to_string());
        }
        Some(Arc::clone(data))
    }

    fn insert(&mut self, key: String, data: Vec<u8>) {
        // Повторная вставка того же ключа: вычитаем старый вес.
        if let Some((old, _)) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.len());
            self.order.retain(|existing| existing != &key);
        }

        self.bytes += data.len();
        self.entries
            .insert(key.clone(), (Arc::new(data), Instant::now()));
        self.order.push_back(key);

        while self.bytes > self.limit {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((data, _)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(data.len());
            }
        }
    }
}

fn thumb_cache() -> &'static Mutex<ThumbCache> {
    static CACHE: OnceLock<Mutex<ThumbCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ThumbCache::default()))
}

fn thumb_key(canonical: &Path, meta: &std::fs::Metadata, size: u32) -> String {
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}|{}|{}|{size}", canonical.display(), meta.len(), modified)
}

/// Удаляет самые старые миниатюры, пока каталог не уложится в лимит.
fn evict_thumbs(directory: &Path, limit: u64) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((
                entry.path(),
                meta.len(),
                meta.modified().unwrap_or(std::time::UNIX_EPOCH),
            ))
        })
        .collect();

    let mut total: u64 = files.iter().map(|(_, size, _)| *size).sum();
    if total <= limit {
        return;
    }

    files.sort_by_key(|(_, _, modified)| *modified);
    for (path, size, _) in files {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

fn disk_key(key: &str) -> String {
    // SHA-256, а не DefaultHasher: ключ строится из управляемых атакующим
    // имён файлов и mtime, а 64-битные хэши коллидируют за ~2^32 попыток
    // (подмена миниатюры чужого файла).
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(key.as_bytes());
    format!("{:x}.png", digest)
}

/// Случайное расширение временного файла: непредсказуемое, чтобы заранее
/// занятый симлинком путь не затирал чужой файл.
fn tmp_extension() -> String {
    let mut random = [0u8; 8];
    getrandom::getrandom(&mut random).ok();
    format!(
        "png.tmp-{}-{}",
        std::process::id(),
        random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

/// Запись с O_EXCL: не следуют по симлинку, на существующем пути падают.
fn write_exclusive(path: &Path, data: &[u8]) -> bool {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(data))
        .is_ok()
}

/// Миниатюра с кэшем в памяти и на диске. Декодирование — самая дорогая
/// часть, поэтому повторные запросы (прокрутка туда-обратно, новая сессия)
/// уже не декодируют файл.
fn thumbnail_cached(
    app: &AppHandle,
    canonical: &Path,
    meta: &std::fs::Metadata,
    size: u32,
) -> Option<Vec<u8>> {
    let key = thumb_key(canonical, meta, size);

    if let Some(hit) = thumb_cache().lock().unwrap().get(&key) {
        return Some((*hit).clone());
    }

    let directory = app.state::<AppState>().cache_dir().join("thumbs");
    let file = directory.join(disk_key(&key));
    if let Ok(data) = std::fs::read(&file)
        && !data.is_empty()
    {
        thumb_cache().lock().unwrap().insert(key, data.clone());
        return Some(data);
    }

    let _slot = slots().acquire();
    // Пока ждали слот, миниатюру мог сделать соседний запрос.
    if let Some(hit) = thumb_cache().lock().unwrap().get(&key) {
        return Some((*hit).clone());
    }

    let search_roots = app.state::<AppState>().allowed_ancestors(canonical);
    let data = thumbnail(canonical, size, Some(&search_roots))?;
    if std::fs::create_dir_all(&directory).is_ok() {
        // Пишем во временный файл и переименовываем: параллельный читатель
        // не увидит недописанный PNG. Имя случайное и O_EXCL: предсказуемое
        // имя (pid+время) можно заранее занять симлинком в каталоге кэша.
        let temporary = file.with_extension(tmp_extension());
        if write_exclusive(&temporary, &data) && std::fs::rename(&temporary, &file).is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        static WRITES: AtomicU64 = AtomicU64::new(0);
        if WRITES.fetch_add(1, Ordering::Relaxed).is_multiple_of(128) {
            evict_thumbs(&directory, THUMB_DISK_BYTES);
        }
    }
    thumb_cache().lock().unwrap().insert(key, data.clone());
    Some(data)
}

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

    if let Some(size) = thumb {
        let data = thumbnail_cached(app, &canonical, &meta, size);
        return match data {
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

    // RPG Maker MV/MZ: отдаём расшифрованный PNG. Range для картинок не нужен.
    // Поиск `System.json` идёт через все посещённые разрешённые корни:
    // корень игры мог быть открыт раньше, чем подпапка с картинкой.
    if rpgmvp::is_encrypted_image(&canonical) {
        let search_roots = app.state::<AppState>().allowed_ancestors(&canonical);
        return match rpgmvp::decode(&canonical, Some(&search_roots)) {
            Ok(data) if data.len() as u64 <= MAX_INLINE_BYTES => {
                file_response("image/png".into(), data)
            }
            Ok(_) => plain(StatusCode::PAYLOAD_TOO_LARGE, "too large"),
            Err(_) => plain(StatusCode::UNSUPPORTED_MEDIA_TYPE, "bad rpgmvp"),
        };
    }

    // .bgb — PNG в base64-тексте (Brothel City и превью эмулятора BGB):
    // отдаём декодированный PNG. Range не нужен, инлайн-лимит как у rpgmvp.
    if bgb_head(&canonical) {
        return match bgb::decode(&canonical) {
            Ok(data) if data.len() as u64 <= MAX_INLINE_BYTES => {
                file_response("image/png".into(), data)
            }
            Ok(_) => plain(StatusCode::PAYLOAD_TOO_LARGE, "too large"),
            Err(_) => plain(StatusCode::UNSUPPORTED_MEDIA_TYPE, "bad bgb"),
        };
    }

    let mime = mime_for_path(&canonical);
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| parse_range(value, meta.len()));

    // Инлайн-лимит не должен отсекать большие PDF: клиент читает их
    // по диапазонам (pdf.js), поэтому проверяем только для полного ответа.
    if range.is_none() && meta.len() > MAX_INLINE_BYTES {
        return plain(StatusCode::PAYLOAD_TOO_LARGE, "too large");
    }

    if let Some((start, end)) = range {
        return match read_range(&canonical, start, end) {
            Ok(data) => {
                let builder = Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, &mime)
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {start}-{end}/{}", meta.len()),
                    )
                    .header(header::CACHE_CONTROL, "no-store")
                    .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
                apply_content_policy(builder, &mime).body(data).unwrap()
            }
            Err(_) => plain(StatusCode::NOT_FOUND, "unreadable"),
        };
    }

    let data = match std::fs::read(&canonical) {
        Ok(data) => data,
        Err(_) => return plain(StatusCode::NOT_FOUND, "unreadable"),
    };

    file_response(mime, data)
}

/// Полный ответ с файлом (без Range): CSP для активных типов.
fn file_response(mime: String, data: Vec<u8>) -> Response<Vec<u8>> {
    let builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime.clone())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    apply_content_policy(builder, &mime).body(data).unwrap()
}

/// Активные типы (текст, SVG, HTML, XHTML) получают CSP, чтобы внедрённый в
/// содержимое сценарий не выполнялся; остальные ответы — без CSP.
fn apply_content_policy(
    builder: tauri::http::response::Builder,
    mime: &str,
) -> tauri::http::response::Builder {
    if mime == "text/html" {
        builder.header(header::CONTENT_SECURITY_POLICY, HTML_CSP)
    } else if mime.starts_with("text/")
        || mime == "image/svg+xml"
        || mime == "application/xhtml+xml"
    {
        builder.header(header::CONTENT_SECURITY_POLICY, CONTENT_CSP)
    } else {
        builder
    }
}

/// Уменьшенная PNG-копия для списка файлов.
fn thumbnail(path: &Path, size: u32, search_roots: Option<&[PathBuf]>) -> Option<Vec<u8>> {
    if rpgmvp::is_encrypted_image(path) {
        let data = rpgmvp::decode(path, search_roots).ok()?;
        return thumbnail_from_bytes(&data, size);
    }
    if bgb_head(path) {
        let data = bgb::decode(path).ok()?;
        return thumbnail_from_bytes(&data, size);
    }
    thumbnail_in_process(path, size).or_else(|| thumbnail_ffmpeg(path, size))
}

/// Проверяет префикс base64-PNG в начале `.bgb`: первые 16 байт файла
/// (полное чтение делает декодер, если проверка пройдена).
fn bgb_head(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 16];
    std::fs::File::open(path)
        .ok()
        .and_then(|mut file| file.read(&mut head).ok())
        .is_some_and(|read| bgb::handles(path, &head[..read]))
}

fn thumbnail_from_bytes(data: &[u8], size: u32) -> Option<Vec<u8>> {
    let reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let (width, height) = reader.into_dimensions().ok()?;
    if u64::from(width) * u64::from(height) > MAX_THUMB_PIXELS {
        return None;
    }

    let image = image::load_from_memory(data).ok()?;
    let mut buffer = std::io::Cursor::new(Vec::new());
    image
        .thumbnail(size, size)
        .write_to(&mut buffer, image::ImageFormat::Png)
        .ok()?;
    Some(buffer.into_inner())
}

fn thumbnail_in_process(path: &Path, size: u32) -> Option<Vec<u8>> {
    // Сначала читаем только заголовок: так гигантская картинка
    // отсекается до полного декодирования. Само декодирование — ниже.
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;

    // Проверяем размеры ДО полного декодирования, чтобы гигантские
    // картинки не съедали память целиком.
    let (width, height) = reader.into_dimensions().ok()?;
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

/// Запасной путь для форматов, которые `image` не декодирует (AVIF, TIFF):
/// уменьшенный PNG отдаёт ffmpeg.
fn thumbnail_ffmpeg(path: &Path, size: u32) -> Option<Vec<u8>> {
    let Some(ffmpeg) = crate::media_tools::ffmpeg_program() else {
        return None;
    };

    let filter = format!("scale={size}:{size}:force_original_aspect_ratio=decrease");
    let output = std::process::Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &filter,
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "-",
        ])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;

    if output.status.success() && !output.stdout.is_empty() {
        Some(output.stdout)
    } else {
        None
    }
}

fn plain(status: StatusCode, message: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(message.as_bytes().to_vec())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::{CONTENT_CSP, HTML_CSP, ThumbCache, evict_thumbs, file_response, thumbnail};
    use tauri::http::header;

    #[test]
    fn active_content_types_get_csp() {
        for mime in ["text/html", "text/plain", "image/svg+xml"] {
            let response = file_response(mime.into(), Vec::new());
            let csp = response
                .headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .unwrap();
            assert_eq!(
                csp,
                if mime == "text/html" {
                    HTML_CSP
                } else {
                    CONTENT_CSP
                }
            );
        }

        // Пассивные типы (png, webp, видео) — без CSP: они загружаются
        // <img>/<video> из документа приложения.
        let response = file_response("image/png".into(), Vec::new());
        assert!(
            response
                .headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .is_none()
        );
    }

    #[test]
    fn disk_thumb_cache_is_trimmed_to_the_limit() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            let path = tmp.path().join(name);
            std::fs::write(&path, vec![0u8; 100]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        evict_thumbs(tmp.path(), 150);

        assert!(!tmp.path().join("a.png").exists(), "самый старый удалён");
        assert!(!tmp.path().join("b.png").exists());
        assert!(tmp.path().join("c.png").exists());
    }

    #[test]
    fn avif_thumbnail_falls_back_to_ffmpeg() {
        if !crate::video_proxy::ffmpeg_available() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let png = tmp.path().join("src.png");
        let made = std::process::Command::new("ffmpeg")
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
        let encoded = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&png)
            .args(["-c:v", "libaom-av1", "-still-picture", "1", "-crf", "40"])
            .arg(&avif)
            .status();
        if !encoded.is_ok_and(|status| status.success()) {
            return;
        }

        let data = thumbnail(&avif, 40, None).expect("миниатюра через ffmpeg");
        assert!(data.starts_with(b"\x89PNG"));
        let image = image::load_from_memory(&data).unwrap();
        assert!(image.width() <= 40 && image.height() <= 40);
    }

    #[test]
    fn thumb_cache_hits_and_evicts_least_recently_used() {
        let mut cache = ThumbCache::new(100);

        cache.insert("a".into(), vec![0u8; 60]);
        cache.insert("b".into(), vec![0u8; 40]);
        assert!(cache.get("b").is_some());
        assert!(cache.get("a").is_some());

        // a использовали последним, значит вытесняться должен b.
        cache.insert("c".into(), vec![0u8; 10]);
        assert!(cache.get("a").is_some());
        assert!(cache.get("b").is_none(), "самый старый вытеснен");
        assert!(cache.get("c").is_some());
    }

    #[test]
    fn makes_small_png_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big.png");
        let image = image::RgbImage::from_fn(400, 200, |x, y| image::Rgb([x as u8, y as u8, 0]));
        image.save(&path).unwrap();

        let data = thumbnail(&path, 48, None).expect("thumbnail");
        let decoded = image::load_from_memory(&data).unwrap();
        assert!(decoded.width() <= 48);
        assert!(decoded.height() <= 48);
    }

    #[test]
    fn non_image_has_no_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("note.txt");
        std::fs::write(&path, b"not an image").unwrap();
        assert!(thumbnail(&path, 48, None).is_none());
    }

    #[test]
    fn bgb_thumbnail_is_png() {
        // .bgb — PNG в base64-тексте без паддинга, с CRLF, как в Brothel City.
        let tmp = tempfile::tempdir().unwrap();
        let png = image::RgbImage::from_fn(100, 80, |x, y| image::Rgb([x as u8, y as u8, 0]));
        let mut buffer = std::io::Cursor::new(Vec::new());
        png.write_to(&mut buffer, image::ImageFormat::Png).unwrap();
        use base64::Engine;
        let text = base64::engine::general_purpose::STANDARD
            .encode(buffer.into_inner())
            .trim_end_matches('=')
            .to_string();
        let (head, tail) = text.split_at(text.len() / 2);
        let path = tmp.path().join("img.bgb");
        std::fs::write(&path, format!("{head}\r\n{tail}\r\n")).unwrap();

        let data = thumbnail(&path, 48, None).expect("миниатюра из .bgb");
        assert!(data.starts_with(b"\x89PNG"), "PNG-миниатюра");
        let decoded = image::load_from_memory(&data).unwrap();
        assert!(decoded.width() <= 48 && decoded.height() <= 48);
    }

    #[test]
    fn bgb_bad_base64_thumbnail_is_none() {
        // Ломаный base64 после валидного префикса: ветка декодирования
        // отвечает ошибкой, миниатюра не падает и не зависает (нет данных).
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("broken.bgb");
        std::fs::write(&path, "iVBORw0KGgoAAAANS!!!!\r\n").unwrap();

        assert!(thumbnail(&path, 48, None).is_none());
    }

    #[test]
    fn bgb_oversized_thumbnail_is_none() {
        // Файл больше лимита (64 МиБ): декодер отсекает по размеру до
        // чтения в память, миниатюры нет.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("huge.bgb");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(fastview_core::bgb::MAX_DECODE_BYTES + 1)
            .unwrap();
        drop(file);

        assert!(thumbnail(&path, 48, None).is_none());
    }
}
