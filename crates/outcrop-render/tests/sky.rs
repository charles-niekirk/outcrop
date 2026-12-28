//! The sky, and the light and fog that go by it.

mod common;

use std::f32::consts::TAU;

use common::{base_content, draw, lit_meshes, mesh_of, renderer, state, terrain};
use glam::{DVec3, Vec3};
use outcrop_content::{BlockRegistry, Content, DEFAULT_TINTS, Tint};
use outcrop_mesh::SectionMesh;
use outcrop_render::{
    Camera, FluidView, Fog, FrameInput, Gpu, Image, Offscreen, Renderer, Sky, SkyInput,
    testing::{self, Tolerance},
};
use outcrop_types::{BlockPos, BlockState, SectionPos};
use outcrop_world::Light;

const SIZE: (u32, u32) = (480, 300);

const SUNRISE: f32 = 0.0;
const NOON: f32 = 0.25;
const SUNSET: f32 = 0.5;
const MIDNIGHT: f32 = 0.75;

/// How far the sun's path leans, as in `sky/atmosphere.rs`.
const TILT: f32 = 0.35;

/// Columns drawn on each side of the middle one.
const DRAWN: i32 = 2;

/// Rolling ground with posts that fade into the distance, a pond to the southwest, trees, and to
/// the north a hill with a tunnel into it. The ground's surface is at y = 1.
fn land(registry: &BlockRegistry) -> impl Fn(BlockPos) -> BlockState {
    let state = |name| state(registry, name);
    let (grass, dirt, stone) = (state("grass_block"), state("dirt"), state("stone"));
    let (sand, water, bricks) = (state("sand"), state("water"), state("bricks"));
    let (log, leaves) = (state("log[axis=y]"), state("leaves"));
    move |BlockPos { x, y, z }| {
        // Pyramids of `height` around a middle.
        let bump = |cx: i32, cz: i32, height: i32| height - (x - cx).abs().max((z - cz).abs()) / 2;
        let rise = [
            bump(34, -8, 9),
            bump(-38, -14, 11),
            bump(20, 44, 8),
            bump(-14, -58, 12),
            bump(52, -44, 14),
        ]
        .into_iter()
        .fold(0, i32::max);
        let pond = (-26..=-8).contains(&x) && (6..=26).contains(&z);
        // Behind the tunnel's mouth it goes 20 blocks into the hill, far further than light.
        let tunnel = x.abs() <= 2 && (1..=4).contains(&y) && (-30..=-10).contains(&z);
        let hill = (-34..=-10).contains(&z)
            && y <= 9 - (x.abs() - 6).max(0) / 2 - ((z + 22).abs() - 10).max(0);
        match y {
            _ if tunnel => BlockState::AIR,
            1.. if hill => stone,
            0 if pond => water,
            -1 if pond => sand,
            ..-3 => stone,
            -3..0 => dirt,
            _ if y < rise => dirt,
            _ if y == rise => grass,
            1..=4 if (x, z) == (11, -2) || (x, z) == (-12, 0) => log,
            5..=7 if ((x - 11).abs() <= 2 && (z + 2).abs() <= 2) && (x + y + z) % 5 != 0 => leaves,
            5..=7 if ((x + 12).abs() <= 2 && z.abs() <= 2) && (x + y + z) % 5 != 0 => leaves,
            1..=9
                if x.rem_euclid(14) == 6 && z.rem_euclid(14) == 6 && x.abs().max(z.abs()) > 18 =>
            {
                bricks
            }
            _ => BlockState::AIR,
        }
    }
}

struct Scene {
    gpu: Gpu,
    renderer: Renderer,
}

impl Scene {
    fn new(gpu: Gpu, content: &Content, meshes: &[(SectionPos, SectionMesh)]) -> Self {
        let mut renderer = renderer(&gpu, content, SIZE);
        renderer.add(Sky::new(&renderer.setup()));
        for (pos, mesh) in meshes {
            terrain(&mut renderer).upload(*pos, mesh);
        }
        Self { gpu, renderer }
    }

    fn draw(&mut self, frame: &FrameInput<'_>) -> Image {
        draw(&self.gpu, &mut self.renderer, SIZE, frame)
    }
}

fn land_meshes(content: &Content) -> Vec<(SectionPos, SectionMesh)> {
    let block = land(&content.blocks);
    lit_meshes(content, DRAWN, block)
}

