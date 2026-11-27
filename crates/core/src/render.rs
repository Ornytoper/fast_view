use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    classify::{Classification, FileKind, classify},
    formats::{ArchiveData, TableData, list_archive, read_table},
    preview::{TextPreview, read_head, read_text_preview_with_head},
};

/// Больше этого размера картинка не отдаётся инлайном (для превью хватает миниатюр).
pub const MAX_INLINE_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_PDF_PAGES: usize = 5;

/// Конвертация офисных документов во временный PDF.
pub trait OfficeConverter: Send + Sync {
    fn convert_to_pdf(&self, source: &Path) -> Result<PathBuf, String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfRendered {
    pub pages: Vec<PathBuf>,
    pub page_count: u32,
    pub truncated: bool,
}

/// Рендер страниц PDF в картинки.
pub trait PdfPageRenderer: Send + Sync {
    fn render_pages(&self, pdf: &Path) -> Result<PdfRendered, String>;
}

/// Результат работы рендерера — ещё без URL протокола (это забота слоя Tauri).
#[derive(Debug, Clone, PartialEq)]
pub enum RenderedPreview {
    Text {
        text: TextPreview,
        mime: String,
    },
    Image {
        mime: String,
        size: u64,
    },
    Table {
        data: TableData,
        mime: String,
        size: u64,
    },
    Archive {
        data: ArchiveData,
        mime: String,
        size: u64,
    },
    Html {
        mime: String,
        size: u64,
    },
    Font {
        mime: String,
        size: u64,
    },
    Media {
        mime: String,
        size: u64,
        video: bool,
    },
    Pdf {
        pages: Vec<PathBuf>,
        page_count: u32,
        truncated_pages: bool,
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

impl RenderedPreview {
    /// Приблизительный вес в байтах для бюджета кэша.
    pub fn weight(&self) -> usize {
        match self {
            Self::Text { text, .. } => text.text.len() + text.encoding.len() + 64,
            Self::Image { .. } => 192,
            Self::Table { data, .. } => {
                data.columns.iter().map(String::len).sum::<usize>()
                    + data
                        .rows
                        .iter()
                        .flat_map(|row| row.iter())
                        .map(String::len)
                        .sum::<usize>()
                    + 128
            }
            Self::Archive { data, .. } => {
                data.entries
                    .iter()
                    .map(|entry| entry.name.len() + 24)
                    .sum::<usize>()
                    + 64
            }
            Self::Html { .. } | Self::Font { .. } | Self::Media { .. } => 256,
            Self::Pdf { pages, .. } => pages.len() * 64 + 128,
            Self::Unsupported { reason, mime, .. } => reason.len() + mime.len() + 64,
        }
    }
}

#[derive(Clone)]
pub struct RenderContext<'a> {
    pub max_text_bytes: usize,
    pub cancel: Option<Arc<AtomicBool>>,
    pub office: Option<&'a dyn OfficeConverter>,
    pub pdf: Option<&'a dyn PdfPageRenderer>,
    /// Голова файла (первые 8 КБ), прочитанная классификатором. Позволяет
    /// текстовому рендереру не открывать файл второй раз.
    pub head: Vec<u8>,
}

impl Default for RenderContext<'_> {
    fn default() -> Self {
        Self {
            max_text_bytes: DEFAULT_MAX_TEXT_BYTES,
            cancel: None,
            office: None,
            pdf: None,
            head: Vec::new(),
        }
    }
}

impl RenderContext<'_> {
    pub fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }
}

