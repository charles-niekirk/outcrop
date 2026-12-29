//! Pictures of all that is not a cube, and of what is blended.

mod common;

use common::{Voxel, base_content, camera, draw, mesh_of, renderer, state, terrain};
use glam::{DVec3, Vec3};
use outcrop_content::{BlockRegistry, Corner, DEFAULT_TINTS, Shape, Tint};
use outcrop_render::{
    FluidView, Fog, FrameInput, Gpu, Image, Renderer, Translucent,
    testing::{self, Tolerance},
};
use outcrop_types::{BlockPos, BlockState, SectionPos};
use outcrop_world::Light;

const SIZE: (u32, u32) = (480, 300);

/// The sections from `low` to `high`, both included.
fn scene(
    gpu: &Gpu,
    voxel: impl Fn(&BlockRegistry, BlockPos) -> Voxel,
    [low, high]: [[i32; 3]; 2],
) -> Renderer {
    let content = base_content();
    let mut renderer = renderer(gpu, &content, SIZE);
    fill(&mut renderer, voxel, [low, high]);
    renderer
}

fn fill(
    renderer: &mut Renderer,
    voxel: impl Fn(&BlockRegistry, BlockPos) -> Voxel,
    [low, high]: [[i32; 3]; 2],
) {
    let content = base_content();
    for x in low[0]..=high[0] {
        for y in low[1]..=high[1] {
            for z in low[2]..=high[2] {
                let pos = SectionPos::new(x, y, z);
                let mesh = mesh_of(&content.blocks, pos, |p| voxel(&content.blocks, p));
                terrain(renderer).upload(pos, &mesh);
            }
        }
    }
}

fn lit(state: BlockState) -> Voxel {
    (state, Light::FULL_SKY)
}

fn matches(golden: &str, gpu: &Gpu, renderer: &mut Renderer, frame: &FrameInput<'_>) {
    let image = draw(gpu, renderer, SIZE, frame);
    testing::assert_golden(golden, &image, Tolerance::default());
}

/// All states of the cobble and oak plank blocks with one of these shapes, in the order of the
/// registry. Two materials are enough to tell shapes apart.
fn states(blocks: &BlockRegistry, shapes: &[Shape]) -> Vec<BlockState> {
    // Without names: this runs for every voxel of a scene, and a name is a new string.
    let pictured = [
        "cobble_slab",
        "cobble_stairs",
        "planks_slab",
        "planks_stairs",
    ]
    .map(|name| blocks.block_of(blocks.state(name).unwrap()));
    let all = (0..blocks.len()).map(|i| BlockState(i as u16));
    all.filter(|&s| {
        shapes.contains(&blocks.props(s).shape) && pictured.contains(&blocks.block_of(s))
    })
    .collect()
}

/// Slabs, then stairs without corners, on open ground.
fn steps(gpu: &Gpu) -> Renderer {
    let voxel = |blocks: &BlockRegistry, BlockPos { x, y, z }| {
        let mut steps = states(blocks, &[Shape::Slab, Shape::Stairs]);
        steps.retain(|&state| blocks.props(state).corner == Corner::Straight);
        assert_eq!(steps.len(), 2 * 2 + 2 * 8);
        lit(match (x, y, z) {
            (_, ..=0, _) => state(blocks, "snow_block"),
            // Five in each row, every other place.
            (1..=9, 1, 1..=7) if x % 2 == 1 && z % 2 == 1 => steps[(z / 2 * 5 + x / 2) as usize],
            _ => BlockState::AIR,
        })
    };
    scene(gpu, voxel, [[0; 3], [0; 3]])
}

/// A row for each way that stairs rise, from the north to the east, with an outer corner to the left
/// and to the right and an inner one to either side. Two materials take turns. Those that are upside
/// down hang in the air, to be seen from below.
fn corners(gpu: &Gpu, upper: bool) -> Renderer {
    let voxel = |blocks: &BlockRegistry, BlockPos { x, y, z }| {
        let corners = states(blocks, &[Shape::Stairs])
            .into_iter()
            .filter(|&state| {
                let props = blocks.props(state);
                props.corner != Corner::Straight && props.upper == upper
            });
        let corners: Vec<_> = corners.collect();
        assert_eq!(corners.len(), 2 * 4 * 4);
        let height = if upper { 6 } else { 1 };
        lit(match (x, y, z) {
            (_, ..=0, _) => state(blocks, "snow_block"),
            (1..=7, _, 1..=7) if y == height && x % 2 == 1 && z % 2 == 1 => {
                let (column, row) = (x / 2, z / 2);
                let material = (column + row) % 2;
                corners[(16 * material + 4 * row + column) as usize]
            }
            _ => BlockState::AIR,
        })
    };
    scene(gpu, voxel, [[0; 3], [0; 3]])
}