/// Sheets of water to the east and west with nothing at all behind them, as at the rim of the
/// loaded world, where a look into the sea can pass out of its far side.
fn water_in_the_air(content: &Content) -> Vec<(SectionPos, SectionMesh)> {
    let water = state(&content.blocks, "water");
    let sheet = move |BlockPos { y, .. }| match y {
        10 => (water, Light::FULL_SKY),
        _ => (BlockState::AIR, Light::FULL_SKY),
    };
    [SectionPos::new(3, 0, 0), SectionPos::new(-4, 0, 0)]
        .map(|pos| (pos, mesh_of(&content.blocks, pos, sheet)))
        .into()
}

/// Degrees. Wide, so that a view of the ground has sky above it.
fn camera(position: DVec3, yaw: f32, pitch: f32, fov_y: f32) -> Camera {
    Camera {
        position,
        yaw: yaw.to_radians(),
        pitch: pitch.to_radians(),
        fov_y: fov_y.to_radians(),
        aspect: SIZE.0 as f32 / SIZE.1 as f32,
    }
}

const EYE: DVec3 = DVec3::new(0.5, 2.62, 8.5);
/// High enough to see the sun sit on the horizon over the hills.
const LOOKOUT: DVec3 = DVec3::new(0.5, 9.0, 8.5);

fn frame(camera: Camera, time_of_day: f32, day: u64) -> FrameInput<'static> {
    FrameInput {
        time_of_day,
        sky: Some(SkyInput { day }),
        fog: Fog {
            start: 30.0,
            end: 75.0,
            ..Fog::default()
        },
        ..FrameInput::new(camera)
    }
}

/// Towards the sun, or with a minus towards the moon.
fn sun(time_of_day: f32) -> Vec3 {
    let (sin, cos) = (time_of_day * TAU).sin_cos();
    Vec3::new(cos, sin * TILT.cos(), sin * TILT.sin())
}

fn matches(golden: &str, time_of_day: f32, day: u64, eye: DVec3, yaw: f32, pitch: f32) {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut scene = Scene::new(gpu, &content, &land_meshes(&content));
    let image = scene.draw(&frame(camera(eye, yaw, pitch, 90.0), time_of_day, day));
    testing::assert_golden(golden, &image, Tolerance::default());
}

#[test]
fn sunrise_matches_golden() {
    matches("sky_sunrise", SUNRISE, 0, LOOKOUT, 72.0, 6.0);
}

#[test]
fn noon_matches_golden() {
    matches("sky_noon", NOON, 0, EYE, 163.0, 31.0);
}

#[test]
fn sunset_matches_golden() {
    matches("sky_sunset", SUNSET, 0, LOOKOUT, -76.0, 6.0);
}

/// The second night, when the moon is no longer quite full.
#[test]
fn midnight_matches_golden() {
    matches("sky_midnight", MIDNIGHT, 1, EYE, 196.0, 31.0);
}

/// What the camera's pixel looks along.
fn ray(camera: &Camera, x: u32, y: u32) -> Vec3 {
    let at = |place: u32, size: u32| (place as f32 + 0.5) / size as f32 * 2.0 - 1.0;
    let clip = Vec3::new(at(x, SIZE.0), -at(y, SIZE.1), 0.5);
    camera
        .view_projection()
        .inverse()
        .project_point3(clip)
        .normalize()
}

/// Paints over the pixels near the sun and the moon, which only the sky has.
fn without_discs(image: &mut Image, camera: &Camera, time_of_day: f32) {
    let sun = sun(time_of_day);
    for y in 0..image.height {
        for x in 0..image.width {
            if ray(camera, x, y).dot(sun).abs() > 8.0_f32.to_radians().cos() {
                let at = (y * image.width + x) as usize * 4;
                image.rgba[at..at + 4].fill(0);
            }
        }
    }
}