pub trait Renderer: Send + Sync {
    fn name(&self) -> &'static str;
    fn supports(&self, class: &Classification) -> bool;
    fn render(
        &self,
        path: &Path,
        class: &Classification,
        ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String>;
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

struct TextRenderer;
struct ImageRenderer;
struct TableRenderer;
struct ArchiveRenderer;
struct HtmlRenderer;
struct FontRenderer;
struct MediaRenderer;
struct PdfRenderer;
struct OfficeRenderer;
struct FallbackRenderer;

impl Renderer for TextRenderer {
    fn name(&self) -> &'static str {
        "text"
    }

    fn supports(&self, class: &Classification) -> bool {
        class.kind == FileKind::Text
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        if ctx.cancelled() {
            return Err("cancelled".into());
        }
        // Голова файла уже прочитана классификатором — передаём её,
        // чтобы не открывать файл заново для детекции кодировки.
        let text = read_text_preview_with_head(path, ctx.max_text_bytes, &ctx.head)
            .map_err(|e| e.to_string())?;
        if ctx.cancelled() {
            return Err("cancelled".into());
        }
        Ok(RenderedPreview::Text {
            text,
            mime: class.mime.clone(),
        })
    }
}

impl Renderer for ImageRenderer {
    fn name(&self) -> &'static str {
        "image"
    }

    fn supports(&self, class: &Classification) -> bool {
        class.kind == FileKind::Image
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        _ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        let size = file_size(path);
        if size > MAX_INLINE_IMAGE_BYTES {
            return Ok(RenderedPreview::Unsupported {
                mime: class.mime.clone(),
                binary: true,
                size,
                reason: "Изображение слишком большое для инлайн-просмотра".into(),
            });
        }
        Ok(RenderedPreview::Image {
            mime: class.mime.clone(),
            size,
        })
    }
}

impl Renderer for TableRenderer {
    fn name(&self) -> &'static str {
        "table"
    }

    fn supports(&self, class: &Classification) -> bool {
        class.kind == FileKind::Table
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        if ctx.cancelled() {
            return Err("cancelled".into());
        }
        let data = read_table(path)?;
        Ok(RenderedPreview::Table {
            data,
            mime: class.mime.clone(),
            size: file_size(path),
        })
    }
}

impl Renderer for ArchiveRenderer {
    fn name(&self) -> &'static str {
        "archive"
    }

    fn supports(&self, class: &Classification) -> bool {
        class.kind == FileKind::Archive
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        if ctx.cancelled() {
            return Err("cancelled".into());
        }
        let data = list_archive(path)?;
        Ok(RenderedPreview::Archive {
            data,
            mime: class.mime.clone(),
            size: file_size(path),
        })
    }
}

impl Renderer for HtmlRenderer {
    fn name(&self) -> &'static str {
        "html"
    }

    fn supports(&self, class: &Classification) -> bool {
        class.kind == FileKind::Html
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        _ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        Ok(RenderedPreview::Html {
            mime: class.mime.clone(),
            size: file_size(path),
        })
    }
}

impl Renderer for FontRenderer {
    fn name(&self) -> &'static str {
        "font"
    }

    fn supports(&self, class: &Classification) -> bool {
        class.kind == FileKind::Font
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        _ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        Ok(RenderedPreview::Font {
            mime: class.mime.clone(),
            size: file_size(path),
        })
    }
}

impl Renderer for MediaRenderer {
    fn name(&self) -> &'static str {
        "media"
    }

    fn supports(&self, class: &Classification) -> bool {
        matches!(class.kind, FileKind::Audio | FileKind::Video)
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        _ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        Ok(RenderedPreview::Media {
            mime: class.mime.clone(),
            size: file_size(path),
            video: class.kind == FileKind::Video,
        })
    }
}

impl Renderer for PdfRenderer {
    fn name(&self) -> &'static str {
        "pdf"
    }

    fn supports(&self, class: &Classification) -> bool {
        class.kind == FileKind::Pdf
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        let Some(renderer) = ctx.pdf else {
            return Ok(RenderedPreview::Unsupported {
                mime: class.mime.clone(),
                binary: true,
                size: file_size(path),
                reason: "Для PDF нужен poppler (pdftoppm)".into(),
            });
        };

        let rendered = renderer.render_pages(path)?;
        Ok(RenderedPreview::Pdf {
            pages: rendered.pages,
            page_count: rendered.page_count,
            truncated_pages: rendered.truncated,
            mime: class.mime.clone(),
            size: file_size(path),
        })
    }
}

