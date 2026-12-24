use std::{
    f32::consts::PI,
    sync::{Arc, Mutex},
};

use glam::{DVec3, Vec3};
use outcrop_render::{
    Camera, DebugBox, DebugBoxes, Fog, FrameInput, Gpu, Image, Offscreen, Pass, Prepare, Renderer,
    Stage,
    testing::{self, Tolerance},
    wgpu,
};
use outcrop_types::BlockPos;

const SIZE: (u32, u32) = (256, 160);
const FAR_OUT: BlockPos = BlockPos::new(12_345_678, 0, -23_456_789);

/// Boxes that overlap on screen and in space, listed so that only a depth test sorts them:
/// a floor, two columns that pass through each other, and one far away in the fog.
fn boxes(origin: BlockPos) -> Vec<DebugBox> {
    let at = |(x, y, z): (i32, i32, i32), size, colour| DebugBox {
        min: BlockPos::new(origin.x + x, origin.y + y, origin.z + z),
        size,
        colour,
    };
    vec![
        at(
            (-1, 0, -6),
            Vec3::new(1.5, 2.5, 1.5),
            Vec3::new(0.7, 0.1, 0.1),
        ),
        at(
            (0, 0, -8),
            Vec3::new(1.0, 1.5, 4.0),
            Vec3::new(0.1, 0.5, 0.1),
        ),
        at(
            (-8, -1, -20),
            Vec3::new(16.0, 1.0, 18.0),
            Vec3::new(0.3, 0.2, 0.1),
        ),
        at(
            (-6, 0, -20),
            Vec3::new(4.0, 6.0, 4.0),
            Vec3::new(0.1, 0.1, 0.7),
        ),
    ]
}

fn frame(origin: BlockPos) -> FrameInput<'static> {
    FrameInput {
        fog: Fog {
            start: 8.0,
            end: 32.0,
            ..Fog::default()
        },
        ..FrameInput::new(Camera {
            position: origin.min_corner() + DVec3::new(1.75, 3.25, 0.5),
            yaw: -0.25,
            pitch: -0.35,
            fov_y: 1.1,
            aspect: SIZE.0 as f32 / SIZE.1 as f32,
        })
    }
}

fn renderer(gpu: &Gpu, origin: BlockPos) -> Renderer {
    let mut renderer = Renderer::new(gpu, Offscreen::FORMAT, SIZE);
    let pass = DebugBoxes::new(&renderer.setup(), &boxes(origin));
    renderer.add(pass);
    renderer
}

fn draw(gpu: &Gpu, renderer: &mut Renderer, frame: &FrameInput<'_>) -> Image {
    let target = Offscreen::new(gpu, SIZE.0, SIZE.1);
    renderer.render(target.view(), frame);
    target.read(gpu).unwrap()
}

#[test]
fn boxes_match_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let image = draw(
        &gpu,
        &mut renderer(&gpu, BlockPos::default()),
        &frame(BlockPos::default()),
    );
    testing::assert_golden("boxes", &image, Tolerance::default());
}

#[test]
fn the_picture_is_the_same_millions_of_blocks_out() {
    let Some(gpu) = testing::gpu() else { return };
    let [near, far] = [BlockPos::default(), FAR_OUT]
        .map(|origin| draw(&gpu, &mut renderer(&gpu, origin), &frame(origin)));
    assert_eq!(testing::differing_pixels(&near, &far, 0), 0.0);
}

#[test]
fn nearer_boxes_win_whatever_the_order() {
    let Some(gpu) = testing::gpu() else { return };
    let red = DebugBox {
        min: BlockPos::new(-1, -1, -5),
        size: Vec3::splat(2.0),
        colour: Vec3::X,
    };
    let blue = DebugBox {
        min: BlockPos::new(-4, -4, -12),
        size: Vec3::splat(8.0),
        colour: Vec3::Z,
    };
    let mut looking_north = frame(BlockPos::default());
    looking_north.camera = Camera {
        position: DVec3::ZERO,
        yaw: 0.0,
        pitch: 0.0,
        ..looking_north.camera
    };
    for order in [[red, blue], [blue, red]] {
        let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, SIZE);
        let pass = DebugBoxes::new(&renderer.setup(), &order);
        renderer.add(pass);
        let image = draw(&gpu, &mut renderer, &looking_north);
        let [r, _, b, _] = image.pixel(SIZE.0 / 2, SIZE.1 / 2);
        assert!(r > 150 && b < 50, "red is in front");
        let [r, _, b, _] = image.pixel(SIZE.0 / 2, SIZE.1 / 2 - 50);
        assert!(b > 150 && r < 50, "blue shows above it");

        // Turned around, there is only background.
        let mut south = looking_north;
        south.camera.yaw = PI;
        let image = draw(&gpu, &mut renderer, &south);
        let background = image.pixel(0, 0);
        assert!(
            image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == background)
        );
    }
}