/// Terrain that is all fog looks like the sky that is behind it, at dawn and dusk too, towards
/// the sun and away from it, from the ground and from high up. So no edge shows anywhere.
#[test]
fn terrain_in_fog_cannot_be_told_from_the_sky() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut meshes = land_meshes(&content);
    meshes.extend(water_in_the_air(&content));
    let mut sky_only = Scene::new(gpu.clone(), &content, &[]);
    let mut scene = Scene::new(gpu, &content, &meshes);
    let high = DVec3::new(0.5, 90.0, 8.5);
    let views = [(EYE, 0.0), (high, -38.0)];
    for time in [SUNRISE, 0.02, NOON, SUNSET, MIDNIGHT] {
        for (eye, pitch) in views {
            // East, where the sun rises, west, where it sets, and along the middle.
            for yaw in [92.0, -92.0, 5.0] {
                let camera = camera(eye, yaw, pitch, 70.0);
                let mut frame = frame(camera, time, 0);
                let clear = FrameInput {
                    fog: Fog::default(),
                    ..frame
                };
                frame.fog = Fog {
                    start: 0.0,
                    end: 0.01,
                    ..Fog::default()
                };
                let mut sky = sky_only.draw(&frame);
                let mut fogged = scene.draw(&frame);
                let mut terrain = scene.draw(&clear);
                for image in [&mut sky, &mut fogged, &mut terrain] {
                    without_discs(image, &camera, time);
                }
                let covered = testing::differing_pixels(&sky, &terrain, 8);
                assert!(covered > 0.15, "{time} {yaw} {pitch}: only {covered}");
                let edge = testing::differing_pixels(&sky, &fogged, 1);
                // Stars are only in the sky, where terrain hides them.
                let allowed = if time == MIDNIGHT { 0.01 } else { 0.0005 };
                assert!(edge <= allowed, "{time} {yaw} {pitch}: {edge}");
            }
        }
    }
}

/// How bright the pixels in a rectangle are on average, 0 to 255.
fn brightness(image: &Image, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> f32 {
    let count = xs.len() * ys.len();
    let sum: f32 = ys
        .flat_map(|y| xs.clone().map(move |x| (x, y)))
        .map(|(x, y)| {
            let [r, g, b, _] = image.pixel(x, y).map(f32::from);
            0.2126 * r + 0.7152 * g + 0.0722 * b
        })
        .sum();
    sum / count as f32
}

/// A night under the moon: the ground near the player can be made out, and a cave without a lamp
/// is much darker.
#[test]
fn moonlit_ground_can_be_seen_and_a_cave_is_far_darker() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut scene = Scene::new(gpu, &content, &land_meshes(&content));
    // Level, into the tunnel: its end is in the middle, grass at the bottom.
    let into = camera(DVec3::new(0.5, 2.62, 2.0), 0.0, 0.0, 65.0);
    let mut see = |time| {
        let mut frame = frame(into, time, 4);
        frame.fog = Fog::default();
        let image = scene.draw(&frame);
        let end = brightness(&image, 232..248, 140..150);
        let ground = brightness(&image, 170..310, 270..296);
        (ground, end, image)
    };
    let (ground_by_day, end_by_day, _) = see(NOON);
    let (ground, end, night) = see(MIDNIGHT);
    // Both in one picture: the ground at the bottom and the end of a tunnel in the middle.
    testing::assert_golden("sky_moonlit_cave", &night, Tolerance::default());
    // The darkest a cave gets does not go by the time.
    assert!(
        (end - end_by_day).abs() < 6.0,
        "{end} at night, {end_by_day} by day"
    );
    assert!(ground > 28.0, "the ground is {ground} at night");
    assert!(end < ground / 2.5, "the cave is {end}, the ground {ground}");
    assert!(
        ground_by_day > ground * 1.6,
        "{ground_by_day} against {ground}"
    );
}

/// The moon goes from full to new and back in eight nights, and lights up from the other side.
#[test]
fn the_moon_has_eight_phases() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut scene = Scene::new(gpu, &content, &[]);
    let towards = -sun(MIDNIGHT);
    let camera = camera(
        DVec3::ZERO,
        towards.x.atan2(-towards.z).to_degrees(),
        towards.y.asin().to_degrees(),
        12.0,
    );
    // The number of lit pixels, and how far to the right of the middle they lie.
    let mut lit = |day| {
        let image = scene.draw(&frame(camera, MIDNIGHT, day));
        // The moon fills the middle; a star may show elsewhere.
        let lit: Vec<u32> = (SIZE.1 / 2 - 70..SIZE.1 / 2 + 70)
            .flat_map(|y| (SIZE.0 / 2 - 70..SIZE.0 / 2 + 70).map(move |x| (x, y)))
            .filter(|&(x, y)| image.pixel(x, y)[0] > 80)
            .map(|(x, _)| x)
            .collect();
        let right = lit.iter().map(|x| *x as f32 - image.width as f32 / 2.0);
        let right = right.sum::<f32>() / lit.len().max(1) as f32;
        (lit.len(), right)
    };
    let phases: Vec<_> = (0..8).map(&mut lit).collect();
    let [full, gibbous, half, crescent, new, c2, h2, g2] = phases[..] else {
        unreachable!("eight")
    };
    assert!(full.0 > 3000, "{phases:?}");
    assert!(
        full.0 > gibbous.0 && gibbous.0 > half.0 && half.0 > crescent.0,
        "{phases:?}"
    );
    assert!(crescent.0 > 0 && new.0 == 0, "{phases:?}");
    for (waning, waxing) in [(gibbous, g2), (half, h2), (crescent, c2)] {
        assert_eq!(waning.0, waxing.0, "{phases:?}");
        assert!(waning.1 * waxing.1 < 0.0, "{phases:?}");
    }
    assert_eq!(lit(8), full);
}

