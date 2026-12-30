//! What ends up on the screen, compared with meshing everything from scratch.

mod common;

use std::collections::HashMap;
use std::sync::mpsc::channel;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use common::{Screen, camera, content, expected, settle, solid, square, terrain};
use glam::{DVec3, Vec3};
use outcrop_client::ClientWorld;
use outcrop_content::{Content, Tint};
use outcrop_jobs::{JobCounts, JobPool};
use outcrop_mesh::{FaceLinks, connectivity};
use outcrop_types::{
    BiomeId, BlockPos, BlockState, ColumnPos, LocalPos, MIN_Y, SECTION_VOLUME, SECTIONS_PER_COLUMN,
    SectionPos,
};
use outcrop_world::{Column, Light, LightSection, Section};
use proptest::prelude::*;

const EYE: DVec3 = DVec3::new(16.0, 90.0, 16.0);

fn sections(pos: ColumnPos) -> impl Iterator<Item = SectionPos> {
    (0..SECTIONS_PER_COLUMN).map(move |i| pos.section(i))
}

/// Every section with all its neighbours looks as it should and is linked through as it should
/// be, and nothing is left of columns that are gone.
fn check(world: &ClientWorld, content: &Content, screen: &Screen) {
    for pos in screen.meshes.keys() {
        assert!(world.column(pos.column()).is_some(), "{pos:?} is a ghost");
    }
    for pos in square(4).filter(|pos| world.is_surrounded(*pos)) {
        for section in sections(pos) {
            let mesh = expected(world, content, section);
            let shown = screen.meshes.get(&section);
            assert!(shown == (!mesh.is_empty()).then_some(&mesh), "{section:?}");
            let blocks = &world.column(pos).expect("surrounded").sections;
            let links = connectivity(&blocks[section.index_in_column().unwrap()], &content.blocks);
            assert_eq!(screen.links(section), links, "{section:?}");
        }
    }
}

#[test]
fn each_section_is_meshed_once_and_only_with_all_neighbours() {
    let content = content();
    let jobs = Arc::new(JobPool::new(4).unwrap());
    let mut world = ClientWorld::new(Arc::clone(&content), jobs);
    let mut screen = Screen::default();
    let column = terrain(&content);
    // One at a time and in no good order, with frames in between.
    let mut order: Vec<_> = square(3).collect();
    order.sort_by_key(|pos| (pos.x * 31 + pos.z * 17).rem_euclid(23));
    for pos in order {
        world.load(column(pos));
        world.start_meshes(&camera(EYE));
        world.finish_meshes(&mut screen);
    }
    settle(&mut world, &camera(EYE), &mut screen);
    check(&world, &content, &screen);
    assert!(screen.meshes.len() > 25);
    let mut counts = HashMap::new();
    for pos in &screen.uploads {
        *counts.entry(*pos).or_insert(0) += 1;
        // The rim has no meshes at all.
        assert!(pos.x.abs() <= 2 && pos.z.abs() <= 2, "{pos:?}");
    }
    assert!(counts.values().all(|count| *count == 1));
}

#[test]
fn the_nearest_go_first_and_those_in_view_before_those_behind() {
    let content = content();
    // One worker, so that the order of the answers is the order of the ranks.
    let jobs = Arc::new(JobPool::new(1).unwrap());
    let mut world = ClientWorld::new(Arc::clone(&content), jobs);
    let mut screen = Screen::default();
    let column = terrain(&content);
    square(4).for_each(|pos| world.load(column(pos)));
    let camera = camera(EYE);
    settle(&mut world, &camera, &mut screen);

    let frustum = camera.frustum();
    let far = |pos: &SectionPos| {
        let middle = pos.origin().min_corner() + DVec3::splat(16.0);
        middle.distance_squared(EYE)
    };
    let (seen, hidden): (Vec<_>, Vec<_>) =
        (screen.uploads.iter()).partition(|pos| frustum.sees_section(**pos));
    assert!(seen.len() > 20 && hidden.len() > 20);
    assert!(seen.iter().is_sorted_by_key(&far));
    assert!(hidden.iter().is_sorted_by_key(&far));
    // Twice as far in view is as good as once behind.
    let place = |pos: &SectionPos| screen.uploads.iter().position(|p| p == pos);
    for (a, b) in seen.iter().flat_map(|a| hidden.iter().map(move |b| (a, b))) {
        assert_eq!(far(a) < 4.0 * far(b), place(a) < place(b), "{a:?} {b:?}");
    }
}

