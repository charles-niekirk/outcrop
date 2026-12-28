//! The interface as it looks. How it behaves is tested in `outcrop-ui`.

mod common;

use common::{camera, draw, packs};
use glam::DVec3;
use outcrop_render::{
    FrameInput, Gpu, Image, Offscreen, Renderer, UiPass,
    testing::{self, Tolerance},
    wgpu,
};
use outcrop_ui::{
    Art, Icon, Lang, Screen, ScreenAction, ScreenCtx, ScreenStack, Ui, UiEvent, Way,
    gallery::Gallery,
};

/// These stand for icons until there are some.
const PICTURES: [&str; 5] = ["sandstone", "stone", "emberbell", "planks", "bricks"];

fn icons(gpu: &Gpu) -> (wgpu::TextureView, Vec<Icon>) {
    let size = wgpu::Extent3d {
        width: 16 * PICTURES.len() as u32,
        height: 16,
        depth_or_array_layers: 1,
    };
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test icons"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let mut parts = vec![];
    for (i, name) in PICTURES.iter().enumerate() {
        let file = packs()[0].join(format!("textures/block/{name}.png"));
        let image = Image::load_png(file).expect("in the base pack");
        let x = i as u32 * 16;
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d { x, y: 0, z: 0 },
                ..texture.as_image_copy()
            },
            &image.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(64),
                rows_per_image: None,
            },
            wgpu::Extent3d { width: 16, ..size },
        );
        parts.push(Icon {
            x: x as u16,
            y: 0,
            w: 16,
            h: 16,
        });
    }
    (texture.create_view(&Default::default()), parts)
}

struct Stage {
    gpu: Gpu,
    renderer: Renderer,
    ui: Ui,
    stack: ScreenStack,
    size: (u32, u32),
}

impl Stage {
    fn new<S: Screen + 'static>(
        size: (u32, u32),
        screen: impl FnOnce(Vec<Icon>) -> S,
    ) -> Option<Self> {
        let gpu = testing::gpu()?;
        let art = Art::load(&packs()).expect("the base pack has the art");
        let lang = Lang::load(&packs(), "en").expect("and the texts");
        let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, size);
        let mut pass = UiPass::new(&renderer.setup(), &art);
        let (texture, parts) = icons(&gpu);
        pass.set_icons(&gpu.device, &texture);
        renderer.add(pass);
        let mut ui = Ui::new(&art, lang);
        ui.resize(size, None);
        let mut stack = ScreenStack::new();
        stack.push(screen(parts));
        Some(Self {
            gpu,
            renderer,
            ui,
            stack,
            size,
        })
    }

    fn shown_after(&mut self, events: &[UiEvent]) -> Image {
        events.iter().for_each(|event| self.ui.push(*event));
        // Two frames per event at the slowest, and one more.
        for _ in 0..=2 * events.len() {
            self.stack.frame(&mut self.ui, &mut ScreenCtx::default());
        }
        assert!(!self.ui.is_busy(), "some events were never acted on");
        let pass: &mut UiPass = self.renderer.pass_mut().expect("there is one");
        pass.show(self.ui.draw_list());
        let frame = FrameInput::new(camera(DVec3::ZERO, 0.0, 0.0, self.size));
        draw(&self.gpu, &mut self.renderer, self.size, &frame)
    }
}

const DOWN: UiEvent = UiEvent::Move(Way::Down);
const RIGHT: UiEvent = UiEvent::Move(Way::Right);

/// A window of 1280×720, where a virtual pixel is three pixels wide: the first button has the
/// focus and shows its tooltip.
#[test]
fn the_gallery_in_a_usual_window() {
    let Some(mut stage) = Stage::new((1280, 720), Gallery::new) else {
        return;
    };
    let image = stage.shown_after(&[]);
    testing::assert_golden("ui_gallery_3x", &image, Tolerance::default());
}

