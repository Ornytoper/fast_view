use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

use fastview_core::classify::mime_for_path;

use crate::debug_log;
use crate::range::parse_range;

const MAX_TOKENS: usize = 256;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const STREAM_CHUNK: usize = 256 * 1024;
/// Число потоков-обработчиков: WebKit при проигрывании видео держит
/// несколько соединений и запрашивает диапазоны параллельно (до шести на
/// хост), поэтому пул должен быть не меньше этого лимита.
const WORKER_THREADS: usize = 8;
/// Таймауты чтения и записи: зависший клиент не должен навсегда занимать
/// поток-обработчик (медиа отдаётся синхронно).
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);

/// Локальный HTTP-сервер только для медиа: WebKit не умеет играть видео
/// с кастомной схемы `fastview://`, а по HTTP работает Range и seeking.
pub struct MediaServer {
    port: u16,
    tokens: Arc<Mutex<TokenStore>>,
}

#[derive(Default)]
struct TokenStore {
    map: HashMap<String, (PathBuf, Instant)>,
    order: VecDeque<String>,
}

/// Токены живут ограниченное время: протухший токен больше не даёт доступ
/// к файлу, даже если URL остался в интерфейсе или в логах.
const TOKEN_TTL: Duration = Duration::from_secs(60 * 60);

impl TokenStore {
    fn insert(&mut self, token: String, path: PathBuf) {
        self.map.insert(token.clone(), (path, Instant::now()));
        self.order.push_back(token.clone());
        while self.order.len() > MAX_TOKENS {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.purge_expired();
    }

    fn take(&mut self, token: &str) -> Option<PathBuf> {
        let (path, created) = self.map.get(token)?;
        if created.elapsed() > TOKEN_TTL {
            self.map.remove(token);
            return None;
        }
        Some(path.clone())
    }

    fn purge_expired(&mut self) {
        let expired: Vec<String> = self
            .map
            .iter()
            .filter(|(_, (_, created))| created.elapsed() > TOKEN_TTL)
            .map(|(token, _)| token.clone())
            .collect();
        for token in expired {
            self.map.remove(&token);
            if let Some(position) = self.order.iter().position(|existing| existing == &token) {
                self.order.remove(position);
            }
        }
    }
}

/// Очередь соединений для фиксированного пула потоков.
struct WorkerPool {
    queue: Mutex<VecDeque<TcpStream>>,
    notify: Condvar,
    shutting_down: Mutex<bool>,
}

impl WorkerPool {
    fn new(size: usize, tokens: Arc<Mutex<TokenStore>>) -> Arc<Self> {
        let pool = Arc::new(Self {
            queue: Mutex::new(VecDeque::new()),
            notify: Condvar::new(),
            shutting_down: Mutex::new(false),
        });

        for _ in 0..size {
            let pool = pool.clone();
            let tokens = tokens.clone();
            thread::spawn(move || pool.worker_loop(&tokens));
        }

        pool
    }

    fn worker_loop(&self, tokens: &Arc<Mutex<TokenStore>>) {
        loop {
            let stream = {
                let mut queue = self.queue.lock().unwrap();
                loop {
                    if *self.shutting_down.lock().unwrap() {
                        return;
                    }
                    if let Some(stream) = queue.pop_front() {
                        break stream;
                    }
                    queue = self.notify.wait(queue).unwrap();
                }
            };
            let _ = handle_client(stream, tokens);
        }
    }

    fn submit(&self, stream: TcpStream) {
        let mut queue = self.queue.lock().unwrap();
        queue.push_back(stream);
        self.notify.notify_one();
    }
}

impl MediaServer {
    pub fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let tokens = Arc::new(Mutex::new(TokenStore::default()));

        let pool = WorkerPool::new(WORKER_THREADS, tokens.clone());
        let shared = tokens.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                pool.submit(stream);
            }
        });

        Ok(Self {
            port,
            tokens: shared,
        })
    }

    /// Выдаёт ограниченный по времени URL для файла.
    pub fn url_for(&self, path: &Path) -> String {
        let token = new_token(path);

        if let Ok(mut store) = self.tokens.lock() {
            store.insert(token.clone(), path.to_path_buf());
        }

        format!("http://127.0.0.1:{}/media/{token}", self.port)
    }
}