/// Waits until the workers have nothing to do, without taking their answers.
fn wait(jobs: &JobPool) {
    let kind = jobs.kind("mesh", 1);
    while jobs.counts(kind) != JobCounts::default() {
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn an_answer_from_before_a_change_is_dropped() {
    let content = content();
    let jobs = Arc::new(JobPool::new(1).unwrap());
    let mut world = ClientWorld::new(Arc::clone(&content), Arc::clone(&jobs));
    let mut screen = Screen::default();
    square(1).for_each(|pos| world.load(Arc::new(Column::empty(pos))));
    assert!(world.is_meshed(), "air needs no jobs");

    let stone = solid(&content);
    let section = SectionPos::new(0, 2, 0);
    world.set_blocks(section, &[(LocalPos::new(5, 5, 5), stone)]);
    world.start_meshes(&camera(EYE));
    wait(&jobs);
    // The answer lies there, but now it is wrong.
    world.set_blocks(section, &[(LocalPos::new(9, 9, 9), stone)]);
    world.finish_meshes(&mut screen);
    assert!(screen.uploads.is_empty());
    settle(&mut world, &camera(EYE), &mut screen);
    assert_eq!(screen.uploads, [section]);
    assert_eq!(screen.meshes[&section].quad_count(), 12);
    check(&world, &content, &screen);
}

#[test]
fn a_column_that_goes_and_comes_back_does_not_take_old_answers() {
    let content = content();
    let jobs = Arc::new(JobPool::new(1).unwrap());
    let mut world = ClientWorld::new(Arc::clone(&content), Arc::clone(&jobs));
    let mut screen = Screen::default();
    let stone = solid(&content);
    let place = BlockPos::new(5, 70, 5);
    square(1).for_each(|pos| {
        let mut column = Column::empty(pos);
        if pos == place.column() {
            column.set(place, stone);
        }
        world.load(Arc::new(column));
    });
    world.start_meshes(&camera(EYE));
    wait(&jobs);
    world.unload(place.column(), &mut screen);
    world.finish_meshes(&mut screen);
    assert!(screen.uploads.is_empty(), "it is gone");

    world.load(Arc::new(Column::empty(place.column())));
    settle(&mut world, &camera(EYE), &mut screen);
    assert!(screen.meshes.is_empty(), "it is empty now");
}

/// Sections that are plainly without faces are not meshed, but one of them may still show those
/// it had before.
#[test]
fn a_section_that_gets_buried_loses_its_faces() {
    let content = content();
    let jobs = Arc::new(JobPool::new(2).unwrap());
    let mut world = ClientWorld::new(Arc::clone(&content), jobs);
    let mut screen = Screen::default();
    let stone = solid(&content);
    let full = |pos: ColumnPos| {
        let mut column = Column::empty(pos);
        for section in &mut column.sections {
            *section = Arc::new(Section::uniform(stone));
        }
        Arc::new(column)
    };
    let hole = ColumnPos::new(1, 0);
    square(2).for_each(|pos| world.load(full(pos)));
    world.load(Arc::new(Column::empty(hole)));
    settle(&mut world, &camera(EYE), &mut screen);
    let wall = SectionPos::new(0, 2, 0);
    assert!(screen.meshes.contains_key(&wall));

    world.unload(hole, &mut screen);
    world.load(full(hole));
    settle(&mut world, &camera(EYE), &mut screen);
    assert!(!screen.meshes.contains_key(&wall));
    check(&world, &content, &screen);
}

/// Culling goes by them: links that stay closed after a change hide what has come into view.
#[test]
fn links_follow_edits_and_columns_that_come_and_go() {
    let content = content();
    let jobs = Arc::new(JobPool::new(2).unwrap());
    let mut world = ClientWorld::new(Arc::clone(&content), jobs);
    let mut screen = Screen::default();
    let stone = solid(&content);
    let rock = |pos: ColumnPos| {
        let mut column = Column::empty(pos);
        for section in &mut column.sections {
            *section = Arc::new(Section::uniform(stone));
        }
        Arc::new(column)
    };
    let all = |state: BlockState| -> Vec<_> {
        (0..SECTION_VOLUME)
            .map(|i| (LocalPos::from_index(i).expect("inside"), state))
            .collect()
    };
    square(2).for_each(|pos| world.load(rock(pos)));
    settle(&mut world, &camera(EYE), &mut screen);
    let dug = SectionPos::new(0, 2, 0);
    assert_eq!(screen.links(dug), FaceLinks::NONE);

    // All at once: nothing of it has faces afterwards, so only the links say what changed.
    world.set_blocks(dug, &all(BlockState::AIR));
    settle(&mut world, &camera(EYE), &mut screen);
    assert!(!screen.meshes.contains_key(&dug));
    assert_eq!(screen.links(dug), FaceLinks::ALL);
    check(&world, &content, &screen);

    world.set_blocks(dug, &all(stone));
    settle(&mut world, &camera(EYE), &mut screen);
    assert_eq!(screen.links(dug), FaceLinks::NONE);
    check(&world, &content, &screen);

    world.unload(dug.column(), &mut screen);
    assert_eq!(screen.links(dug), FaceLinks::ALL, "what is gone is open");
    world.load(rock(dug.column()));
    settle(&mut world, &camera(EYE), &mut screen);
    assert_eq!(screen.links(dug), FaceLinks::NONE);
    check(&world, &content, &screen);

    // A new version of a column that is there.
    world.load(Arc::new(Column::empty(dug.column())));
    settle(&mut world, &camera(EYE), &mut screen);
    assert_eq!(screen.links(dug), FaceLinks::ALL);
    check(&world, &content, &screen);
}

/// Scripts depend on it: the renderer draws in an order that follows from that of the uploads.
#[test]
fn waiting_gives_the_meshes_in_the_order_they_were_asked_for() {
    let content = content();
    let column = terrain(&content);
    let run = |workers| {
        let jobs = Arc::new(JobPool::new(workers).unwrap());
        let mut world = ClientWorld::new(Arc::clone(&content), jobs);
        let mut screen = Screen::default();
        square(2).for_each(|pos| world.load(column(pos)));
        // All at once, or the number of workers would decide what is asked for together.
        world.start_meshes(&camera(EYE));
        assert_eq!(world.stats().queued, 0);
        world.wait_for_meshes(&mut screen);
        screen.uploads
    };
    // Enough workers to take all at once, caves and all: each takes 16 jobs.
    let first = run(6);
    assert!(first.len() > 8);
    for _ in 0..5 {
        assert_eq!(run(9), first);
    }
}

/// The pool may be busy with something else for long.
/// The sea with its top block at 60, a stone, a slab, a pane of glass and a torch in it, a ledge and a cave that goes far into rock,
/// both in water. Nothing jumps when the eye comes under them: neither how much water it sees above
/// itself, nor how bright that is.
#[test]
fn a_roof_over_the_eye_is_not_the_surface() {
    let content = &*CONTENT;
    let water = content.blocks.state("water").expect("in the base pack");
    let stone = solid(content);
    let single = [
        (5, stone),
        (8, content.blocks.state("cobble_slab").unwrap()),
        (10, content.blocks.state("glass").unwrap()),
        (20, content.blocks.state("torch").unwrap()),
    ];
    let mut world = ClientWorld::new(Arc::clone(content), Arc::clone(&JOBS));
    for x in 0..2 {
        let mut column = Column::empty(ColumnPos::new(x, 0));
        for (bx, z, y) in (0..32 * 32 * 32).map(|i| (i % 32, i / 32 % 32, 32 + i / 1024)) {
            let pos = BlockPos::new(32 * x + bx, y, z);
            let is_rock = match (pos.x, y, z) {
                (12..=14, 53, _) => true,
                // The cave, 3 high and wide.
                (30.., 50..=52, 15..=17) => false,
                (30.., ..=63, _) => true,
                _ => false,
            };
            if is_rock {
                column.set(pos, stone);
            } else if y <= 60 {
                column.set(pos, water);
            }
        }
        for (x, state) in single.into_iter().filter(|_| x == 0) {
            column.set(BlockPos::new(x, 52, 16), state);
        }
        // As dark as can be below, so that nothing hides what the search gets wrong.
        for section in 0..column.light.len() {
            let is_above = ColumnPos::new(x, 0).section(section).y >= 2;
            let light = if is_above {
                Light::FULL_SKY
            } else {
                Light::DARK
            };
            column.light[section] = Arc::new(LightSection::uniform(light));
        }
        world.load(Arc::new(column));
    }
    // How much of a point far above is hidden, and the light.
    let mut at = |x: f64, y: f64, z: f64| {
        let view = world.fluid_around(&camera(DVec3::new(x, y, z)));
        let view = view.expect("in the sea");
        let way = view.surface - y;
        (view.surface, 1.0 - (-0.11 * way).exp(), f64::from(view.sky))
    };
    for (y, z) in [(51.5, 16.5), (51.1, 15.2), (50.3, 17.8), (52.7, 16.4)] {
        let xs = (0..).map(|i| 1.0 + 0.03 * f64::from(i));
        let mut before: Option<(f64, f64)> = None;
        for x in xs.take_while(|x| *x < 60.0) {
            let is_in = |at: i32| (f64::from(at) - 0.1..f64::from(at) + 1.1).contains(&x);
            if y > 52.0 && single.iter().any(|(at, _)| is_in(*at)) {
                before = None;
                continue;
            }
            let (surface, hidden, light) = at(x, y, z);
            if x < 33.0 {
                assert_eq!(surface, 60.875, "at {x} {y} {z}");
            }
            if let Some((h, l)) = before {
                let jump = f64::max((hidden - h).abs(), (light - l).abs());
                assert!(
                    jump < 0.03,
                    "at {x} {y} {z}: {h} {l}, then {hidden} {light}"
                );
            }
            before = Some((hidden, light));
        }
        // Far inside no light is left, and all fades away.
        let (_, hidden, light) = at(59.0, y, z);
        assert!(hidden > 0.9 && light == 0.0, "{hidden} {light}");
    }
}

/// What is remembered of the water around the eye is as good as a fresh look, whatever changes and
/// wherever: near and far, at the edges of what is looked at, and in the roof high above.
#[test]
fn what_is_known_of_the_water_around_the_eye_is_never_old() {
    let content = &*CONTENT;
    let [water, stone, glass] =
        ["water", "stone", "glass"].map(|name| content.blocks.state(name).unwrap());
    let columns: Vec<_> = square(1)
        .map(|pos| {
            let mut column = Column::empty(pos);
            let origin = pos.section(0).origin();
            for (x, y, z) in (0..32 * 32 * 72).map(|i| (i % 32, i / 1024, i / 32 % 32)) {
                let state = if y > 70 { stone } else { water };
                column.set(BlockPos::new(origin.x + x, y, origin.z + z), state);
            }
            Arc::new(column)
        })
        .collect();
    let world_of = |columns: &mut dyn Iterator<Item = Arc<Column>>| {
        let mut world = ClientWorld::new(Arc::clone(content), Arc::clone(&JOBS));
        columns.for_each(|column| world.load(column));
        world
    };
    // Changes are told by section. Of the ones to the east and north, only the last blocks that
    // make a difference are within reach.
    let camera = camera(DVec3::new(26.2, 14.2, 6.4));
    let middle = BlockPos::containing(camera.position - 0.5);
    let middle = [middle.x, middle.y, middle.z];
    let mut random = 7_u32;
    let mut next = |below: i32| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 8) as i32 % below
    };
    let mut views = Vec::new();
    // Many times from the start, as after some holes more of them change little.
    for round in 0..40 {
        let mut world = world_of(&mut columns.iter().cloned());
        world.fluid_around(&camera);
        for step in 0..16 {
            // Close by, or at one of the edges, or in the roof.
            let mut at = middle.map(|c| c - 8 + next(18));
            let is_first = step == 0;
            match if is_first { 0 } else { next(4) } {
                0 => {
                    // Straight ahead, as far as makes a difference.
                    let axis = round % 3;
                    at = middle;
                    at[axis] += [-6, 7, -7, 8][round / 3 % 4];
                }
                1 => at[1] = 71,
                _ => {}
            }
            // The eye stays in water.
            if (0..3).all(|i| (0..2).contains(&(at[i] - middle[i]))) {
                continue;
            }
            let pos = BlockPos::new(at[0], at[1], at[2]);
            let state =
                [BlockState::AIR, stone, glass, water][if is_first { 0 } else { next(4) as usize }];
            if !is_first && next(4) == 0 {
                let light = Light::new(next(16) as u8, 0);
                world.set_light(pos.section(), Arc::new(LightSection::uniform(light)));
            } else {
                world.set_blocks(pos.section(), &[(pos.local(), state)]);
            }
            let mut now = square(1).map(|pos| Arc::clone(world.column(pos).unwrap()));
            let mut fresh = world_of(&mut now);
            let view = world.fluid_around(&camera);
            assert!(view.is_some());
            assert_eq!(
                view,
                fresh.fluid_around(&camera),
                "round {round}, step {step}, {pos:?}"
            );
            views.extend(view);
        }
    }
    views.dedup();
    assert!(views.len() > 100, "only {} different views", views.len());
}

