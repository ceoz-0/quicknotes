use gtk::prelude::*;
use gtk::DrawingArea;
use pango::{FontDescription, WrapMode};
use pangocairo::cairo::{Content, Context, RecordingSurface};
use pangocairo::functions::{show_layout, update_layout};

const LAYOUT_SPACING: i32 = 3 * pango::SCALE;

#[derive(Clone, Copy, Debug)]
pub struct CursorMetrics {
    pub x: f64,
    pub y: f64,
    pub height: f64,
}

#[derive(Clone)]
pub struct CachedFrame {
    pub surface: RecordingSurface,
    pub content_height: f64,
    pub cursor: CursorMetrics,
}

struct CachedLayout {
    surface: RecordingSurface,
    layout: pango::Layout,
    usable_width: f64,
    content_height: f64,
    generation: u64,
}

#[derive(Default)]
pub struct RenderCache {
    cached: Option<CachedLayout>,
}

impl RenderCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn needs_rebuild(&self, generation: u64, usable_width: f64) -> bool {
        match &self.cached {
            Some(cache) => {
                cache.generation != generation
                    || (cache.usable_width - usable_width).abs() > f64::EPSILON
            }
            None => true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        widget: &DrawingArea,
        font: &FontDescription,
        text: Option<&str>,
        usable_width: f64,
        cursor_index: i32,
        generation: u64,
        fg_color: (f64, f64, f64),
    ) -> CachedFrame {
        if self.needs_rebuild(generation, usable_width) {
            let text = text.expect("text required when rebuilding render cache");
            let layout = build_layout(widget, font, text, usable_width);
            let recording = RecordingSurface::create(Content::ColorAlpha, None)
                .expect("Failed to create recording surface");
            let ctx = Context::new(&recording).expect("Failed to create cairo context");
            ctx.set_source_rgba(fg_color.0, fg_color.1, fg_color.2, 1.0);
            update_layout(&ctx, &layout);
            show_layout(&ctx, &layout);

            let (_, logical) = layout.extents();
            let content_height = (logical.height() as f64 / pango::SCALE as f64).max(1.0);

            self.cached = Some(CachedLayout {
                surface: recording,
                layout,
                usable_width,
                content_height,
                generation,
            });
        }

        let cache = self.cached.as_ref().expect("render cache unavailable");
        let cursor = cursor_metrics(&cache.layout, cursor_index);
        CachedFrame {
            surface: cache.surface.clone(),
            content_height: cache.content_height,
            cursor,
        }
    }
}

fn build_layout(
    widget: &DrawingArea,
    font: &FontDescription,
    text: &str,
    usable_width: f64,
) -> pango::Layout {
    let layout = widget.create_pango_layout(Some(text));
    layout.set_font_description(Some(font));
    layout.set_wrap(WrapMode::WordChar);
    layout.set_spacing(LAYOUT_SPACING);
    layout.set_width((usable_width * pango::SCALE as f64) as i32);
    layout
}

fn cursor_metrics(layout: &pango::Layout, cursor_index: i32) -> CursorMetrics {
    let scale = pango::SCALE as f64;
    let rect = layout.index_to_pos(cursor_index);
    let mut height = rect.height() as f64 / scale;
    if height <= 0.0 {
        let context = layout.context();
        let metrics = context.metrics(None::<&FontDescription>, None::<&pango::Language>);
        height = (metrics.ascent() + metrics.descent()) as f64 / scale;
        if height <= 0.0 {
            height = 16.0;
        }
    }

    CursorMetrics {
        x: rect.x() as f64 / scale,
        y: rect.y() as f64 / scale,
        height,
    }
}
