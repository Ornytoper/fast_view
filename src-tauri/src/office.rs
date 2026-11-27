use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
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
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);

    if let Ok(meta) = fs::metadata(path) {
        meta.len().hash(&mut hasher);
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        modified.hash(&mut hasher);
    }

    format!("{:016x}", hasher.finish())
}

/// LibreOffice-конвертер: последовательная очередь + кэш PDF на диске.
pub struct Office {
    cache_dir: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl Office {
    pub fn new(cache_dir: PathBuf, lock: Arc<Mutex<()>>) -> Self {
        Self { cache_dir, lock }
    }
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

        if let Err(error) = run_soffice(source, &work, &profile) {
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

fn run_soffice(source: &Path, out_dir: &Path, profile: &Path) -> Result<(), String> {
    let profile_uri = format!("file://{}", profile.display());

    let mut child = Command::new("soffice")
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