/// Further down than anybody looks for the surface, the sea is still open.
#[test]
fn the_deep_sea_has_no_roof() {
    let content = &*CONTENT;
    let water = content.blocks.state("water").unwrap();
    let mut world = ClientWorld::new(Arc::clone(content), Arc::clone(&JOBS));
    let mut column = Column::empty(ColumnPos::new(0, 0));
    for (x, y, z) in (0..32 * 32 * 120).map(|i| (i % 32, i / 1024, i / 32 % 32)) {
        column.set(BlockPos::new(x, y, z), water);
    }
    // Dark below 64, as light in water ends. What is left comes from the surface.
    for (i, section) in column.light.iter_mut().enumerate() {
        let is_deep = ColumnPos::new(0, 0).section(i).y < 2;
        let light = if is_deep {
            Light::DARK
        } else {
            Light::FULL_SKY
        };
        *section = Arc::new(LightSection::uniform(light));
    }
    world.load(Arc::new(column));
    let mut before = f64::INFINITY;
    for down in (1..1100).map(|i| f64::from(i) * 0.1) {
        let eye = DVec3::new(16.3, 119.0 - down, 16.6);
        let view = world.fluid_around(&camera(eye)).expect("in the sea");
        assert!(view.surface - eye.y > down.min(60.0), "{down}: {view:?}");
        // It gets darker with the depth, but not dark.
        let light = f64::from(view.sky);
        assert!(
            light <= before + 0.01 && light > 0.2,
            "{down}: {light} after {before}"
        );
        before = light;
    }
}

