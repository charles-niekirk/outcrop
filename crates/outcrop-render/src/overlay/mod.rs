mod font;

use std::{fmt::Write as _, time::Duration};

use egui::{Color32, Rect, RichText, Vec2, epaint};

use crate::{FrameStats, Pass, PassSetup, Prepare, Stage};

/// Frames in the graph.
const HISTORY: usize = 240;
/// Height of the graph in points, and the frame time that fills it.
const GRAPH_HEIGHT: f32 = 60.0;
const GRAPH_LIMIT: Duration = Duration::from_millis(33);
/// Points per font pixel, before rounding to whole screen pixels.
const TEXT_SCALE: f32 = 1.5;

/// The developer overlay: frame time graph, pass timings, adapter and lines from the caller.
///
/// It only shows things. It takes no input and never changes what else is drawn. While hidden
/// it costs nothing but keeping the frame times; while shown, egui allocates every frame.
pub(crate) struct DebugOverlay {
    adapter: String,
    context: egui::Context,
    painter: egui_wgpu::Renderer,
    /// A ring; `next` is the oldest entry.
    history: [Duration; HISTORY],
    next: usize,
    primitives: Vec<epaint::ClippedPrimitive>,
    /// Textures the last painted frame was the last to use.
    to_free: Vec<egui::TextureId>,
    screen: egui_wgpu::ScreenDescriptor,
}

impl DebugOverlay {
    pub fn new(setup: &PassSetup<'_>) -> Self {
        let context = egui::Context::default();
        context.set_fonts(egui::FontDefinitions::empty());
        context.add_glyph_rasterizer(font::rasterizer());
        Self {
            adapter: setup.gpu.describe(),
            context,
            painter: egui_wgpu::Renderer::new(
                &setup.gpu.device,
                setup.color_format,
                egui_wgpu::RendererOptions {
                    dithering: false,
                    ..Default::default()
                },
            ),
            history: [Duration::ZERO; HISTORY],
            next: 0,
            primitives: Vec::new(),
            to_free: Vec::new(),
            screen: egui_wgpu::ScreenDescriptor {
                size_in_pixels: [1, 1],
                pixels_per_point: 1.0,
            },
        }
    }

    /// Oldest first.
    fn history(&self) -> impl Iterator<Item = Duration> {
        let (newer, older) = self.history.split_at(self.next);
        older.iter().chain(newer).copied()
    }

    fn report(&self, stats: &FrameStats, extra: &str) -> String {
        let mut text = format!("{}\n", self.adapter);
        let frame = stats.interval.unwrap_or_default();
        let worst = self.history().max().unwrap_or_default();
        let fps = if frame.is_zero() {
            0.0
        } else {
            1.0 / frame.as_secs_f64()
        };
        // Writing to a string cannot fail.
        let _ = writeln!(text, "frame {} ms  {fps:4.0} fps", ms(Some(frame)));
        let _ = writeln!(text, "worst {} ms  of {HISTORY}", ms(Some(worst)));
        let _ = writeln!(text, "\n{:<12}{:>7}{:>7}", "ms", "cpu", "gpu");
        let _ = writeln!(
            text,
            "{:<12}{}{}",
            "total",
            ms(Some(stats.cpu)),
            ms(stats.gpu)
        );
        for pass in &stats.passes {
            let _ = writeln!(
                text,
                "{:<12}{}{}",
                pass.name,
                ms(Some(pass.cpu)),
                ms(pass.gpu)
            );
        }
        if !extra.is_empty() {
            let _ = write!(text, "\n{extra}");
        }
        text.truncate(text.trim_end().len());
        text
    }
}

/// Seven characters wide.
fn ms(time: Option<Duration>) -> String {
    time.map_or_else(
        || format!("{:>7}", "-"),
        |t| format!("{:7.2}", t.as_secs_f64() * 1e3),
    )
}