#[test]
fn corners_of_stairs_match_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = corners(&gpu, false);
    let frame = FrameInput::new(camera(DVec3::new(5.2, 5.2, 9.6), -6.0, -46.0, SIZE));
    matches("shapes_corners", &gpu, &mut renderer, &frame);
}

#[test]
fn corners_of_stairs_upside_down_match_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = corners(&gpu, true);
    let frame = FrameInput::new(camera(DVec3::new(5.2, 1.9, 9.6), -6.0, 46.0, SIZE));
    matches("shapes_corners_upside_down", &gpu, &mut renderer, &frame);
}

/// A roof of three steps and one under it that hangs upside down, as they join by themselves.
#[test]
fn a_roof_of_stairs_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = scene(&gpu, roof, [[0; 3], [0; 3]]);
    let frame = FrameInput::new(camera(DVec3::new(11.8, 6.6, 12.6), -38.0, -27.0, SIZE));
    matches("shapes_roof", &gpu, &mut renderer, &frame);
}

/// Rings of stairs around the block at 5, 5. The lowest one is upside down.
fn roof(blocks: &BlockRegistry, pos: BlockPos) -> Voxel {
    let ring = |BlockPos { x, y, z }: BlockPos| {
        let (dx, dz) = (x - 5, z - 5);
        // Out to four blocks, then one less with each step up.
        let (size, half) = match y {
            2 => (4, "top"),
            3..=5 => (6 - y + 1, "bottom"),
            _ => return None,
        };
        let away = dx.abs().max(dz.abs());
        if away != size {
            return (away < size).then(|| state(blocks, "bricks"));
        }
        // Corners belong to the north or the south.
        let facing = match (dx, dz) {
            (_, dz) if dz == -size => "south",
            (_, dz) if dz == size => "north",
            (dx, _) if dx < 0 => "east",
            _ => "west",
        };
        let name = format!("cobble_stairs[facing={facing},half={half}]");
        Some(state(blocks, &name))
    };
    let there = |pos: BlockPos| {
        let ground = (pos.y <= 0).then(|| state(blocks, "snow_block"));
        let post = (pos.y == 1 && (3..=7).contains(&pos.x) && (3..=7).contains(&pos.z))
            .then(|| state(blocks, "planks"));
        ground.or(post).or(ring(pos)).unwrap_or(BlockState::AIR)
    };
    let joined = blocks.joined(there(pos), pos, |pos| Some(there(pos)));
    lit(joined.unwrap())
}

#[test]
fn slabs_and_stairs_in_every_state_match_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = steps(&gpu);
    let frame = FrameInput::new(camera(DVec3::new(6.1, 5.0, 10.4), -4.0, -43.0, SIZE));
    matches("shapes_steps", &gpu, &mut renderer, &frame);
}

/// Their backs, from close to the floor.
#[test]
fn slabs_and_stairs_match_golden_from_behind() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = steps(&gpu);
    let frame = FrameInput::new(camera(DVec3::new(10.9, 1.3, -0.3), 232.0, -2.0, SIZE));
    matches("shapes_steps_low", &gpu, &mut renderer, &frame);
}

/// Torches on the floor and on each side of a post, and the plants.
fn torches_and_plants(gpu: &Gpu) -> Renderer {
    let voxel = |blocks: &BlockRegistry, BlockPos { x, y, z }| {
        let state = |name| state(blocks, name);
        let block = match (x, y, z) {
            (_, 0, _) => state("grass_block"),
            (_, ..0, _) => state("dirt"),
            (4, 1..=2, 4) => state("stone"),
            (3, 2, 4) => state("torch[mount=east]"),
            (5, 2, 4) => state("torch[mount=west]"),
            (4, 2, 3) => state("torch[mount=south]"),
            (4, 2, 5) => state("torch[mount=north]"),
            (6, 1, 6) => state("torch"),
            (2, 1, 5) | (7, 1, 3) | (1, 1, 3) => state("grass_tuft"),
            (2, 1, 6) | (6, 1, 3) => state("emberbell"),
            _ => BlockState::AIR,
        };
        let glow = 13 - (x - 4).abs() - (y - 2).abs() - (z - 4).abs();
        (block, Light::new(6, glow.clamp(0, 15) as u8))
    };
    scene(gpu, voxel, [[0; 3], [0; 3]])
}