/// Токен из CSPRNG: 16 байт → 32 hex-символа. Не зависит от пути и
/// времени, перебор невозможен.
fn new_token(_path: &Path) -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("CSPRNG недоступен");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn handle_client(mut stream: TcpStream, tokens: &Arc<Mutex<TokenStore>>) -> std::io::Result<()> {
    // Ограничиваем время ожидания: зависший клиент не должен блокировать
    // поток-обработчик навсегда.
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let mut reader = BufReader::new(stream.try_clone()?);

    let mut request_line = String::new();
    loop {
        let mut byte = [0u8; 1];
        if reader.read(&mut byte)? == 0 {
            break;
        }
        if byte[0] == b'\n' {
            break;
        }
        request_line.push(byte[0] as char);
        if request_line.len() > 1024 {
            return respond(&mut stream, 431, "Request Header Fields Too Large", b"");
        }
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    debug_log(&format!("media {method} {}", mask_token(&target)));

    let mut headers = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if headers.len() + line.len() > MAX_HEADER_BYTES {
            return respond(&mut stream, 431, "Request Header Fields Too Large", b"");
        }
        headers.push_str(&line);
    }

    let target = target.split('?').next().unwrap_or("");
    let path = target
        .strip_prefix("/media/")
        .and_then(|token| tokens.lock().ok()?.take(token));

    let Some(path) = path else {
        return respond(&mut stream, 404, "Not Found", b"not found");
    };

    let Ok(meta) = std::fs::metadata(&path) else {
        return respond(&mut stream, 404, "Not Found", b"missing file");
    };
    if !meta.is_file() {
        return respond(&mut stream, 404, "Not Found", b"not a file");
    }

    let mime = mime_for_path(&path);
    let range = header_value(&headers, "range").and_then(|value| parse_range(value, meta.len()));

    if method == "HEAD" {
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
            meta.len()
        )?;
        return Ok(());
    }

    if method != "GET" {
        return respond(&mut stream, 405, "Method Not Allowed", b"");
    }

    match range {
        Some((start, end)) => {
            let length = end - start + 1;
            write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nContent-Type: {mime}\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                meta.len()
            )?;
            let mut file = File::open(&path)?;
            file.seek(SeekFrom::Start(start))?;
            copy_exact(&mut file, &mut stream, length)?;
        }
        None => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                meta.len()
            )?;
            let mut file = File::open(&path)?;
            std::io::copy(&mut file, &mut stream)?;
        }
    }

    let _ = stream.flush();
    Ok(())
}

fn header_value<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    headers.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if key.trim().eq_ignore_ascii_case(name) {
            Some(value.trim())
        } else {
            None
        }
    })
}

fn copy_exact(file: &mut File, stream: &mut TcpStream, length: u64) -> std::io::Result<()> {
    let mut remaining = length;
    let mut buffer = vec![0u8; STREAM_CHUNK.min(length as usize).max(1)];

    while remaining > 0 {
        let chunk = buffer.len().min(remaining as usize);
        let read = file.read(&mut buffer[..chunk])?;
        if read == 0 {
            break;
        }
        stream.write_all(&buffer[..read])?;
        remaining -= read as u64;
    }
    Ok(())
}

fn respond(stream: &mut TcpStream, status: u16, reason: &str, body: &[u8]) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()
}