/// The surface of the sea lies in the lowest layer of a section, and its colour comes from how deep
/// it is, which the sections below decide. No light changes here that would hide a mistake.
#[test]
fn water_gets_its_new_depth_when_the_bottom_changes_in_the_section_below() {
    let content = &*CONTENT;
    let water = content.blocks.state("water").expect("in the base pack");
    let mut world = ClientWorld::new(Arc::clone(content), Arc::clone(&JOBS));
    let mut screen = Screen::default();
    for pos in square(2) {
        let mut column = Column::empty(pos);
        let origin = pos.section(0).origin();
        for (x, z) in (0..32).flat_map(|x| (0..32).map(move |z| (x, z))) {
            for y in 40..=64 {
                column.set(BlockPos::new(origin.x + x, y, origin.z + z), water);
            }
        }
        world.load(Arc::new(column));
    }
    settle(&mut world, &camera(EYE), &mut screen);
    let stone = solid(content);
    // As far down as counts, and once at a corner where four columns meet.
    for (at, state) in [
        (BlockPos::new(9, 60, 9), stone),
        (BlockPos::new(0, 55, 0), stone),
        (BlockPos::new(20, 50, 31), stone),
        (BlockPos::new(9, 60, 9), water),
        (BlockPos::new(5, 52, 5), BlockState::AIR),
    ] {
        world.set_blocks(at.section(), &[(at.local(), state)]);
        settle(&mut world, &camera(EYE), &mut screen);
        check(&world, content, &screen);
    }
}