/// Water would bend what is above it out of its place, so an eye in it sees no sun, moon or stars,
/// with or without a surface in front of them.
#[test]
fn an_eye_under_water_sees_no_moon() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut scene = Scene::new(gpu, &content, &[]);
    let towards = -sun(MIDNIGHT);
    let camera = camera(
        DVec3::ZERO,
        towards.x.atan2(-towards.z).to_degrees(),
        towards.y.asin().to_degrees(),
        12.0,
    );
    // Full and new: what differs between them is the moon.
    let mut moon = |fluid| {
        let [full, new] = [0, 4].map(|day| {
            scene.draw(&FrameInput {
                fluid,
                ..frame(camera, MIDNIGHT, day)
            })
        });
        testing::differing_pixels(&full, &new, 0)
    };
    // Close below the surface, where the water itself hides next to nothing.
    let fluid = FluidView {
        surface: 0.2,
        tint: Vec3::from(DEFAULT_TINTS[Tint::Water as usize].map(|c| f32::from(c) / 255.0)),
        sky: 1.0,
        block: 0.0,
    };
    assert!(moon(None) > 0.01);
    assert_eq!(moon(Some(fluid)), 0.0);
}

/// The stars turn with the sun: looking along the axis, a quarter of a day turns the picture of
/// them by a quarter.
#[test]
fn the_stars_turn_with_the_sky() {
    let Some(gpu) = testing::gpu() else { return };
    let size = 512;
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, (size, size));
    renderer.add(Sky::new(&renderer.setup()));
    // North, and up by the lean of the sun's path: the end of the axis that is above the ground.
    let camera = Camera {
        position: DVec3::ZERO,
        yaw: 0.0,
        pitch: TILT,
        fov_y: 16.0_f32.to_radians(),
        aspect: 1.0,
    };
    let mut stars = |time| {
        let image = draw(&gpu, &mut renderer, (size, size), &frame(camera, time, 0));
        (0..size * size)
            .filter(|i| image.pixel(i % size, i / size)[2] > 110)
            .map(|i| (i % size, i / size))
            .collect::<std::collections::HashSet<_>>()
    };
    let (before, after) = (stars(0.65), stars(0.9));
    assert!(before.len() > 20, "{}", before.len());
    // A quarter turn, whichever way round the screen shows it.
    let near = |(x, y): (u32, u32)| {
        (x.saturating_sub(1)..=x + 1)
            .any(|x| (y.saturating_sub(1)..=y + 1).any(|y| after.contains(&(x, y))))
    };
    let found = |turn: fn(u32, (u32, u32)) -> (u32, u32)| {
        let found = before.iter().filter(|at| near(turn(size, **at))).count();
        found as f32 / before.len() as f32
    };
    let left = found(|size, (x, y)| (y, size - 1 - x));
    let right = found(|size, (x, y)| (size - 1 - y, x));
    assert!(
        left.max(right) > 0.9,
        "{left} or {right} of {}",
        before.len()
    );
    // And not for lack of looking.
    assert!(left.min(right) < 0.5, "{left} and {right}");
}

#[test]
fn a_frame_without_a_sky_is_the_colour_of_the_fog() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut scene = Scene::new(gpu, &content, &[]);
    let mut frame = frame(camera(EYE, 0.0, 20.0, 70.0), MIDNIGHT, 0);
    frame.sky = None;
    let image = scene.draw(&frame);
    let first = image.pixel(0, 0);
    assert!(image.rgba.as_chunks::<4>().0.iter().all(|p| *p == first));
    // The default fog, a clear blue, not the night.
    assert!(first[2] > 200, "{first:?}");
}
