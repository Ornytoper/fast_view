use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    classify::{Classification, FileKind, classify},
    preview::{TextPreview, read_head, read_text_preview},
};

/// Больше этого размера картинка не отдаётся инлайном (для превью хватает миниатюр).
pub const MAX_INLINE_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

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
            Self::Unsupported { reason, mime, .. } => reason.len() + mime.len() + 64,
        }
    }
}

pub struct RenderContext {
    pub max_text_bytes: usize,
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for RenderContext {
    fn default() -> Self {
        Self {
            max_text_bytes: DEFAULT_MAX_TEXT_BYTES,
            cancel: None,
        }
    }
}

impl RenderContext {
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
        ctx: &RenderContext,
    ) -> Result<RenderedPreview, String>;
}

struct TextRenderer;
struct ImageRenderer;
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
        ctx: &RenderContext,
    ) -> Result<RenderedPreview, String> {
        if ctx.cancelled() {
            return Err("cancelled".into());
        }
        let text = read_text_preview(path, ctx.max_text_bytes).map_err(|e| e.to_string())?;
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
        _ctx: &RenderContext,
    ) -> Result<RenderedPreview, String> {
        let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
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
        _ctx: &RenderContext,
    ) -> Result<RenderedPreview, String> {
        let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        Ok(RenderedPreview::Unsupported {
            mime: class.mime.clone(),
            binary: class.binary,
            size,
            reason: format!("{:?}: превью появится позже", class.kind),
        })
    }
}

static TEXT_RENDERER: TextRenderer = TextRenderer;
static IMAGE_RENDERER: ImageRenderer = ImageRenderer;
static FALLBACK_RENDERER: FallbackRenderer = FallbackRenderer;

pub fn renderers() -> &'static [&'static dyn Renderer] {
    static RENDERERS: [&dyn Renderer; 2] = [&TEXT_RENDERER, &IMAGE_RENDERER];
    &RENDERERS
}

/// Классифицирует файл и отдаёт первому подходящему рендереру.
pub fn render_preview(path: &Path, ctx: &RenderContext) -> Result<RenderedPreview, String> {
    let head = read_head(path, 8192).map_err(|e| e.to_string())?;
    let class = classify(path, &head, false);

    let renderer = renderers()
        .iter()
        .copied()
        .find(|renderer| renderer.supports(&class))
        .unwrap_or(&FALLBACK_RENDERER);

    renderer.render(path, &class, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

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