/// A lake under the open sky, and one under a roof, both 20 deep with their top block at 60.
#[test]
fn the_fluid_around_the_eye_ends_at_its_surface_and_is_as_bright_as_there() {
    let content = &*CONTENT;
    let water = content.blocks.state("water").expect("in the base pack");
    let mut world = ClientWorld::new(Arc::clone(content), Arc::clone(&JOBS));
    for (x, sky) in [(0, 15), (1, 0)] {
        let mut column = Column::empty(ColumnPos::new(x, 0));
        for (bx, bz) in (0..32).flat_map(|bx| (0..32).map(move |bz| (bx, bz))) {
            for y in 41..=60 {
                column.set(BlockPos::new(32 * x + bx, y, bz), water);
            }
        }
        column.light = std::array::from_fn(|_| Arc::new(LightSection::uniform(Light::new(sky, 3))));
        world.load(Arc::new(column));
    }
    let mut at = |x: f64, y: f64| world.fluid_around(&camera(DVec3::new(x, y, 16.0)));

    let top = at(16.0, 60.5).expect("in the lake");
    assert_eq!(top.surface, 60.875);
    // Of the first biome, as the columns say nothing else.
    let colour = content.biomes.tints().colour(Tint::Water, BiomeId(0));
    let colour = Vec3::from(colour.map(|c| f32::from(c) / 255.0));
    assert!((top.tint - colour).length() < 1e-6);
    assert!((top.sky - 1.0).abs() < 1e-6 && (top.block - 0.2).abs() < 1e-6);
    // The same surface from the bottom, and from so little above it that the picture dips in.
    assert_eq!(at(16.0, 41.2).expect("in the lake").surface, 60.875);
    assert_eq!(at(16.0, 60.9).expect("just above").surface, 60.875);
    assert_eq!(at(16.0, 61.2), None);
    assert_eq!(at(16.0, 40.5), None);
    // Dark under the roof, and nothing where no world is known.
    assert_eq!(at(48.0, 50.0).expect("in the other").sky, 0.0);
    assert_eq!(at(-16.0, 50.0), None);
}

