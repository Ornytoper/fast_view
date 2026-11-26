use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use fastview_core::render::{MAX_PDF_PAGES, PdfPageRenderer, PdfRendered};

use crate::office::file_key;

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