/// Токен в пути `/media/<token>/...` — короткоживущий доступ к файлу:
/// в отладочный лог пишем путь без токена, чтобы он не просочился
/// в файл журнала.
fn mask_token(target: &str) -> String {
    match target.split_once("/media/") {
        Some((prefix, rest)) => {
            let tail = rest.find('/').map(|index| &rest[index..]).unwrap_or("");
            format!("{prefix}/media{tail}")
        }
        None => target.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(url: &str, extra: &str) -> (String, Vec<u8>) {
        let rest = url.strip_prefix("http://").unwrap();
        let (address, path) = rest.split_once('/').unwrap();

        let mut stream = TcpStream::connect(address).unwrap();
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: localhost\r\n{extra}Connection: close\r\n\r\n"
        )
        .unwrap();

        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let text = String::from_utf8_lossy(&response).into_owned();
        let head_end = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .map(|index| index + 4)
            .unwrap_or(response.len());
        (text[..head_end].to_string(), response[head_end..].to_vec())
    }

    #[test]
    fn serves_full_file_and_ranges() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("clip.mp4");
        std::fs::write(&path, b"0123456789").unwrap();

        let server = MediaServer::start().unwrap();
        let url = server.url_for(&path);

        let (head, body) = request(&url, "");
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert!(head.contains("Content-Type: video/mp4"));
        assert_eq!(body, b"0123456789");

        let (head, body) = request(&url, "Range: bytes=2-5\r\n");
        assert!(head.starts_with("HTTP/1.1 206 Partial Content"), "{head}");
        assert!(head.contains("Content-Range: bytes 2-5/10"));
        assert_eq!(body, b"2345");

        let (head, body) = request(&url, "Range: bytes=-3\r\n");
        assert!(head.contains("Content-Range: bytes 7-9/10"), "{head}");
        assert_eq!(body, b"789");
    }

    #[test]
    fn rejects_unknown_tokens() {
        let server = MediaServer::start().unwrap();
        let url = format!("http://127.0.0.1:{}/media/deadbeef", server.port);
        let (head, _) = request(&url, "");
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
    }

    #[test]
    fn csp_allows_loopback_images() {
        let config = include_str!("../tauri.conf.json");
        let img_src = config
            .split("img-src")
            .nth(1)
            .and_then(|rest| rest.split(';').next())
            .expect("img-src в CSP");
        assert!(
            img_src.contains("http://127.0.0.1:*"),
            "постеры с медиасервера иначе блокируются CSP: {img_src}"
        );
    }

    #[test]
    fn ignores_query_string_after_token() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("clip.mp4");
        std::fs::write(&path, b"data").unwrap();

        let server = MediaServer::start().unwrap();
        let url = server.url_for(&path);
        let (head, body) = request(&format!("{url}?r=1"), "");
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert_eq!(body, b"data");
    }

    #[test]
    fn rejects_oversized_request_line() {
        let server = MediaServer::start().unwrap();
        let mut stream = TcpStream::connect(format!("127.0.0.1:{}", server.port)).unwrap();
        stream.write_all(&[b'A'; 2048]).unwrap();
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let response = String::from_utf8_lossy(&response);
        assert!(response.contains("431"), "{response}");
    }

    #[test]
    fn tokens_are_unique_per_file() {
        let server = MediaServer::start().unwrap();
        let a = server.url_for(Path::new("/tmp/a.mp4"));
        let b = server.url_for(Path::new("/tmp/b.mp4"));
        assert_ne!(a, b);
    }

    #[test]
    fn mask_token_hides_credential() {
        assert_eq!(mask_token("/media/abc123/video.mp4"), "/media/video.mp4");
        assert_eq!(mask_token("/media/abc123"), "/media");
        assert_eq!(mask_token("/other"), "/other");
    }

    #[test]
    fn tokens_are_csprng_hex() {
        let server = MediaServer::start().unwrap();
        let mut tokens = Vec::new();
        for path in ["/tmp/a.mp4", "/tmp/b.mp4", "/tmp/c.mp4"] {
            let url = server.url_for(Path::new(path));
            let token = url.split("/media/").nth(1).unwrap();
            assert_eq!(token.len(), 32, "токен: {token}");
            assert!(
                token.chars().all(|c| c.is_ascii_hexdigit()),
                "только hex: {token}"
            );
            tokens.push(token.to_string());
        }
        let unique: std::collections::HashSet<&String> = tokens.iter().collect();
        assert_eq!(unique.len(), tokens.len(), "токены не повторяются");
    }
}