/// A smaller one, where it is two pixels: the focus is in the list, which has moved.
#[test]
fn the_gallery_in_a_small_window() {
    let Some(mut stage) = Stage::new((860, 500), Gallery::new) else {
        return;
    };
    let image = stage.shown_after(&[RIGHT, DOWN, DOWN, DOWN, DOWN]);
    testing::assert_golden("ui_gallery_2x", &image, Tolerance::default());
}

/// Without a keyboard, a text field opens a panel of letters.
#[test]
fn letters_to_pick_from() {
    let named = |icons| Gallery {
        name: "Ærø".to_owned(),
        ..Gallery::new(icons)
    };
    let Some(mut stage) = Stage::new((860, 500), named) else {
        return;
    };
    stage.ui.set_keyboard(false);
    // The field is the sixth widget on the left. Among the letters it goes from `1` to `w`.
    let mut events = vec![DOWN; 5];
    events.extend([UiEvent::Confirm, DOWN, RIGHT, UiEvent::Confirm]);
    let image = stage.shown_after(&events);
    assert!(stage.ui.text_area().is_some(), "the caret is in the field");
    testing::assert_golden("ui_letters", &image, Tolerance::default());
}

/// A screen that does not cover the one below, which can be seen but not used.
#[test]
fn a_question_over_the_gallery() {
    let Some(mut stage) = Stage::new((860, 500), Gallery::new) else {
        return;
    };
    let image = stage.shown_after(&[DOWN, UiEvent::Confirm]);
    assert_eq!(stage.stack.len(), 2);
    testing::assert_golden("ui_question", &image, Tolerance::default());
}

/// Each virtual pixel is a square of pixels of one colour, whatever the size of the window, so
/// nothing is blurred and no picture shows its neighbour in the texture.
#[test]
fn pixels_are_square_and_nothing_is_blurred() {
    for (size, scale) in [((427, 243), 1), ((863, 507), 2), ((1301, 797), 3)] {
        let Some(mut stage) = Stage::new(size, Gallery::new) else {
            return;
        };
        let image = stage.shown_after(&[]);
        assert_eq!(stage.ui.draw_list().scale(), scale);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let corner = image.pixel(x / scale * scale, y / scale * scale);
                assert_eq!(image.pixel(x, y), corner, "{x}, {y} at scale {scale}");
            }
        }
    }
}

/// An empty stack draws nothing at all.
#[test]
fn without_a_screen_there_is_nothing() {
    let Some(mut stage) = Stage::new((400, 240), Gallery::new) else {
        return;
    };
    let shown = stage.shown_after(&[]);
    let hidden = stage.shown_after(&[UiEvent::Cancel]);
    assert!(stage.stack.is_empty());
    assert!(testing::differing_pixels(&shown, &hidden, 8) > 0.5);
    let first = hidden.pixel(0, 0);
    assert!((0..240).all(|y| (0..400).all(|x| hidden.pixel(x, y) == first)));
}

/// More rectangles than there is room for at first: the last one still covers all others, and a
/// smaller list after it shows nothing of them.
#[test]
fn a_very_long_list_is_drawn_to_its_end() {
    struct Layers(usize);
    impl Screen for Layers {
        fn ui(&mut self, ui: &mut Ui, _: &mut ScreenCtx) -> ScreenAction {
            for _ in 1..self.0 {
                ui.backdrop([255, 0, 0, 255]);
            }
            ui.backdrop([0, 255, 0, 255]);
            if ui.cancelled() {
                self.0 = 1;
            }
            ScreenAction::Stay
        }
    }
    let Some(mut stage) = Stage::new((40, 24), |_| Layers(5000)) else {
        return;
    };
    let many = stage.shown_after(&[]);
    assert_eq!(stage.ui.draw_list().quads().len(), 5000);
    let few = stage.shown_after(&[UiEvent::Cancel]);
    assert_eq!(stage.ui.draw_list().quads().len(), 1);
    for image in [many, few] {
        for (x, y) in [(0, 0), (39, 23), (20, 12)] {
            assert_eq!(image.pixel(x, y)[..3], [0, 255, 0], "{x}, {y}");
        }
    }
}