#[test]
fn torches_and_plants_in_every_state_match_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = torches_and_plants(&gpu);
    let frame = FrameInput::new(camera(DVec3::new(6.4, 3.7, 8.3), -25.0, -26.0, SIZE));
    matches("shapes_torches_plants", &gpu, &mut renderer, &frame);
}

#[test]
fn torches_and_plants_match_golden_from_behind() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = torches_and_plants(&gpu);
    let frame = FrameInput::new(camera(DVec3::new(1.6, 2.9, 0.9), 142.0, -14.0, SIZE));
    matches("shapes_torches_plants_back", &gpu, &mut renderer, &frame);
}

/// A stream that comes over an edge and thins out, past a slab and round a post.
#[test]
fn water_of_every_level_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let voxel = |blocks: &BlockRegistry, BlockPos { x, y, z }| {
        let state = |name: &str| state(blocks, name);
        let level = |level: i32| state(&format!("water[level={level}]"));
        lit(match (x, y, z) {
            (_, ..=0, _) => state("sand"),
            (0..=2, 1..=2, _) => state("cobble"),
            (1, 3, 3..=5) => level(0),
            (0..=2, 3, 2 | 6) | (0, 3, _) => state("cobble"),
            (2, 3, 3..=5) => level(1),
            (3, 1..=3, 3..=5) => level(1),
            (7, 1, 4) => state("bricks"),
            (6, 1, 6) => state("planks_slab"),
            (4..=10, 1, _) if (x - 3) + (z - 4).abs() <= 7 => level((x - 3) + (z - 4).abs()),
            _ => BlockState::AIR,
        })
    };
    let mut renderer = scene(&gpu, voxel, [[0; 3], [0; 3]]);
    let frame = FrameInput::new(camera(DVec3::new(11.3, 5.4, 9.8), -50.0, -30.0, SIZE));
    matches("water_levels", &gpu, &mut renderer, &frame);
}

/// The height of the lake's surface.
const SURFACE: f64 = -2.0 / 16.0;

/// A lake with a beach on one side, whose floor falls to 14 blocks below, a post in it that
/// reaches out of the water, and a sheet of glass on the shore.
fn lake(blocks: &BlockRegistry, BlockPos { x, y, z }: BlockPos) -> Voxel {
    let state = |name| state(blocks, name);
    // In steps, as terrain has them.
    let floor = -((x + 6).clamp(0, 28) / 2) + i32::from(z.rem_euclid(9) < 3 && x > 0);
    let depth = -1 - y;
    let block = match (x, y, z) {
        (12, ..=3, -8) => state("log"),
        (-9..=-5, 0..=3, -4) => state("glass"),
        _ if y < floor => state("sand"),
        (_, ..0, _) => state("water"),
        _ => BlockState::AIR,
    };
    let sky = if y < 0 { 15 - (depth + 1).min(15) } else { 15 };
    (block, Light::new(sky as u8, 0))
}

const LAKE: [[i32; 3]; 2] = [[-2, -1, -2], [1, 0, 1]];

/// sRGB of water where no biome is known.
fn water() -> Vec3 {
    let colour = DEFAULT_TINTS[Tint::Water as usize];
    Vec3::from(colour.map(|c| f32::from(c) / 255.0))
}

fn lake_frame(position: DVec3, yaw: f32, pitch: f32) -> FrameInput<'static> {
    let depth = (SURFACE - position.y).max(0.0) as f32;
    FrameInput {
        fog: Fog {
            start: 40.0,
            end: 64.0,
            ..Fog::default()
        },
        fluid: (position.y < SURFACE + 0.15).then_some(FluidView {
            surface: SURFACE,
            tint: water(),
            sky: (1.0 - depth / 15.0).max(0.0),
            block: 0.0,
        }),
        ..FrameInput::new(camera(position, yaw, pitch, SIZE))
    }
}