/// From one biome into another the colour of the water around the eye changes evenly, over the five
/// blocks that a block at the border sees too.
#[test]
fn the_colour_around_the_eye_goes_over_from_one_biome_to_the_next() {
    let content = &*CONTENT;
    let water = content.blocks.state("water").expect("in the base pack");
    let biome = |name| content.biomes.id(name).expect("in the base pack");
    let (west, east) = (biome("desert"), biome("ocean"));
    let mut world = ClientWorld::new(Arc::clone(content), Arc::clone(&JOBS));
    for x in [0, 1] {
        let mut column = Column::empty(ColumnPos::new(x, 0));
        column.sections[8] = Arc::new(Section::uniform(water));
        column.biomes_mut().fill(if x == 0 { west } else { east });
        world.load(Arc::new(column));
    }
    let y = f64::from(ColumnPos::new(0, 0).section(8).origin().y) + 9.0;
    let mut at = |x: f64| {
        let view = world.fluid_around(&camera(DVec3::new(x, y, 16.3)));
        view.expect("in the water").tint * 255.0
    };
    let colour = |biome| {
        let colour = content.biomes.tints().colour(Tint::Water, biome);
        Vec3::from(colour.map(f32::from))
    };
    let (from, to) = (colour(west), colour(east));
    for (x, share) in [
        (20.0, 0.0),
        (29.4, 0.0),
        (30.5, 0.2),
        (32.0, 0.5),
        (32.25, 0.55),
        (34.6, 1.0),
    ] {
        let off = (at(x) - from.lerp(to, share)).abs().max_element();
        assert!(off < 1e-3, "{x}: {off}");
    }
}