#[test]
fn timing_changes_the_stats_but_not_the_picture() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = renderer(&gpu, BlockPos::default());
    let frame = frame(BlockPos::default());
    let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);

    renderer.set_gpu_timing(true);
    let first = renderer.render(target.view(), &frame);
    assert!(first.interval.is_none() && first.gpu.is_none());
    let timed = target.read(&gpu).unwrap();

    // The second frame fetches the first one's times and the third has them, because reading
    // the image waits for the GPU each time.
    renderer.render(target.view(), &frame);
    target.read(&gpu).unwrap();
    let third = renderer.render(target.view(), &frame);
    assert!(third.interval.is_some());
    assert_eq!(third.passes.len(), 1);
    assert_eq!(third.passes[0].name, "boxes");
    let available = gpu
        .device
        .features()
        .contains(wgpu::Features::TIMESTAMP_QUERY);
    eprintln!("{}: {third:?}", gpu.describe());
    assert_eq!(third.gpu.is_some(), available);
    assert_eq!(third.passes[0].gpu.is_some(), available);

    renderer.set_gpu_timing(false);
    let fourth = renderer.render(target.view(), &frame);
    assert!(fourth.gpu.is_none() && fourth.passes[0].gpu.is_none());
    let untimed = target.read(&gpu).unwrap();
    assert_eq!(testing::differing_pixels(&timed, &untimed, 0), 0.0);
}

/// With timing on, every pass gets a render pass of its own, and depth has to survive from one
/// to the next: the far box is drawn last.
#[test]
fn depth_carries_over_between_passes_with_and_without_timing() {
    let Some(gpu) = testing::gpu() else { return };
    let boxes = [
        DebugBox {
            min: BlockPos::new(-1, -1, -5),
            size: Vec3::splat(2.0),
            colour: Vec3::X,
        },
        DebugBox {
            min: BlockPos::new(-4, -4, -12),
            size: Vec3::splat(8.0),
            colour: Vec3::Z,
        },
    ];
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, SIZE);
    for shape in boxes {
        let pass = DebugBoxes::new(&renderer.setup(), &[shape]);
        renderer.add(pass);
    }
    let mut frame = frame(BlockPos::default());
    frame.camera = Camera {
        position: DVec3::ZERO,
        yaw: 0.0,
        pitch: 0.0,
        ..frame.camera
    };
    let [timed, merged] = [true, false].map(|timing| {
        renderer.set_gpu_timing(timing);
        let image = draw(&gpu, &mut renderer, &frame);
        let [r, _, b, _] = image.pixel(SIZE.0 / 2, SIZE.1 / 2);
        assert!(r > 150 && b < 50, "red is in front, timing {timing}");
        let [r, _, b, _] = image.pixel(SIZE.0 / 2, SIZE.1 / 2 - 50);
        assert!(b > 150 && r < 50, "blue shows above it, timing {timing}");
        image
    });
    assert_eq!(testing::differing_pixels(&timed, &merged, 0), 0.0);
}

#[test]
fn many_frames_without_reading_back() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = renderer(&gpu, BlockPos::default());
    renderer.set_gpu_timing(true);
    let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
    for _ in 0..50 {
        renderer.render(target.view(), &frame(BlockPos::default()));
    }
    target.read(&gpu).unwrap();
}

#[test]
fn resizing_follows_the_target() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = renderer(&gpu, BlockPos::default());
    let mut frame = frame(BlockPos::default());
    for (width, height) in [SIZE, (64, 300), (1, 1), (500, 20), SIZE] {
        renderer.resize((width, height));
        frame.camera.aspect = renderer.aspect();
        let target = Offscreen::new(&gpu, width, height);
        renderer.render(target.view(), &frame);
        let image = target.read(&gpu).unwrap();
        if (width, height) == SIZE {
            testing::assert_golden("boxes", &image, Tolerance::default());
        }
    }
    renderer.resize((0, 0));
    assert_eq!(renderer.aspect(), 1.0);
}

/// Notes when it is called.
struct Probe<const N: usize> {
    name: &'static str,
    stage: Stage,
    visible: bool,
    log: Arc<Mutex<Vec<String>>>,
}