fn graph(ui: &mut egui::Ui, history: impl Iterator<Item = Duration>) {
    let size = Vec2::new(HISTORY as f32, GRAPH_HEIGHT);
    let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let mut mesh = egui::Mesh::default();
    let y = |time: Duration| {
        let share = time.as_secs_f32() / GRAPH_LIMIT.as_secs_f32();
        area.bottom() - share.min(1.0) * GRAPH_HEIGHT
    };
    for (i, time) in history.enumerate() {
        let x = area.left() + i as f32;
        let colour = match time.as_micros() {
            0..=8_500 => Color32::from_rgb(90, 200, 120),
            8_501..=17_500 => Color32::from_rgb(220, 200, 90),
            _ => Color32::from_rgb(230, 100, 80),
        };
        let bar = Rect::from_min_max((x, y(time)).into(), (x + 1.0, area.bottom()).into());
        mesh.add_colored_rect(bar, colour);
    }
    // 120 and 60 frames per second.
    for micros in [8_333, 16_667] {
        let line = y(Duration::from_micros(micros));
        let line = Rect::from_x_y_ranges(area.x_range(), line..=line + 1.0);
        mesh.add_colored_rect(line, Color32::from_white_alpha(70));
    }
    ui.painter().add(mesh);
}

impl Pass for DebugOverlay {
    fn name(&self) -> &'static str {
        "overlay"
    }

    fn stage(&self) -> Stage {
        Stage::Overlay
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        if let Some(interval) = ctx.stats.interval {
            self.history[self.next] = interval;
            self.next = (self.next + 1) % HISTORY;
        }
        self.primitives.clear();
        // The frame that still used these has been submitted by now.
        for id in self.to_free.drain(..) {
            self.painter.free_texture(&id);
        }
        let Some(overlay) = ctx.frame.overlay else {
            return;
        };

        let scale = if overlay.scale.is_finite() {
            overlay.scale.clamp(0.5, 8.0)
        } else {
            1.0
        };
        let (width, height) = ctx.size;
        self.screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: scale,
        };
        let points = Vec2::new(width as f32, height as f32) / scale;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Default::default(), points)),
            max_texture_side: Some(ctx.gpu.device.limits().max_texture_dimension_2d as usize),
            ..Default::default()
        };
        input
            .viewports
            .entry(input.viewport_id)
            .or_default()
            .native_pixels_per_point = Some(scale);

        // Whole screen pixels per font pixel keep the text sharp.
        let text_size = (TEXT_SCALE * scale).round().max(1.0) * font::HEIGHT as f32 / scale;
        let text = RichText::new(self.report(ctx.stats, overlay.text))
            .font(egui::FontId::monospace(text_size))
            .line_height(Some(text_size * 1.25))
            .color(Color32::WHITE);
        let output = self.context.run_ui(input, |ui| {
            // Straight into the root: an `Area` would stay invisible for its first frame.
            egui::Frame::new()
                .fill(Color32::from_black_alpha(225))
                .inner_margin(8.0)
                .outer_margin(8.0)
                .show(ui, |ui| {
                    graph(ui, self.history());
                    ui.add_space(6.0);
                    let label = egui::Label::new(text.clone());
                    ui.add(label.wrap_mode(egui::TextWrapMode::Extend));
                });
        });

        let mut textures = output.textures_delta;
        let gpu = ctx.gpu;
        for (id, deltas) in textures.set.drain() {
            for delta in &deltas {
                self.painter
                    .update_texture(&gpu.device, &gpu.queue, id, delta);
            }
        }
        // Only after painting, which comes later this frame.
        self.to_free.extend(textures.free.drain());
        self.primitives = self.context.tessellate(output.shapes, scale);
        // Only paint callbacks return command buffers, and there are none.
        self.painter.update_buffers(
            &gpu.device,
            &gpu.queue,
            ctx.encoder,
            &self.primitives,
            &self.screen,
        );
    }

    fn visible(&self) -> bool {
        !self.primitives.is_empty()
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        self.painter
            .render(render_pass, &self.primitives, &self.screen);
    }
}