#[test]
fn water_over_sand_matches_golden_from_above() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = scene(&gpu, lake, LAKE);
    let frame = lake_frame(DVec3::new(-9.0, 7.5, 9.3), 58.0, -30.0);
    matches("water_from_above", &gpu, &mut renderer, &frame);
}

#[test]
fn water_over_sand_matches_golden_from_below() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = scene(&gpu, lake, LAKE);
    let frame = lake_frame(DVec3::new(9.3, -4.4, -1.2), -21.0, 34.0);
    matches("water_from_below", &gpu, &mut renderer, &frame);
}

/// Along the floor towards the shore.
#[test]
fn the_floor_of_a_lake_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = scene(&gpu, lake, LAKE);
    let frame = lake_frame(DVec3::new(9.3, -3.2, 3.2), -72.0, -9.0);
    matches("water_floor", &gpu, &mut renderer, &frame);
}

/// The surface runs through the picture.
#[test]
fn the_eye_at_the_surface_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = scene(&gpu, lake, LAKE);
    let frame = lake_frame(DVec3::new(6.3, SURFACE + 0.008, 0.4), -38.0, 3.0);
    matches("water_crossing", &gpu, &mut renderer, &frame);
}

#[test]
fn glass_in_front_of_water_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = scene(&gpu, lake, LAKE);
    let frame = lake_frame(DVec3::new(-8.4, 2.4, 0.3), 32.0, -14.0);
    matches("water_behind_glass", &gpu, &mut renderer, &frame);
}

/// From under water, with its surface in front of the glass.
#[test]
fn water_in_front_of_glass_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = scene(&gpu, lake, LAKE);
    let frame = lake_frame(DVec3::new(-2.5, -0.8, -2.2), -65.0, 45.0);
    matches("water_before_glass", &gpu, &mut renderer, &frame);
}

/// Shallow water over an uneven floor, whose colour takes a face for almost every block, and a
/// wall of glass on a bank in it: the water in front of the wall and that behind it each have to
/// be drawn in their turn.
#[test]
fn glass_on_a_coast_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let voxel = |blocks: &BlockRegistry, BlockPos { x, y, z }| {
        let hash = (x.wrapping_mul(0x1F1F_1F1F) ^ z.wrapping_mul(0x3D4D_51CB)).wrapping_mul(0x9E37);
        let floor = ((z - 32) / 4 + (hash >> 9 & 1)).min(0);
        let bank = z == 20 && (2..30).contains(&x);
        lit(match y {
            1..=4 if bank => state(blocks, "glass"),
            _ if y < floor || bank && y <= 0 => state(blocks, "sand"),
            ..=0 => state(blocks, "water"),
            _ => BlockState::AIR,
        })
    };
    let pos = SectionPos::new(0, 0, 0);
    let content = base_content();
    let faces = mesh_of(&content.blocks, pos, |p| voxel(&content.blocks, p))
        .blended
        .len();
    assert!(faces > 256, "{faces}");
    let mut renderer = scene(&gpu, voxel, [[0, -1, 0], [0; 3]]);
    let frame = FrameInput::new(camera(DVec3::new(4.0, 3.2, 24.0), 25.0, -12.0, SIZE));
    matches("water_coast", &gpu, &mut renderer, &frame);
}