impl<const N: usize> Pass for Probe<N> {
    fn name(&self) -> &'static str {
        self.name
    }

    fn stage(&self) -> Stage {
        self.stage
    }

    fn prepare(&mut self, _: &mut Prepare<'_>) {
        self.log
            .lock()
            .unwrap()
            .push(format!("prepare {}", self.name));
    }

    fn visible(&self) -> bool {
        self.visible
    }

    fn draw(&self, _: &mut wgpu::RenderPass<'static>) {
        self.log.lock().unwrap().push(format!("draw {}", self.name));
    }
}

#[test]
fn passes_run_in_stage_order_and_can_be_reached() {
    let Some(gpu) = testing::gpu() else { return };
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, SIZE);
    macro_rules! add {
        ($n:literal, $name:literal, $stage:ident) => {
            renderer.add(Probe::<$n> {
                name: $name,
                stage: Stage::$stage,
                visible: true,
                log: Arc::clone(&log),
            })
        };
    }
    add!(0, "ui", Overlay);
    add!(1, "water", Translucent);
    add!(2, "terrain", Opaque);
    add!(3, "sky", Sky);
    add!(4, "mobs", Opaque);

    let prepared = ["terrain", "mobs", "sky", "water", "ui"].map(|n| format!("prepare {n}"));
    for timing in [true, false] {
        renderer.set_gpu_timing(timing);
        draw(&gpu, &mut renderer, &frame(BlockPos::default()));
        let log = std::mem::take(&mut *log.lock().unwrap());
        assert_eq!(log[..5], prepared);
        assert_eq!(
            log[5..],
            ["terrain", "mobs", "sky", "water", "ui"].map(|n| format!("draw {n}"))
        );
    }

    // Hidden passes are prepared, so that they can change their mind, but not drawn.
    renderer.pass_mut::<Probe<3>>().unwrap().visible = false;
    renderer.pass_mut::<Probe<1>>().unwrap().visible = false;
    draw(&gpu, &mut renderer, &frame(BlockPos::default()));
    let log = std::mem::take(&mut *log.lock().unwrap());
    assert_eq!(log[..5], prepared);
    assert_eq!(log[5..], ["draw terrain", "draw mobs", "draw ui"]);
    assert!(renderer.pass_mut::<Probe<9>>().is_none());
}

#[cfg(feature = "debug-ui")]
#[test]
fn overlay_covers_only_its_corner() {
    use outcrop_render::OverlayInput;

    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, (900, 700));
    let mut frame = frame(BlockPos::default());
    let target = Offscreen::new(&gpu, 900, 700);
    let available = gpu
        .device
        .features()
        .contains(wgpu::Features::TIMESTAMP_QUERY);
    for _ in 0..3 {
        let stats = renderer.render(target.view(), &frame);
        assert!(stats.gpu.is_none(), "nobody asked for GPU times");
        target.read(&gpu).unwrap();
    }
    let without = target.read(&gpu).unwrap();
    let mut gpu_time = None;
    for scale in [1.0, 1.5, 1.0] {
        frame.overlay = Some(OverlayInput {
            scale,
            text: "position 1 2 3",
        });
        let stats = renderer.render(target.view(), &frame);
        assert_eq!(stats.passes.last().unwrap().name, "overlay");
        gpu_time = stats.gpu;
        let with = target.read(&gpu).unwrap();
        let brightest = |x: std::ops::Range<u32>, y: std::ops::Range<u32>| {
            x.flat_map(|x| y.clone().map(move |y| (x, y)))
                .map(|(x, y)| with.pixel(x, y)[0])
                .max()
        };
        assert_ne!(with.pixel(20, 20), without.pixel(20, 20));
        assert_eq!(brightest(16..200, 90..300), Some(255), "white text");
        assert_eq!(with.pixel(899, 699), without.pixel(899, 699));
        with.save_png(std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("overlay.png"))
            .unwrap();
    }
    assert_eq!(gpu_time.is_some(), available, "the overlay turns timing on");

    // Passes added later are drawn below it.
    renderer.add(Probe::<0> {
        name: "ui",
        stage: Stage::Overlay,
        visible: true,
        log: Default::default(),
    });
    for timing in [true, false] {
        renderer.set_gpu_timing(timing);
        let stats = renderer.render(target.view(), &frame);
        let names: Vec<_> = stats.passes.iter().map(|p| p.name).collect();
        assert_eq!(names, ["ui", "overlay"]);
    }

    frame.overlay = None;
    let stats = renderer.render(target.view(), &frame);
    assert!(stats.gpu.is_none());
    assert_eq!(target.read(&gpu).unwrap(), without);
}
