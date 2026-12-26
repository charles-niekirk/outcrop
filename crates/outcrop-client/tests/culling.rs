//! Cave culling must take nothing from the picture: real terrain with tunnels and rooms cut into
//! it, from 50 places, with culling on and off, to the pixel.
//!
//! `OUTCROP_CULLING_SHOTS=DIR` also writes a picture of each place to `DIR`, and `--nocapture`
//! shows what was drawn and what was left out.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{content, square, terrain};
use glam::DVec3;
use outcrop_client::ClientWorld;
use outcrop_jobs::JobPool;
use outcrop_render::{
    Camera, CullingView, FrameInput, Image, Offscreen, Renderer, Terrain, TerrainStats, testing,
};
use outcrop_types::{BlockPos, BlockState, ColumnPos};
use outcrop_world::Column;

const SIZE: (u32, u32) = (640, 360);
/// Columns each way from the middle.
const RADIUS: i32 = 5;

/// Air along a line, `radius` blocks round it. A point is a room.
struct Tunnel {
    from: [i32; 3],
    to: [i32; 3],
    radius: i32,
}

const fn tunnel(from: [i32; 3], to: [i32; 3], radius: i32) -> Tunnel {
    Tunnel { from, to, radius }
}

/// Seed 1 has a hill of about 94 around (40, 90) and lies at 66 to 75 at the origin.
const CAVES: [Tunnel; 12] = [
    // In at the west end, down to the main corridor.
    tunnel([-24, 74, 40], [0, 56, 40], 3),
    // East, then south under the hill, then straight up and out.
    tunnel([0, 56, 40], [80, 56, 40], 3),
    tunnel([80, 56, 40], [80, 56, 104], 3),
    tunnel([80, 56, 104], [80, 104, 104], 3),
    // A side branch that climbs to a room.
    tunnel([40, 56, 40], [40, 56, 80], 2),
    tunnel([40, 56, 80], [40, 68, 100], 2),
    tunnel([40, 68, 100], [40, 68, 100], 9),
    // A great hall at the corner.
    tunnel([80, 54, 40], [80, 54, 40], 14),
    // A second tunnel that meets none of the others, and caves that nothing leads to.
    tunnel([0, 40, 68], [104, 40, 68], 3),
    tunnel([20, 36, 100], [20, 36, 100], 10),
    tunnel([60, 20, 20], [110, 20, 20], 6),
    // A cut in the hill, open to the sky.
    tunnel([8, 78, 96], [40, 74, 112], 6),
];