/// The sides of a slab in water lie in the same planes as the water around it. Below the surface
/// they have to look like those of a whole block, which has no water at its sides.
#[test]
fn water_does_not_cover_the_sides_of_a_slab_in_it() {
    let Some(gpu) = testing::gpu() else { return };
    let look = |name: &str| {
        let voxel = |blocks: &BlockRegistry, pos: BlockPos| {
            lit(match (pos.x, pos.y, pos.z) {
                (_, ..=0, _) => state(blocks, "sand"),
                (6, 1, 6) => state(blocks, name),
                (_, 1, _) => state(blocks, "water[level=4]"),
                _ => BlockState::AIR,
            })
        };
        let mut renderer = scene(&gpu, voxel, [[0; 3], [0; 3]]);
        [0.0, 0.7, 2.0].map(|away| {
            let camera = camera(
                DVec3::new(8.3 + away, 3.4 + away, 8.6 + away),
                -44.0,
                -35.0,
                SIZE,
            );
            let image = draw(&gpu, &mut renderer, SIZE, &FrameInput::new(camera));
            (camera, image)
        })
    };
    let (slab, block) = (look("planks_slab"), look("planks"));
    for ((camera, slab), (_, block)) in slab.iter().zip(&block) {
        // Points on the two sides that are seen, up to just below the surface at 7 sixteenths.
        for (along, up) in (2..19).flat_map(|a| (2..8).map(move |u| (a, u))) {
            let (along, up) = (f64::from(along) / 20.0, f64::from(up) / 20.0);
            for point in [
                DVec3::new(7.0, 1.0 + up, 6.0 + along),
                DVec3::new(6.0 + along, 1.0 + up, 7.0),
            ] {
                let clip = camera.view_projection() * camera.relative(point).extend(1.0);
                let x = (clip.x / clip.w * 0.5 + 0.5) * SIZE.0 as f32;
                let y = (0.5 - clip.y / clip.w * 0.5) * SIZE.1 as f32;
                let [a, b] = [slab, block].map(|image| image.pixel(x as u32, y as u32));
                let differs = a.iter().zip(&b).any(|(a, b)| a.abs_diff(*b) > 6);
                assert!(
                    !differs,
                    "{point} at {x} {y}: {a:?} on the slab, {b:?} on the block"
                );
            }
        }
    }
}

/// As the eye goes under, the line between air and water moves over the picture, and nothing of
/// what is behind either shows along it.
#[test]
fn there_is_no_gap_and_no_flicker_where_the_eye_goes_under() {
    let Some(gpu) = testing::gpu() else { return };
    // Water without end: nothing but the background, in a colour that nothing else has.
    let voxel = |blocks: &BlockRegistry, BlockPos { y, .. }| {
        lit(if y < 0 {
            state(blocks, "water")
        } else {
            BlockState::AIR
        })
    };
    let mut renderer = scene(&gpu, voxel, [[-2, -1, -2], [1, 0, 1]]);
    let is_air = |[r, g, b, _]: [u8; 4]| r > 230 && g < 60 && b > 230;
    let mut before = SIZE.1;
    for step in 0..=60 {
        // From 9 cm above the surface to as much below, 3 mm at a time.
        let eye = SURFACE + 0.09 - 0.003 * f64::from(step);
        let mut frame = lake_frame(DVec3::new(0.4, eye, 0.3), 25.0, 0.0);
        frame.fog = Fog {
            colour: Vec3::new(1.0, 0.0, 1.0),
            start: 1.0e6,
            end: 2.0e6,
        };
        let image = draw(&gpu, &mut renderer, SIZE, &frame);
        let mut lines = vec![];
        for x in 0..SIZE.0 {
            let air = |y: &u32| is_air(image.pixel(x, *y));
            let line = (0..SIZE.1).take_while(air).count() as u32;
            // Below the line, only water.
            let stray = (line..SIZE.1).filter(air).count();
            assert_eq!(stray, 0, "step {step}, column {x}, from {line}");
            lines.push(line);
        }
        let (low, high) = (lines.iter().min().unwrap(), lines.iter().max().unwrap());
        assert!(high - low <= 2, "step {step}: {low} to {high}");
        // It only ever rises, from the horizon or below to the top of the picture.
        assert!(*high <= before, "step {step}: {before}, then {high}");
        before = *low + 1;
    }
    assert!(before <= 1);
}