impl Renderer for OfficeRenderer {
    fn name(&self) -> &'static str {
        "office"
    }

    fn supports(&self, class: &Classification) -> bool {
        class.kind == FileKind::Office
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        let (Some(converter), Some(pdf_renderer)) = (ctx.office, ctx.pdf) else {
            return Ok(RenderedPreview::Unsupported {
                mime: class.mime.clone(),
                binary: true,
                size: file_size(path),
                reason: "Для офисных документов нужен LibreOffice".into(),
            });
        };

        let pdf = converter.convert_to_pdf(path)?;
        let rendered = pdf_renderer.render_pages(&pdf)?;

        Ok(RenderedPreview::Pdf {
            pages: rendered.pages,
            page_count: rendered.page_count,
            truncated_pages: rendered.truncated,
            mime: "application/pdf".into(),
            size: file_size(path),
        })
    }
}

impl Renderer for FallbackRenderer {
    fn name(&self) -> &'static str {
        "fallback"
    }

    fn supports(&self, _class: &Classification) -> bool {
        true
    }

    fn render(
        &self,
        path: &Path,
        class: &Classification,
        _ctx: &RenderContext<'_>,
    ) -> Result<RenderedPreview, String> {
        Ok(RenderedPreview::Unsupported {
            mime: class.mime.clone(),
            binary: class.binary,
            size: file_size(path),
            reason: format!("{:?}: превью появится позже", class.kind),
        })
    }
}

static TEXT_RENDERER: TextRenderer = TextRenderer;
static IMAGE_RENDERER: ImageRenderer = ImageRenderer;
static TABLE_RENDERER: TableRenderer = TableRenderer;
static ARCHIVE_RENDERER: ArchiveRenderer = ArchiveRenderer;
static HTML_RENDERER: HtmlRenderer = HtmlRenderer;
static FONT_RENDERER: FontRenderer = FontRenderer;
static MEDIA_RENDERER: MediaRenderer = MediaRenderer;
static PDF_RENDERER: PdfRenderer = PdfRenderer;
static OFFICE_RENDERER: OfficeRenderer = OfficeRenderer;
static FALLBACK_RENDERER: FallbackRenderer = FallbackRenderer;

pub fn renderers() -> &'static [&'static dyn Renderer] {
    static RENDERERS: [&dyn Renderer; 9] = [
        &TEXT_RENDERER,
        &IMAGE_RENDERER,
        &TABLE_RENDERER,
        &ARCHIVE_RENDERER,
        &HTML_RENDERER,
        &FONT_RENDERER,
        &MEDIA_RENDERER,
        &PDF_RENDERER,
        &OFFICE_RENDERER,
    ];
    &RENDERERS
}