fn is_carved(at: [i32; 3]) -> bool {
    let p = DVec3::from(at.map(f64::from));
    CAVES.iter().any(|t| {
        let from = DVec3::from(t.from.map(f64::from));
        let along = DVec3::from(t.to.map(f64::from)) - from;
        let length = along.length_squared();
        let share = if length > 0.0 {
            ((p - from).dot(along) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        p.distance_squared(from + along * share) <= f64::from(t.radius * t.radius)
    })
}

/// Cuts the caves out of a column.
fn carve(column: &Column) -> Column {
    let mut column = column.clone();
    let corner = column.pos.section(0).origin();
    for t in &CAVES {
        let low: [i32; 3] = std::array::from_fn(|i| t.from[i].min(t.to[i]) - t.radius);
        let high: [i32; 3] = std::array::from_fn(|i| t.from[i].max(t.to[i]) + t.radius);
        let across = |low: i32, high: i32, corner: i32| low.max(corner)..=high.min(corner + 31);
        for y in low[1]..=high[1] {
            for z in across(low[2], high[2], corner.z) {
                for x in across(low[0], high[0], corner.x) {
                    if is_carved([x, y, z]) {
                        column.set(BlockPos::new(x, y, z), BlockState::AIR);
                    }
                }
            }
        }
    }
    column
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Where {
    /// In a cave.
    Under,
    /// Outside, over the hill or high above it.
    Above,
    /// In rock, against it, or below the world: nothing is culled.
    Rock,
}

struct Place {
    at: Where,
    eye: [f64; 3],
    /// Degrees.
    yaw: f32,
    pitch: f32,
}

const fn place(at: Where, eye: [f64; 3], yaw: f32, pitch: f32) -> Place {
    Place {
        at,
        eye,
        yaw,
        pitch,
    }
}

/// The way through: yaw 0 looks north, 90 east, positive pitch looks up.
#[rustfmt::skip]
const PATH: [Place; 50] = {
    use Where::{Above, Rock, Under};
    [
        // Outside the west entrance, and in.
        place(Above, [-36.3, 84.2, 40.6], 92.0, -30.0),
        place(Above, [-26.5, 77.3, 40.4], 95.0, -35.0),
        place(Under, [-18.2, 70.4, 40.3], 93.0, -34.0),
        place(Under, [-10.4, 64.3, 40.7], 88.0, -30.0),
        place(Under, [-4.6, 59.7, 40.2], 100.0, -20.0),
        // Looking back up and out.
        place(Under, [-2.3, 58.4, 40.5], -87.0, 33.0),
        // East along the corridor.
        place(Under, [6.4, 56.6, 40.5], 90.0, 0.0),
        place(Under, [16.7, 56.3, 41.2], 82.0, 3.0),
        place(Under, [26.2, 57.1, 39.1], 101.0, -6.0),
        // Where the side branch leaves.
        place(Under, [35.8, 56.4, 40.4], 118.0, 1.0),
        place(Under, [40.3, 56.5, 40.6], 176.0, 2.0),
        place(Under, [40.4, 56.2, 52.3], 180.0, 0.0),
        place(Under, [39.6, 56.8, 66.7], 184.0, 4.0),
        place(Under, [40.2, 57.0, 80.4], 180.0, 28.0),
        place(Under, [40.4, 62.6, 91.2], 178.0, 24.0),
        // Round the room.
        place(Under, [40.5, 68.4, 100.6], 0.0, -10.0),
        place(Under, [40.5, 68.4, 100.6], 90.0, -35.0),
        place(Under, [40.5, 68.4, 100.6], 225.0, 40.0),
        place(Under, [42.7, 66.2, 103.3], 330.0, -75.0),
        // Back in the corridor, east into the hall.
        place(Under, [52.5, 56.6, 40.4], 90.0, 2.0),
        place(Under, [62.3, 56.2, 39.8], 93.0, 8.0),
        place(Under, [70.6, 55.4, 40.3], 75.0, -12.0),
        place(Under, [80.4, 54.3, 40.5], 0.0, 0.0),
        place(Under, [80.4, 54.3, 40.5], 135.0, 25.0),
        place(Under, [80.4, 62.2, 40.5], 270.0, -40.0),
        // South under the hill.
        place(Under, [80.3, 56.5, 58.2], 180.0, 0.0),
        place(Under, [80.8, 56.3, 78.6], 172.0, 0.0),
        place(Under, [79.6, 57.2, 92.4], 185.0, 5.0),
        // Up the shaft.
        place(Under, [80.5, 57.4, 104.4], 30.0, 87.0),
        place(Under, [80.4, 72.6, 104.5], 200.0, 80.0),
        place(Under, [80.2, 86.3, 104.2], 310.0, -82.0),
        place(Under, [80.6, 92.4, 104.6], 250.0, 20.0),
        // Out over the hill.
        place(Above, [80.5, 106.7, 104.4], 300.0, -28.0),
        place(Above, [66.2, 109.3, 96.4], 255.0, -22.0),
        place(Above, [38.4, 101.6, 90.2], 200.0, -38.0),
        place(Above, [4.3, 89.4, 90.8], 100.0, -18.0),
        place(Above, [20.6, 79.3, 102.5], 110.0, -8.0),
        place(Above, [-40.3, 96.2, 20.7], 58.0, -12.0),
        // High above the world.
        place(Above, [30.4, 240.2, 60.3], 20.0, -88.0),
        place(Above, [-60.7, 420.5, -30.2], 130.0, -55.0),
        place(Above, [60.2, 395.4, 70.6], 310.0, -89.0),
        // In solid rock, against a wall, and below the world.
        place(Rock, [30.5, 30.5, 40.5], 60.0, 10.0),
        place(Rock, [40.5, 50.5, 40.5], 90.0, 0.0),
        place(Rock, [70.3, 62.6, 70.4], 0.0, 0.0),
        place(Rock, [50.5, 56.5, 43.95], 180.0, 0.0),
        place(Rock, [50.5, 52.99, 40.5], 270.0, -50.0),
        place(Rock, [40.5, -150.3, 50.5], 30.0, 70.0),
        place(Rock, [-20.5, -128.02, -40.5], 135.0, 35.0),
        // And what the caves look like from inside one that nothing leads to.
        place(Under, [20.4, 36.5, 100.6], 45.0, 0.0),
        place(Under, [62.3, 20.6, 20.4], 90.0, 0.0),
    ]
};

fn camera(place: &Place) -> Camera {
    Camera {
        position: DVec3::from(place.eye),
        yaw: place.yaw.to_radians(),
        pitch: place.pitch.to_radians(),
        fov_y: 70_f32.to_radians(),
        aspect: SIZE.0 as f32 / SIZE.1 as f32,
    }
}

#[test]
fn nothing_that_can_be_seen_is_left_out() {
    let Some(gpu) = testing::gpu() else { return };
    let content = content();
    let jobs = Arc::new(JobPool::new(JobPool::default_threads()).unwrap());
    let mut world = ClientWorld::new(Arc::clone(&content), jobs);
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, SIZE);
    let added = Terrain::new(&renderer.setup(), &content, &[pack]).expect("textures load");
    renderer.add(added);

    let column = terrain(&content);
    for pos in square(RADIUS) {
        let pos = ColumnPos::new(pos.x + 1, pos.z + 1);
        world.load(Arc::new(carve(&column(pos))));
    }
    let start = camera(&PATH[0]);
    while !world.is_meshed() {
        world.start_meshes(&start);
        world.wait_for_meshes(renderer.pass_mut::<Terrain>().expect("added above"));
    }

    let shots = std::env::var_os("OUTCROP_CULLING_SHOTS").map(PathBuf::from);
    let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
    let draw = |renderer: &mut Renderer, camera: Camera, view: CullingView| {
        let terrain: &mut Terrain = renderer.pass_mut().expect("added above");
        terrain.set_culling_view(view);
        renderer.render(target.view(), &FrameInput::new(camera));
        let stats = renderer.pass_mut::<Terrain>().expect("added above").stats();
        (target.read(&gpu).expect("read back"), stats)
    };
    // Until all quads are on the GPU.
    while draw(&mut renderer, start, CullingView::Off).1.waiting > 0 {}

    let mut sums = [(Where::Under, Sum::default()); 3];
    sums[1].0 = Where::Above;
    sums[2].0 = Where::Rock;
    let mut wrong = vec![];
    let mut shown_differently = 0;
    for (i, place) in PATH.iter().enumerate() {
        let camera = camera(place);
        let in_rock = world.eye_in_rock(&camera);
        assert_eq!(in_rock, place.at == Where::Rock, "place {i}");
        let terrain: &mut Terrain = renderer.pass_mut().expect("added above");
        terrain.set_eye_in_rock(in_rock);
        let mut pair = || {
            let (culled, on) = draw(&mut renderer, camera, CullingView::On);
            let (all, off) = draw(&mut renderer, camera, CullingView::Off);
            (culled, on, all, off)
        };
        let (mut culled, on, mut all, off) = pair();
        assert_eq!(off.culled_sections, 0);
        assert_eq!(
            on.visible_sections + on.culled_sections,
            off.visible_sections
        );
        // Some GPUs round a pixel here and there differently from one frame to the next, with or
        // without culling. A hole in the picture is there every time.
        for _ in 0..2 {
            if culled == all {
                break;
            }
            (culled, _, all, _) = pair();
        }
        let differ = testing::differing_pixels(&culled, &all, 0);
        if differ > 0.0 {
            wrong.push((i, differ));
        }
        let (left_out, _) = draw(&mut renderer, camera, CullingView::ShowCulled);
        shown_differently += usize::from(left_out != all);
        if let Some(folder) = &shots {
            save(folder, i, "culled", &culled);
            save(folder, i, "all", &all);
            save(folder, i, "left-out", &left_out);
        }
        println!(
            "{i:2} {:5?} {:?}: draws {:4} -> {:4}, sections {:4} -> {:4}, quads {:6} -> {:6}",
            place.at,
            place.eye,
            off.draws,
            on.draws,
            off.visible_sections,
            on.visible_sections,
            off.drawn_quads,
            on.drawn_quads,
        );
        let sum = &mut sums.iter_mut().find(|(at, _)| *at == place.at).unwrap().1;
        sum.add(&off, &on);
    }
    for (at, sum) in sums {
        println!("{at:?}: {sum}");
    }
    assert!(wrong.is_empty(), "places that lost pixels: {wrong:?}");
    // Or the comparison would prove nothing.
    let [under, above, rock] = sums.map(|(_, sum)| sum);
    assert!(under.draws[1] * 3 < under.draws[0] * 2, "{under}");
    assert!(above.draws[1] < above.draws[0], "{above}");
    assert_eq!(rock.draws[1], rock.draws[0], "{rock}");
    assert!(shown_differently > 30, "{shown_differently}");
}

/// Draws, sections and quads, without and with culling.
#[derive(Clone, Copy, Default)]
struct Sum {
    places: usize,
    draws: [usize; 2],
    sections: [usize; 2],
    quads: [u64; 2],
}

impl Sum {
    fn add(&mut self, off: &TerrainStats, on: &TerrainStats) {
        self.places += 1;
        for (i, stats) in [off, on].into_iter().enumerate() {
            self.draws[i] += stats.draws;
            self.sections[i] += stats.visible_sections;
            self.quads[i] += stats.drawn_quads;
        }
    }
}

impl std::fmt::Display for Sum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mean = |total: usize| total / self.places.max(1);
        write!(
            f,
            "{} places, on average draws {} -> {}, sections {} -> {}, quads {} -> {}",
            self.places,
            mean(self.draws[0]),
            mean(self.draws[1]),
            mean(self.sections[0]),
            mean(self.sections[1]),
            mean(self.quads[0] as usize),
            mean(self.quads[1] as usize),
        )
    }
}

fn save(folder: &Path, place: usize, name: &str, image: &Image) {
    std::fs::create_dir_all(folder).expect("make the folder");
    let path = folder.join(format!("{place:02}-{name}.png"));
    image.save_png(path).expect("write the picture");
}