/// The same blocks in another biome: the colours change, also those next door.
#[test]
fn a_column_with_other_biomes_is_meshed_again_with_its_neighbours() {
    let content = &*CONTENT;
    let grass = content
        .blocks
        .state("grass_block")
        .expect("in the base pack");
    let biome = |name| content.biomes.id(name).expect("in the base pack");
    let mut world = ClientWorld::new(Arc::clone(content), Arc::clone(&JOBS));
    let mut screen = Screen::default();
    let column = |pos, biome| {
        let mut column = Column::empty(pos);
        column.sections[4] = Arc::new(Section::uniform(grass));
        column.biomes_mut().fill(biome);
        Arc::new(column)
    };
    square(2).for_each(|pos| world.load(column(pos, biome("plains"))));
    settle(&mut world, &camera(EYE), &mut screen);
    let before = screen.meshes.clone();

    let changed = ColumnPos::new(0, 0);
    world.load(column(changed, biome("desert")));
    settle(&mut world, &camera(EYE), &mut screen);
    check(&world, content, &screen);
    for pos in square(1) {
        let section = pos.section(4);
        assert!(screen.meshes[&section] != before[&section], "{pos:?}");
    }
}

#[test]
fn unloading_and_leaving_take_back_jobs() {
    let content = content();
    let jobs = Arc::new(JobPool::new(1).unwrap());
    let (release, busy) = channel::<()>();
    jobs.spawn(jobs.kind("block", 1), 0, move |_| {
        let _ = busy.recv();
    });
    let mut world = ClientWorld::new(Arc::clone(&content), Arc::clone(&jobs));
    let mut screen = Screen::default();
    let column = terrain(&content);
    square(2).for_each(|pos| world.load(column(pos)));
    world.start_meshes(&camera(EYE));
    let kind = jobs.kind("mesh", 1);
    let all = jobs.counts(kind).queued;
    assert!(all > 1);
    assert_eq!(world.stats().meshing, all);

    // Their neighbours stay: only the middle column loses its jobs.
    world.unload(ColumnPos::new(0, 0), &mut screen);
    let left = jobs.counts(kind).queued;
    assert!(left < all, "{left} of {all}");
    drop(world);
    assert_eq!(jobs.counts(kind).queued, 0);
    drop(release);
}

/// As after a panic in the mesher: nothing may wait for ever.
#[test]
fn jobs_that_never_run_still_answer() {
    let content = content();
    let jobs = Arc::new(JobPool::new(2).unwrap());
    let mut world = ClientWorld::new(Arc::clone(&content), Arc::clone(&jobs));
    let mut screen = Screen::default();
    let column = terrain(&content);
    square(1).for_each(|pos| world.load(column(pos)));
    jobs.shutdown();
    settle(&mut world, &camera(EYE), &mut screen);
    assert!(world.stats().failed > 0);
    assert!(screen.uploads.is_empty());
}

