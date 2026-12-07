use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use fastview_core::render::OfficeConverter;

const CONVERT_TIMEOUT: Duration = Duration::from_secs(60);
/// Дисковый кэш офисных PDF не должен расти бесконечно.
const OFFICE_CACHE_BYTES: u64 = 512 * 1024 * 1024;

/// Ключ кэша: путь + mtime + размер.
pub fn file_key(path: &Path) -> String {
    // SHA-256: ключ строится из имён файлов, которые задаёт атакующий,
    // и 64-битный DefaultHasher коллидирует за ~2^32 попыток — подмена
    // кэшированного PDF чужим файлом.
    let mut hasher = sha2::Sha256::new();
    use sha2::Digest;
    hasher.update(path.as_os_str().as_encoded_bytes());
    hasher.update([0xff]);

    if let Ok(meta) = fs::metadata(path) {
        hasher.update(meta.len().to_le_bytes());
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        hasher.update(modified.to_le_bytes());
    }

    format!("{:x}", hasher.finalize())
}

/// LibreOffice-конвертер: последовательная очередь + кэш PDF на диске.
pub struct Office {
    cache_dir: PathBuf,
    lock: Arc<Mutex<()>>,
    executable: Option<PathBuf>,
}

impl Office {
    pub fn new(cache_dir: PathBuf, lock: Arc<Mutex<()>>) -> Self {
        Self {
            cache_dir,
            lock,
            executable: find_soffice(),
        }
    }

    /// Найден ли LibreOffice: если нет, рендерер уйдёт в текстовый фолбэк.
    pub fn available(&self) -> bool {
        self.executable.is_some()
    }
}

/// Путь к `soffice` в PATH (только для поиска исполняемого файла).
fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Ищет LibreOffice на всех платформах: PATH, стандартные места установки
/// (macOS: /Applications, Windows: Program Files), реестр Windows.
pub fn find_soffice() -> Option<PathBuf> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND.get_or_init(discover_soffice).clone()
}

fn discover_soffice() -> Option<PathBuf> {
    let (name, exe) = if cfg!(windows) {
        ("soffice.com", "soffice.exe")
    } else {
        ("soffice", "soffice")
    };

    // 1. PATH (Linux-пакеты, самодельные установки).
    if let Some(found) = find_in_path(name) {
        return Some(found);
    }

    // 2. Стандартные места установки.
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        for base in [
            "/Applications/LibreOffice.app/Contents/MacOS",
            &format!(
                "{}/Applications/LibreOffice.app/Contents/MacOS",
                std::env::var_os("HOME")
                    .map(std::path::PathBuf::from)
                    .and_then(|home| home.into_os_string().into_string().ok())
                    .unwrap_or_default()
            ),
        ] {
            candidates.push(PathBuf::from(&base).join(exe));
        }
    } else if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Some(base) = std::env::var_os(var) {
                candidates.push(
                    PathBuf::from(base)
                        .join("LibreOffice")
                        .join("program")
                        .join(exe),
                );
            }
        }
    }
    if let Some(found) = candidates.into_iter().find(|path| path.is_file()) {
        return Some(found);
    }

    // 3. Windows: реестр (InstallPath из деинсталлятора LibreOffice).
    if cfg!(windows)
        && let Some(found) = soffice_from_windows_registry()
    {
        return Some(found);
    }

    None
}