/// Faces of water differ in size where its depth does, and the corners of some lie in the middle
/// of the edges of others.
#[test]
fn no_background_shines_through_where_faces_of_water_meet() {
    let Some(gpu) = testing::gpu() else { return };
    let voxel = |blocks: &BlockRegistry, BlockPos { x, y, z }| {
        let hash = (x.wrapping_mul(0x1F1F_1F1F) ^ z.wrapping_mul(0x3D4D_51CB)).wrapping_mul(0x9E37);
        lit(match y {
            -9 if (hash >> 9) % 5 == 0 => state(blocks, "sand"),
            ..0 => state(blocks, "water"),
            _ => BlockState::AIR,
        })
    };
    // Few pixels lie just so that they fall between two faces, so this takes many.
    let size = (2560, 1440);
    let mut renderer = renderer(&gpu, &base_content(), size);
    fill(&mut renderer, voxel, [[-2, -1, -3], [1, -1, 0]]);
    let mut gaps = 0;
    for step in 0..4 {
        let along = f64::from(step) * 0.37;
        let position = DVec3::new(along, 3.0 + along, 20.0);
        let mut frame = FrameInput::new(camera(position, 7.0, -30.0, size));
        frame.fog = Fog {
            colour: Vec3::new(1.0, 0.0, 1.0),
            start: 1.0e6,
            end: 2.0e6,
        };
        let image = draw(&gpu, &mut renderer, size, &frame);
        // All of these rows are water, far away, where it hides all that is under it.
        let rows = (size.0 * 200) as usize..(size.0 * 600) as usize;
        let pixels = image.rgba.as_chunks::<4>().0[rows].iter();
        gaps += pixels.filter(|[r, ..]| *r > 130).count();
    }
    assert_eq!(gaps, 0);
}

/// Water behind glass, glass behind water, in any order of sections, buffers and faces: each pixel
/// is blended in the order in which its faces lie.
#[test]
fn everything_behind_a_blended_face_is_drawn_before_it() {
    let Some(gpu) = testing::gpu() else { return };
    let row = |blocks: &BlockRegistry, BlockPos { x, y, z }| {
        // Panes of ice and glass one after the other, across four sections.
        let inside = (-3..3).contains(&x) && (-3..3).contains(&y);
        lit(match z.rem_euclid(6) {
            0 if inside => state(blocks, "ice"),
            3 if inside => state(blocks, "glass"),
            _ => BlockState::AIR,
        })
    };
    let mut renderer = scene(&gpu, row, [[-1, -1, -2], [0, 0, 1]]);
    let look = |renderer: &mut Renderer, back: bool| {
        let position = DVec3::new(0.3, 0.2, if back { -70.0 } else { 70.0 });
        let yaw = if back { 180.0 } else { 0.0 };
        let mut frame = FrameInput::new(camera(position, yaw, 0.0, SIZE));
        frame.camera.fov_y = 0.05;
        draw(&gpu, renderer, SIZE, &frame)
    };
    // The same scene is seen from the front, from behind, and from the front again, which must
    // not depend on what was seen before.
    let front = look(&mut renderer, false);
    let back = look(&mut renderer, true);
    assert!(testing::differing_pixels(&front, &back, 2) > 0.0);
    let again = look(&mut renderer, false);
    assert_eq!(testing::differing_pixels(&front, &again, 0), 0.0);
    // One call or many.
    terrain(&mut renderer).set_multi_draw(false);
    let single = look(&mut renderer, false);
    assert_eq!(testing::differing_pixels(&front, &single, 0), 0.0);
}

/// Sections sort again only when the eye crosses a face, and lakes never do.
#[test]
fn a_lake_costs_no_sorting() {
    let Some(gpu) = testing::gpu() else { return };
    let voxel = |blocks: &BlockRegistry, BlockPos { x, y, z }| {
        lit(match (x, y, z) {
            (_, ..=-6, _) => state(blocks, "sand"),
            (_, ..0, _) => state(blocks, "water"),
            (3, 0..=2, -9..=-4) => state(blocks, "glass"),
            _ => BlockState::AIR,
        })
    };
    let mut renderer = scene(&gpu, voxel, [[-2, -1, -2], [1, 0, 1]]);
    let mut look = |x: f64| {
        let frame = FrameInput::new(camera(DVec3::new(x, 4.0, 12.0), 0.0, -20.0, SIZE));
        let _: Image = draw(&gpu, &mut renderer, SIZE, &frame);
        let translucent: &mut Translucent = renderer.pass_mut().unwrap();
        translucent.stats()
    };
    // The glass is in one section, and all the others are flat.
    let first = look(1.2);
    assert!(first.sections >= 6, "{first:?}");
    assert_eq!((first.sorted, first.waiting), (1, 0));
    assert_eq!(look(1.7).sorted, 0);
    assert_eq!(look(3.5).sorted, 1);
    assert_eq!(look(3.9).sorted, 0);
    assert_eq!(look(1.2).sorted, 1);
}