/// Классифицирует файл и отдаёт первому подходящему рендереру.
pub fn render_preview(path: &Path, ctx: &RenderContext<'_>) -> Result<RenderedPreview, String> {
    let head = read_head(path, 8192).map_err(|e| e.to_string())?;
    let class = classify(path, &head, false);

    let renderer = renderers()
        .iter()
        .copied()
        .find(|renderer| renderer.supports(&class))
        .unwrap_or(&FALLBACK_RENDERER);

    let ctx = RenderContext {
        head,
        max_text_bytes: ctx.max_text_bytes,
        cancel: ctx.cancel.clone(),
        office: ctx.office,
        pdf: ctx.pdf,
    };
    renderer.render(path, &class, &ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeOffice(PathBuf);
    struct FakePdfPages;

    impl OfficeConverter for FakeOffice {
        fn convert_to_pdf(&self, _source: &Path) -> Result<PathBuf, String> {
            Ok(self.0.clone())
        }
    }

    impl PdfPageRenderer for FakePdfPages {
        fn render_pages(&self, pdf: &Path) -> Result<PdfRendered, String> {
            Ok(PdfRendered {
                pages: vec![pdf.to_path_buf()],
                page_count: 3,
                truncated: true,
            })
        }
    }

    #[test]
    fn text_uses_text_renderer() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("note.txt");
        std::fs::write(&path, "Привет").unwrap();

        match render_preview(&path, &RenderContext::default()).unwrap() {
            RenderedPreview::Text { text, mime } => {
                assert_eq!(text.text, "Привет");
                assert_eq!(mime, "text/plain");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn png_uses_image_renderer() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("pixel.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();

        match render_preview(&path, &RenderContext::default()).unwrap() {
            RenderedPreview::Image { mime, .. } => assert_eq!(mime, "image/png"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn csv_uses_table_renderer() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("table.csv");
        std::fs::write(&path, "name,qty\napple,3\n").unwrap();

        match render_preview(&path, &RenderContext::default()).unwrap() {
            RenderedPreview::Table { data, .. } => {
                assert_eq!(data.columns, vec!["name", "qty"]);
                assert_eq!(data.rows.len(), 1);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn zip_uses_archive_renderer() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sample.zip");
        let file = std::fs::File::create(&path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file::<_, ()>("a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut writer, b"x").unwrap();
        writer.finish().unwrap();

        match render_preview(&path, &RenderContext::default()).unwrap() {
            RenderedPreview::Archive { data, .. } => {
                assert_eq!(data.format, "zip");
                assert_eq!(data.entries[0].name, "a.txt");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn docx_without_office_falls_back_to_hint() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.docx");
        std::fs::write(&path, b"PK\x03\x04").unwrap();

        match render_preview(&path, &RenderContext::default()).unwrap() {
            RenderedPreview::Unsupported { reason, .. } => assert!(reason.contains("LibreOffice")),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn docx_converted_with_fake_office() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.docx");
        std::fs::write(&path, b"PK\x03\x04").unwrap();
        let pdf = tmp.path().join("doc.pdf");
        std::fs::write(&pdf, b"%PDF-1.4").unwrap();

        let office = FakeOffice(pdf);
        let pdf_renderer = FakePdfPages;
        let ctx = RenderContext {
            office: Some(&office),
            pdf: Some(&pdf_renderer),
            ..Default::default()
        };

        match render_preview(&path, &ctx).unwrap() {
            RenderedPreview::Pdf {
                pages,
                page_count,
                truncated_pages,
                ..
            } => {
                assert_eq!(pages.len(), 1);
                assert_eq!(page_count, 3);
                assert!(truncated_pages);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn video_and_audio_use_media_renderer() {
        let tmp = tempfile::tempdir().unwrap();

        let video = tmp.path().join("clip.mp4");
        std::fs::write(&video, b"\x00\x00\x00\x18ftypmp42").unwrap();
        match render_preview(&video, &RenderContext::default()).unwrap() {
            RenderedPreview::Media { video: true, .. } => {}
            other => panic!("unexpected {other:?}"),
        }

        let audio = tmp.path().join("tone.mp3");
        std::fs::write(&audio, b"ID3\x04\x00\x00").unwrap();
        match render_preview(&audio, &RenderContext::default()).unwrap() {
            RenderedPreview::Media { video: false, .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn elf_falls_back_to_unsupported() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("true.elf");
        std::fs::write(&path, b"\x7fELF\x02\x01\x01\x00").unwrap();

        match render_preview(&path, &RenderContext::default()).unwrap() {
            RenderedPreview::Unsupported { binary, .. } => assert!(binary),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn cancelled_context_stops_text_render() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("note.txt");
        std::fs::write(&path, "hello").unwrap();

        let cancel = Arc::new(AtomicBool::new(true));
        let ctx = RenderContext {
            cancel: Some(cancel),
            ..Default::default()
        };

        assert_eq!(render_preview(&path, &ctx), Err("cancelled".to_string()));
    }
}