/// `reg query` по разделам LibreOffice — установка не в Program Files.
fn soffice_from_windows_registry() -> Option<PathBuf> {
    let output = Command::new("reg")
        .args(["query", r"HKEY_LOCAL_MACHINE\SOFTWARE\LibreOffice", "/s"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);

    // Ищем любой .exe-путь, из которого можно вычислить папку установки.
    for token in text.split_whitespace().rev() {
        if !token.to_ascii_lowercase().ends_with(".exe") {
            continue;
        }
        let Some(dir) = PathBuf::from(token)
            .parent()
            .map(std::path::Path::to_path_buf)
        else {
            continue;
        };
        // Deинсталлятор лежит в корне установки, soffice.exe — в program/.
        for candidate in [
            dir.join("program").join("soffice.exe"),
            dir.join("soffice.exe"),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

impl OfficeConverter for Office {
    fn convert_to_pdf(&self, source: &Path) -> Result<PathBuf, String> {
        let key = file_key(source);
        let output_dir = self.cache_dir.join("office");
        fs::create_dir_all(&output_dir).map_err(|e| e.to_string())?;

        let target = output_dir.join(format!("{key}.pdf"));
        if target.exists() {
            return Ok(target);
        }

        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        if target.exists() {
            return Ok(target);
        }

        let work = output_dir.join(format!("work-{key}"));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).map_err(|e| e.to_string())?;

        let profile = self.cache_dir.join("lo-profile");
        fs::create_dir_all(&profile).map_err(|e| e.to_string())?;

        if let Err(error) = run_soffice(self.executable.as_deref(), source, &work, &profile) {
            let _ = fs::remove_dir_all(&work);
            return Err(error);
        }

        let pdf = fs::read_dir(&work)
            .map_err(|e| e.to_string())?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "pdf"));

        let Some(pdf) = pdf else {
            let _ = fs::remove_dir_all(&work);
            return Err("LibreOffice не создал PDF".into());
        };

        if fs::rename(&pdf, &target).is_err() {
            fs::copy(&pdf, &target).map_err(|e| e.to_string())?;
        }
        let _ = fs::remove_dir_all(&work);

        evict(&output_dir, OFFICE_CACHE_BYTES, &target);

        Ok(target)
    }
}

/// Удаляет самые старые PDF из офисного кэша, пока он не уложится в лимит.
fn evict(dir: &Path, max_bytes: u64, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            // Не трогаем временные рабочие каталоги `work-*`.
            if path.is_dir() || !path.extension().is_some_and(|ext| ext == "pdf") {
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
            total = total.saturating_sub(size);
        }
    }
}

fn run_soffice(
    executable: Option<&Path>,
    source: &Path,
    out_dir: &Path,
    profile: &Path,
) -> Result<(), String> {
    let profile_uri = format!("file://{}", profile.display());

    // На macOS/Windows soffice обычно не в PATH: берём найденный путь.
    let program = executable.unwrap_or_else(|| Path::new("soffice"));

    let mut child = Command::new(program)
        .arg("--headless")
        .arg("--norestore")
        .arg(format!("-env:UserInstallation={profile_uri}"))
        .arg("--convert-to")
        .arg("pdf")
        .arg("--outdir")
        .arg(out_dir)
        .arg(source)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("не удалось запустить soffice: {e}"))?;

    let started = Instant::now();
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => return Err(format!("soffice завершился с кодом {status}")),
            None if started.elapsed() > CONVERT_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("soffice не уложился в 60 секунд".into());
            }
            None => thread::sleep(Duration::from_millis(100)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_changes_with_file_content() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.txt");
        fs::write(&path, b"one").unwrap();
        let first = file_key(&path);

        fs::write(&path, b"two!").unwrap();
        let second = file_key(&path);

        assert_ne!(first, second);
    }

    #[test]
    fn key_is_stable_without_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.txt");
        fs::write(&path, b"one").unwrap();
        assert_eq!(file_key(&path), file_key(&path));
    }

    #[test]
    #[ignore = "нужны LibreOffice и fixtures"]
    fn converts_fixture_office_documents() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let cache = tempfile::tempdir().unwrap();
        let office = Office::new(cache.path().to_path_buf(), Arc::new(Mutex::new(())));

        for name in ["doc.docx", "doc.odt", "slides.pptx"] {
            let source = repo.join("fixtures/office").join(name);
            if !source.exists() {
                continue;
            }

            let pdf = office.convert_to_pdf(&source).expect(name);
            assert!(pdf.exists(), "{name}: PDF не создан");
            assert!(fs::metadata(&pdf).unwrap().len() > 0, "{name}: пустой PDF");

            let again = office.convert_to_pdf(&source).expect("повтор из кэша");
            assert_eq!(pdf, again, "{name}: кэш не совпал");
        }
    }
}
