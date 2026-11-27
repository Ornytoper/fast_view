use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

use fastview_core::render::{MAX_PDF_PAGES, PdfPageRenderer, PdfRendered};

use crate::office::file_key;

/// Дисковый кэш PDF-страниц не должен расти бесконечно.
const PDF_CACHE_BYTES: u64 = 512 * 1024 * 1024;

/// Рендер страниц PDF в PNG через poppler, с кэшем на диске.
pub struct PdfPages {
    cache_dir: PathBuf,
}

impl PdfPages {
    pub fn new(cache_dir: PathBuf) -> Self {
        Self { cache_dir }
    }
}

impl PdfPageRenderer for PdfPages {
    fn render_pages(&self, pdf: &Path) -> Result<PdfRendered, String> {
        let key = file_key(pdf);
        let dir = self.cache_dir.join("pdf").join(&key);

        if let Some(rendered) = load_cached(&dir) {
            return Ok(rendered);
        }

        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let page_count = pdf_page_count(pdf)?;

        let to_render = page_count.min(MAX_PDF_PAGES as u32).max(1);
        let prefix = dir.join("page");

        let output = Command::new("pdftoppm")
            .arg("-png")
            .arg("-r")
            .arg("110")
            .arg("-f")
            .arg("1")
            .arg("-l")
            .arg(to_render.to_string())
            .arg(pdf)
            .arg(&prefix)
            .output()
            .map_err(|e| format!("не удалось запустить pdftoppm: {e}"))?;

        if !output.status.success() {
            let _ = fs::remove_dir_all(&dir);
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("pdftoppm: {}", stderr.trim()));
        }

        let mut pages = png_pages(&dir);
        if pages.is_empty() {
            let _ = fs::remove_dir_all(&dir);
            return Err("pdftoppm не создал страниц".into());
        }
        pages.truncate(MAX_PDF_PAGES);

        fs::write(dir.join("count"), page_count.to_string()).ok();
        evict(&self.cache_dir.join("pdf"), PDF_CACHE_BYTES, &dir);

        Ok(PdfRendered {
            truncated: page_count > pages.len() as u32,
            pages,
            page_count,
        })
    }
}

fn load_cached(dir: &Path) -> Option<PdfRendered> {
    let page_count: u32 = fs::read_to_string(dir.join("count"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let pages = png_pages(dir);
    if pages.is_empty() {
        return None;
    }

    Some(PdfRendered {
        truncated: page_count > pages.len() as u32,
        pages,
        page_count,
    })
}

fn png_pages(dir: &Path) -> Vec<PathBuf> {
    let mut pages: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "png"))
                .collect()
        })
        .unwrap_or_default();
    pages.sort();
    pages
}

/// Удаляет самые старые подкаталоги PDF-кэша, пока он не уложится в лимит.
/// Каждый документ лежит в своём подкаталоге `<hash>/`.
fn evict(cache_root: &Path, max_bytes: u64, keep: &Path) {
    let Ok(entries) = fs::read_dir(cache_root) else {
        return;
    };
    let mut dirs: Vec<(PathBuf, u64, SystemTime)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let size = dir_size(&path);
            let modified = entry
                .metadata()
                .ok()?
                .modified()
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((path, size, modified))
        })
        .collect();

    let mut total: u64 = dirs.iter().map(|(_, size, _)| *size).sum();
    if total <= max_bytes {
        return;
    }

    dirs.sort_by_key(|(_, _, modified)| *modified);
    for (path, size, _) in dirs {
        if total <= max_bytes {
            break;
        }
        if path.as_path() == keep {
            continue;
        }
        if fs::remove_dir_all(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

fn dir_size(dir: &Path) -> u64 {
    fn walk(dir: &Path, total: &mut u64) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(|entry| entry.ok()) {
            let path = entry.path();
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    walk(&path, total);
                } else if meta.is_file() {
                    *total += meta.len();
                }
            }
        }
    }
    let mut total = 0;
    walk(dir, &mut total);
    total
}

fn pdf_page_count(pdf: &Path) -> Result<u32, String> {
    let output = Command::new("pdfinfo")
        .arg(pdf)
        .output()
        .map_err(|e| format!("не удалось запустить pdfinfo: {e}"))?;

    if !output.status.success() {
        return Err("pdfinfo не смог прочитать PDF".into());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find_map(|line| line.strip_prefix("Pages:"))
        .and_then(|value| value.trim().parse::<u32>().ok())
        .ok_or_else(|| "в PDF не указано число страниц".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "нужны poppler и fixtures"]
    fn renders_fixture_pdf_pages() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let pdf = repo.join("fixtures/office/sample.pdf");
        if !pdf.exists() {
            return;
        }

        let cache = tempfile::tempdir().unwrap();
        let renderer = PdfPages::new(cache.path().to_path_buf());
        let rendered = renderer.render_pages(&pdf).expect("рендер страниц");

        assert!(!rendered.pages.is_empty());
        assert!(rendered.page_count >= 1);
        for page in &rendered.pages {
            assert!(page.exists());
        }

        let again = renderer.render_pages(&pdf).expect("повтор из кэша");
        assert_eq!(rendered.pages, again.pages);
    }
}