#[derive(Clone, Debug)]
enum Step {
    /// A new version, whether it is there or not.
    Load(ColumnPos, u8),
    Unload(ColumnPos),
    Blocks(SectionPos, Vec<(LocalPos, bool)>),
    Light(SectionPos, u8),
    /// Frames may find answers or not.
    Frame,
    /// Everything is on the screen before the next change.
    Settle,
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let column = || (-2..=2, -2..=2).prop_map(|(x, z)| ColumnPos::new(x, z));
    let section = || (column(), 5..9_usize).prop_map(|(pos, i)| pos.section(i));
    // Borders and corners, where neighbours are touched, more often than not.
    let at = || prop::sample::select(vec![0, 0, 31, 31, 1, 16, 30]);
    let local = (at(), at(), at()).prop_map(|(x, y, z)| LocalPos::new(x, y, z));
    let blocks = prop::collection::vec((local, any::<bool>()), 0..4);
    let step = prop_oneof![
        3 => (column(), 0..3_u8).prop_map(|(pos, version)| Step::Load(pos, version)),
        2 => column().prop_map(Step::Unload),
        4 => (section(), blocks).prop_map(|(pos, blocks)| Step::Blocks(pos, blocks)),
        1 => (section(), 0..16_u8).prop_map(|(pos, level)| Step::Light(pos, level)),
        4 => Just(Step::Frame),
        2 => Just(Step::Settle),
    ];
    prop::collection::vec(step, 0..60)
}

static CONTENT: LazyLock<Arc<Content>> = LazyLock::new(content);
static JOBS: LazyLock<Arc<JobPool>> = LazyLock::new(|| Arc::new(JobPool::new(3).unwrap()));

/// Floors at different heights, solid far below, so that there are uniform sections too.
fn floor(pos: ColumnPos, version: u8, stone: BlockState) -> Arc<Column> {
    let mut column = Column::empty(pos);
    let origin = pos.section(0).origin();
    let height = 40 + i32::from(version) * 9 + (pos.x * 5 + pos.z * 3).rem_euclid(7);
    for z in 0..32 {
        for x in 0..32 {
            for y in MIN_Y..height + (x * z) % 3 {
                column.set(BlockPos::new(origin.x + x, y, origin.z + z), stone);
            }
        }
    }
    for section in &mut column.sections {
        Arc::make_mut(section).compact();
    }
    Arc::new(column)
}

type Floors = HashMap<(ColumnPos, u8), Arc<Column>>;

static FLOORS: LazyLock<Floors> = LazyLock::new(|| {
    let stone = solid(&CONTENT);
    let versions = square(2).flat_map(|pos| (0..3).map(move |version| (pos, version)));
    versions
        .map(|(pos, version)| ((pos, version), floor(pos, version, stone)))
        .collect()
});

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]

    #[test]
    fn whatever_happens_the_screen_ends_up_right(steps in steps()) {
        let content = &*CONTENT;
        let stone = solid(content);
        let mut world = ClientWorld::new(Arc::clone(content), Arc::clone(&JOBS));
        let mut screen = Screen::default();
        for pos in square(2) {
            world.load(Arc::clone(&FLOORS[&(pos, 0)]));
        }
        for step in steps {
            match step {
                Step::Load(pos, version) => world.load(Arc::clone(&FLOORS[&(pos, version)])),
                Step::Unload(pos) => world.unload(pos, &mut screen),
                Step::Blocks(pos, blocks) => {
                    let state = |set| if set { stone } else { BlockState::AIR };
                    let blocks: Vec<_> =
                        blocks.into_iter().map(|(at, set)| (at, state(set))).collect();
                    world.set_blocks(pos, &blocks);
                    for (at, state) in blocks.iter().rev().take(1) {
                        let known = world.column(pos.column()).map(|_| *state);
                        prop_assert_eq!(world.block(pos.block(*at)), known);
                    }
                }
                Step::Light(pos, level) => {
                    let light = LightSection::uniform(Light::new(level, 0));
                    world.set_light(pos, Arc::new(light));
                }
                Step::Frame => {
                    world.finish_meshes(&mut screen);
                    world.start_meshes(&camera(EYE));
                }
                Step::Settle => settle(&mut world, &camera(EYE), &mut screen),
            }
        }
        settle(&mut world, &camera(EYE), &mut screen);
        check(&world, content, &screen);
        prop_assert_eq!(world.stats().failed, 0);
    }
}
