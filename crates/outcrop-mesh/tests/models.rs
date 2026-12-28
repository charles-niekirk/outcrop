//! Shapes that are not cubes: what is hidden, that fluids are closed all around, and how their
//! surface lies.

mod common;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use common::{MIDDLE, World, neighbour};
use glam::{DVec3, IVec3};
use outcrop_content::{BlockRegistry, Content, RenderLayer, Shape};
use outcrop_mesh::{
    ModelFields, ModelQuad, Neighbourhood, Scratch, SectionMesh, fluid_surface, layout,
    mesh_section, model_layout,
};
use outcrop_types::{BlockPos, BlockState, Direction};
use outcrop_world::Light;
use proptest::prelude::*;

const PACK: &str = r#"{
    "stone": (),
    "glass": (render: Translucent),
    "slab": (shape: Slab, properties: [Half]),
    "stairs": (shape: Stairs, properties: [Facing, Half, Corner]),
    "clear_slab": (shape: Slab, render: Translucent, properties: [Half]),
    "plant": (shape: Cross, render: Cutout, tint: Grass),
    "torch": (shape: Torch, render: Cutout, properties: [Mount], light_emission: 14),
    "water": (shape: Fluid, render: Translucent, tint: Water, properties: [Level]),
    "lava": (shape: Fluid, properties: [Level]),
}"#;

static CONTENT: LazyLock<Arc<Content>> = LazyLock::new(|| common::content_of(PACK));

fn registry() -> &'static BlockRegistry {
    &CONTENT.blocks
}

fn state(name: &str) -> BlockState {
    registry().state(name).unwrap()
}

fn mesh(around: &Neighbourhood) -> SectionMesh {
    let mut mesh = SectionMesh::default();
    mesh_section(around, registry(), &mut Scratch::default(), &mut mesh);
    mesh
}

/// Some blocks in open air, at their places in the middle section.
fn placed(blocks: &[([i32; 3], &str)]) -> World {
    let mut world = World::empty();
    for (at, name) in blocks {
        world.states[common::index(at.map(|c| c + MIDDLE))] = state(name);
    }
    world
}

fn fields(quads: &[ModelQuad]) -> Vec<ModelFields> {
    quads.iter().map(|q| q.fields()).collect()
}

/// How many quads look each way.
fn by_side(quads: &[ModelQuad]) -> [usize; 6] {
    let quads = fields(quads);
    Direction::ALL.map(|d| quads.iter().filter(|q| q.side == Some(d)).count())
}

/// Twice the area of a quad, by the right-hand rule.
fn normal(quad: &ModelFields) -> IVec3 {
    let [a, b, c, d] = quad.corners.map(|c| IVec3::from(c.at.map(i32::from)));
    (b - a).cross(c - a) + (c - a).cross(d - a)
}

#[test]
fn each_state_of_a_shape_fills_its_eighths() {
    for i in 0..registry().len() {
        let state = BlockState(i as u16);
        let props = registry().props(state);
        if !matches!(props.shape, Shape::Slab | Shape::Stairs) {
            continue;
        }
        let mut world = World::empty();
        world.states[common::index([40; 3])] = state;
        let mesh = mesh(&world.neighbourhood());
        let quads = [mesh.models, mesh.blended].concat();
        // The volume from the surface: closed, and turned outwards.
        let mut volume = 0;
        let mut sum = IVec3::ZERO;
        for quad in fields(&quads) {
            let normal = normal(&quad);
            let (x, y, z) = quad.side.unwrap().offset();
            assert_eq!(normal.signum(), IVec3::new(x, y, z), "{quad:?}");
            let on = IVec3::from(quad.corners[0].at.map(|c| i32::from(c) - 128));
            volume += on.dot(normal);
            sum += normal;
        }
        assert_eq!(sum, IVec3::ZERO);
        let eighths = props.octants().count_ones() as i32;
        assert_eq!(volume, 6 * 512 * eighths, "{}", registry().name(state));
    }
}

/// The server takes any state of a block that can be placed, wherever that is. So each has to be
/// drawn also in the corners of a section and with anything around it, such as a torch on a wall
/// of water.
#[test]
fn any_state_can_stand_anywhere() {
    let around = [
        "stone",
        "glass",
        "water",
        "slab[half=top]",
        "stairs",
        "torch",
    ];
    for state in (0..registry().len()).map(|i| BlockState(i as u16)) {
        let shape = registry().props(state).shape;
        if matches!(shape, Shape::Cube | Shape::None) {
            continue;
        }
        for (block, beside) in [[0; 3], [31; 3]]
            .into_iter()
            .zip([around; 2])
            .flat_map(|(block, around)| around.map(|name| (block, name)))
        {
            let mut world = World::empty();
            for side in Direction::ALL {
                let (x, y, z) = side.offset();
                let at = [block[0] + x, block[1] + y, block[2] + z];
                world.states[common::index(at.map(|c| c + MIDDLE))] = self::state(beside);
            }
            let alone = mesh(&world.neighbourhood());
            world.states[common::index(block.map(|c| c + MIDDLE))] = state;
            let mesh = mesh(&world.neighbourhood());
            let own = match shape {
                Shape::Cross => 2,
                Shape::Torch => 11,
                // These join with what is around them, which other tests check.
                _ => continue,
            };
            let name = registry().name(state);
            assert_eq!(mesh.blended, alone.blended, "{name} in {beside}");
            let inside = |quad: &ModelFields| {
                let within = |at: [u16; 3]| {
                    (0..3).all(|i| (0..=16).contains(&(i32::from(at[i]) - 16 * block[i])))
                };
                quad.corners.iter().all(|corner| within(corner.at))
            };
            let count = fields(&mesh.models).iter().filter(|q| inside(q)).count();
            assert!(count >= own, "{name} in {beside}: {count}");
            // It hides nothing of what is around it.
            assert_eq!(
                mesh.models.len(),
                alone.models.len() + own,
                "{name} in {beside}"
            );
        }
    }
}

#[test]
fn sides_that_touch_are_left_out() {
    let sides = |blocks: &[([i32; 3], &str)]| {
        let mesh = mesh(&placed(blocks).neighbourhood());
        [by_side(&mesh.models), by_side(&mesh.blended)]
    };
    let (a, east, above) = ([5; 3], [6, 5, 5], [5, 6, 5]);
    let none = [0; 6];
    assert_eq!(sides(&[(a, "slab")]), [[1; 6], none]);
    // Two of a height hide half of each other's side, which is all there is of it.
    let row = sides(&[(a, "slab"), (east, "slab")]);
    assert_eq!(row, [[2, 2, 2, 2, 1, 1], none]);
    // Of different heights, nothing.
    let steps = sides(&[(a, "slab"), (east, "slab[half=top]")]);
    assert_eq!(steps, [[2; 6], none]);
    // One on the other, and one on a cube.
    let stack = sides(&[(a, "slab[half=top]"), (above, "slab")]);
    assert_eq!(stack, [[1, 1, 2, 2, 2, 2], none]);
    assert_eq!(
        sides(&[(a, "stone"), (above, "slab")]),
        [[0, 1, 1, 1, 1, 1], none]
    );
    // The back of stairs is whole and hides that of the next ones, as does a cube.
    let back = [
        (a, "stairs[facing=east,half=bottom]"),
        (east, "stairs[facing=west,half=bottom]"),
    ];
    assert_eq!(sides(&back)[0][4..], [2, 2]);
    let wall = [(a, "stairs[facing=east,half=bottom]"), (east, "stone")];
    assert_eq!(sides(&wall)[0][4..], [2, 0]);
    // Glass can be seen through, but not between two of a kind.
    let glass = sides(&[(a, "clear_slab"), (east, "clear_slab")]);
    assert_eq!(glass, [none, [2, 2, 2, 2, 1, 1]]);
    assert_eq!(
        sides(&[(a, "clear_slab"), (east, "slab")])[1],
        [1, 1, 1, 1, 1, 0]
    );
    assert_eq!(sides(&[(a, "clear_slab"), (east, "slab")])[0], [1; 6]);
    // Plants and torches show all they have, wherever they are.
    let mesh = mesh(&placed(&[(a, "plant"), (east, "stone"), (above, "torch")]).neighbourhood());
    let quads = fields(&mesh.models);
    assert_eq!(quads.iter().filter(|q| q.double_sided).count(), 2);
    assert_eq!(quads.len(), 2 + 5 + 6);
    assert!(quads.iter().all(|q| q.cutout == q.double_sided));
}

/// Of any two that touch, in every state, just that is drawn where one is filled and the other is
/// not: none of what they hide from each other, and all of the rest.
#[test]
fn any_two_slabs_or_stairs_hide_what_they_share_and_no_more() {
    let is_solid = |s: &BlockState| {
        let props = registry().props(*s);
        matches!(props.shape, Shape::Slab | Shape::Stairs) && props.render == RenderLayer::Opaque
    };
    let all = (0..registry().len()).map(|i| BlockState(i as u16));
    let all: Vec<_> = all.filter(is_solid).collect();
    assert_eq!(all.len(), 2 + 2 * 4 * 5);
    for &one in &all {
        for towards in [Direction::Up, Direction::South, Direction::East] {
            // Each other one next to one of these, all in one section and none touching.
            let mut world = World::empty();
            let place = |i: usize| [i % 8 * 4, i / 64 * 4, i / 8 % 8 * 4].map(|c| c as i32 + 1);
            let (dx, dy, dz) = towards.offset();
            let mut filled = HashSet::new();
            for (i, &other) in all.iter().enumerate() {
                let [x, y, z] = place(i);
                for (at, state) in [([x, y, z], one), ([x + dx, y + dy, z + dz], other)] {
                    world.states[common::index(at.map(|c| c + MIDDLE))] = state;
                    let octants = registry().props(state).octants();
                    filled.extend((0..8).filter(|i| octants >> i & 1 == 1).map(|i| {
                        let [x, y, z] = at.map(|c| 2 * c);
                        [x + (i & 1), y + (i >> 2), z + (i >> 1 & 1)]
                    }));
                }
            }
            let mesh = mesh(&world.neighbourhood());
            let quads = fields(&mesh.models);
            for side in Direction::ALL {
                let (dx, dy, dz) = side.offset();
                let open = (filled.iter())
                    .filter(|[x, y, z]| !filled.contains(&[x + dx, y + dy, z + dz]))
                    .count() as i32;
                let drawn = quads.iter().filter(|quad| quad.side == Some(side));
                // Twice the area in sixteenths, of which an eighth's side has 8 by 8.
                let drawn: i32 = drawn.map(|quad| normal(quad).abs().element_sum()).sum();
                let name = registry().name(one);
                assert_eq!(drawn, 128 * open, "{side:?} of {name} next to {towards:?}");
            }
        }
    }
}

#[test]
fn plants_and_torches_have_the_light_of_their_block() {
    let mut world = placed(&[([5; 3], "plant"), ([8, 5, 5], "torch[mount=west]")]);
    world.lights[common::index([5 + MIDDLE; 3])] = Light::new(3, 4);
    world.lights[common::index([8 + MIDDLE, 5 + MIDDLE, 5 + MIDDLE])] = Light::new(1, 14);
    for quad in fields(&mesh(&world.neighbourhood()).models) {
        let light = if quad.double_sided {
            Light::new(3, 4)
        } else {
            Light::new(1, 14)
        };
        assert_eq!(quad.corners.map(|c| c.light), [light; 4]);
    }
}

/// The light in the block of a slab is none, as it stops light. Its top must not be black.
#[test]
fn slabs_are_as_bright_as_what_is_around_them() {
    let mut world = placed(&[([5; 3], "slab"), ([6, 5, 5], "stairs")]);
    for x in 5..7 {
        world.lights[common::index([x + MIDDLE, 5 + MIDDLE, 5 + MIDDLE])] = Light::DARK;
    }
    let mesh = mesh(&world.neighbourhood());
    for quad in fields(&mesh.models) {
        for corner in quad.corners {
            assert_eq!(corner.light, Light::FULL_SKY, "{quad:?}");
        }
    }
}

fn all_stairs() -> impl Iterator<Item = BlockState> {
    let all = (0..registry().len()).map(|i| BlockState(i as u16));
    all.filter(|&state| registry().props(state).shape == Shape::Stairs)
}

/// An inner corner has two whole sides that stand next to each other, straight stairs have one and
/// an outer corner has none. Only these take light from the ground: from both of its corners at
/// the foot of such a side, and from one at the end of it.
#[test]
fn the_ground_beside_stairs_is_darker_where_a_whole_side_stands() {
    let at = [5, 5, 5];
    let level = |side: &Direction| side.offset().1 == 0;
    let mut most = [0; 5];
    for side in Direction::ALL.into_iter().filter(level) {
        let (dx, _, dz) = side.offset();
        let ground = [at[0] + dx, at[1] - 1, at[2] + dz];
        let darkened = |beside: BlockState| {
            let mut world = placed(&[(ground, "stone")]);
            world.states[common::index(at.map(|c| c + MIDDLE))] = beside;
            let mesh = mesh(&world.neighbourhood());
            let tops = mesh.opaque[Direction::Up.index()].iter();
            let mut tops = tops.map(|quad| quad.fields().unwrap());
            let top = tops.find(|top| top.block.map(|c| c as i32) == ground);
            let top = top.unwrap();
            assert_eq!(top.light, [Light::FULL_SKY; 4]);
            top.ao.into_iter().filter(|&ao| ao < 3).count()
        };
        assert_eq!(darkened(BlockState::AIR), 0);
        assert_eq!(darkened(state("stone")), 2);
        for stairs in all_stairs() {
            let props = registry().props(stairs);
            let is_whole = |side: Direction| {
                let (dx, _, dz) = side.offset();
                let quarters = (0..8).filter(|i| {
                    let [x, z] = [i & 1, i >> 1 & 1].map(|c| 2 * c - 1);
                    x * dx + z * dz > 0 && props.octants() >> i & 1 == 1
                });
                quarters.count() == 4
            };
            let ends = Direction::ALL.into_iter().filter(level);
            let ends = ends.filter(|end| end.axis() != side.axis() && is_whole(*end));
            let should = if is_whole(side) { 2 } else { ends.count() };
            let name = registry().name(stairs);
            assert_eq!(darkened(stairs), should, "{side:?} of {name}");
            most[props.corner as usize] = should.max(most[props.corner as usize]);
        }
    }
    assert_eq!(most, [2, 0, 0, 2, 2]);
}

/// Neither of the sides that a corner has inside its own block, which is dark, is black.
#[test]
fn corners_are_as_bright_as_what_is_around_them() {
    for stairs in all_stairs() {
        let mut world = placed(&[]);
        let i = common::index([5 + MIDDLE; 3]);
        (world.states[i], world.lights[i]) = (stairs, Light::DARK);
        for quad in fields(&mesh(&world.neighbourhood()).models) {
            let light = quad.corners.map(|corner| corner.light);
            assert_eq!(light, [Light::FULL_SKY; 4], "{}", registry().name(stairs));
        }
    }
}

/// What the simple version finds of a fluid: for each side of each block its corners, by place.
/// Height and depth in sixteenths.
type Surface = HashMap<([i32; 3], Direction), [([i32; 3], u16); 4]>;

fn is(world: &World, p: [i32; 3], kind: BlockState) -> bool {
    let block = |s| registry().block_of(s);
    common::inside(p) && block(world.states[common::index(p)]) == block(kind)
}

fn simple_height(world: &World, state: BlockState, [x, y, z]: [i32; 3]) -> i32 {
    let mut height = 0;
    for p in [[x - 1, y, z - 1], [x, y, z - 1], [x - 1, y, z], [x, y, z]] {
        if is(world, p, state) {
            let level = registry().props(world.states[common::index(p)]).level;
            let covered = is(world, neighbour(p, Direction::Up), state);
            let own = [14, 12, 11, 9, 7, 5, 4, 2][usize::from(level)];
            height = height.max(if covered { 16 } else { own });
        }
    }
    height
}

fn simple_depth(world: &World, [x, y, z]: [i32; 3]) -> u16 {
    let fluid = |p| {
        common::inside(p) && registry().props(world.states[common::index(p)]).shape == Shape::Fluid
    };
    let columns = [[x - 1, z - 1], [x, z - 1], [x - 1, z], [x, z]];
    let depth = |[x, z]: [i32; 2]| (0..15).take_while(|d| fluid([x, y - d, z])).count() as u16;
    columns.map(depth).iter().sum::<u16>() * 4
}

fn simple_surface(world: &World) -> Surface {
    let mut surface = Surface::new();
    for p in common::positions().filter(|p| p.iter().all(|c| (32..64).contains(c))) {
        let state = world.states[common::index(p)];
        if registry().props(state).shape != Shape::Fluid {
            continue;
        }
        for side in Direction::ALL {
            let front = neighbour(p, side);
            let beside = registry().props(world.states[common::index(front)]);
            if is(world, front, state) {
                continue;
            }
            let axes = layout::AXES[side.index()].map(|axis| axis as usize);
            let corners = layout::CORNERS.map(|corner| {
                let mut end = [0; 3];
                end[side.axis() as usize] = i32::from(side.is_positive());
                end[axes[0]] = corner[0] as i32;
                end[axes[1]] = corner[1] as i32;
                let at = [p[0] + end[0], p[1], p[2] + end[2]];
                let height = if end[1] == 1 {
                    simple_height(world, state, at)
                } else {
                    0
                };
                let depth = if side == Direction::Up {
                    simple_depth(world, at)
                } else {
                    32
                };
                let place = [16 * at[0], 16 * p[1] + height, 16 * at[2]];
                (place.map(|c| c - 16 * MIDDLE), depth)
            });
            let full = corners
                .iter()
                .all(|(at, _)| at[1] == 16 * (p[1] - MIDDLE) + 16);
            let hidden = beside.render == RenderLayer::Opaque && beside.covers(side.opposite());
            if hidden && (side != Direction::Up || full) {
                continue;
            }
            surface.insert((p.map(|c| c - MIDDLE), side), corners);
        }
    }
    surface
}

/// Cuts the quads of a mesh into the sides of single blocks.
fn cut(quads: &[ModelFields]) -> Surface {
    let mut surface = Surface::new();
    for quad in quads.iter().filter(|q| q.fluid) {
        let side = quad.side.unwrap();
        let axes = layout::AXES[side.index()].map(|axis| axis as usize);
        // The corner with the lowest coordinates along both axes comes first or last.
        let at = |k: usize| quad.corners[k].at.map(i32::from);
        let low = axes.map(|a| (0..4).map(|k| at(k)[a]).min().unwrap());
        let first = (0..4).find(|&k| {
            let next = at((k + 1) % 4);
            let here = at(k);
            // The first is followed by one further along `u`, and preceded by one along `v`.
            here[axes[0]] == low[0]
                && (here[axes[1]] == low[1]
                    || side.axis() != outcrop_types::Axis::Y
                        && axes[1] == 1
                        && here[1] % 16 == 0
                        && next[1] % 16 == 0)
                && next[axes[0]] > here[axes[0]]
        });
        let corners: Vec<_> = (0..4)
            .map(|k| quad.corners[(first.unwrap_or(0) + k) % 4])
            .collect();
        if side != Direction::Up {
            // Never merged. The order does not matter here.
            let mut p = [0, 1, 2].map(|i| (0..4).map(|k| at(k)[i]).min().unwrap());
            if side.is_positive() {
                p[side.axis() as usize] -= 16;
            }
            let corners = std::array::from_fn(|k| (at(k), quad.corners[k].uv[0]));
            let old = surface.insert((p.map(|c| c.div_euclid(16)), side), corners);
            assert_eq!(old, None);
            continue;
        }
        let [a, b, c, d] = corners[..] else { panic!() };
        let (length, width) = (
            i32::from(b.at[2] - a.at[2]) / 16,
            i32::from(d.at[0] - a.at[0]) / 16,
        );
        let blend = |value: &dyn Fn(usize) -> i32, s: i32, t: i32| {
            let sum = value(0) * (length - s) * (width - t)
                + value(1) * s * (width - t)
                + value(2) * s * t
                + value(3) * (length - s) * t;
            assert_eq!(
                sum % (length * width),
                0,
                "a gradient was stretched: {quad:?}"
            );
            sum / (length * width)
        };
        let ends = [a, b, c, d];
        for (s, t) in (0..length).flat_map(|s| (0..width).map(move |t| (s, t))) {
            let corners = layout::CORNERS.map(|[ds, dt]| {
                let (s, t) = (s + ds as i32, t + dt as i32);
                let height = blend(&|k| ends[k].at[1].into(), s, t);
                let depth = blend(&|k| ends[k].uv[0].into(), s, t);
                let place = [
                    i32::from(a.at[0]) + 16 * t,
                    height,
                    i32::from(a.at[2]) + 16 * s,
                ];
                (place, depth as u16)
            });
            // Heights are above the bottom of the block, and never by more than one.
            let y = (corners.iter().map(|(at, _)| at[1]).min().unwrap() - 1).div_euclid(16);
            let block = [i32::from(a.at[0]) / 16 + t, y, i32::from(a.at[2]) / 16 + s];
            let old = surface.insert((block, side), corners);
            assert_eq!(old, None, "two surfaces overlap at {block:?}");
        }
    }
    surface
}

fn assert_like_the_simple_one(world: &World) -> SectionMesh {
    let mesh = mesh(&world.neighbourhood());
    let quads = fields(&[mesh.models.clone(), mesh.blended.clone()].concat());
    let (got, want) = (cut(&quads), simple_surface(world));
    let sorted = |corners: &[([i32; 3], u16); 4]| {
        let mut corners = *corners;
        corners.sort_unstable();
        corners
    };
    for (key, corners) in &want {
        let got = got.get(key).map(sorted);
        assert_eq!(got, Some(sorted(corners)), "{key:?}");
    }
    assert_eq!(got.len(), want.len());
    mesh
}

#[test]
fn a_lake_is_one_quad_and_can_be_seen_from_both_sides() {
    let world = World::new(|p| match p[1] {
        ..40 => state("stone"),
        40..50 => state("water"),
        _ => BlockState::AIR,
    });
    let mesh = assert_like_the_simple_one(&world);
    let [quad] = fields(&mesh.blended)[..] else {
        panic!("one quad, not {}", mesh.blended.len());
    };
    assert!(quad.double_sided && quad.fluid);
    assert_eq!(quad.side, Some(Direction::Up));
    assert_eq!(quad.corners.map(|c| c.at[1]), [16 * 17 + 14; 4]);
    assert_eq!(quad.corners.map(|c| c.uv[0]), [160; 4]);
    assert_eq!(quad.corners.map(|c| c.light), [Light::FULL_SKY; 4]);
}

#[test]
fn depth_is_found_across_sections_and_ends_somewhere() {
    // The surface is in the lowest layer of the section, and all below is water.
    let world = World::new(|p| {
        if p[1] <= 32 {
            state("water")
        } else {
            BlockState::AIR
        }
    });
    let mesh = assert_like_the_simple_one(&world);
    let depths = fields(&mesh.blended)[0].corners.map(|c| c.uv[0]);
    assert_eq!(depths, [model_layout::DEEPEST; 4]);
}

#[test]
fn water_under_a_ceiling_shows_only_a_gap() {
    let pool = |full: bool| {
        World::new(|p| match p[1] {
            40..45 => state("water"),
            45 if full => state("water"),
            _ => state("stone"),
        })
    };
    // Below the ceiling there is a gap of two sixteenths, in which it can be seen.
    assert_eq!(assert_like_the_simple_one(&pool(false)).blended.len(), 1);
    assert_eq!(assert_like_the_simple_one(&pool(true)).blended.len(), 1);
}

#[test]
fn glass_in_water_leaves_no_two_faces_in_one_place() {
    let world = World::new(|p| state(if p == [48; 3] { "glass" } else { "water" }));
    let mesh = mesh(&world.neighbourhood());
    let quads = fields(&mesh.blended);
    // The water has a side towards it, seen through the glass, and no back that would fight with
    // that of the glass.
    assert_eq!(quads.iter().filter(|q| !q.double_sided).count(), 5);
    assert_eq!(quads.iter().filter(|q| q.double_sided).count(), 1);
    assert_eq!(mesh.translucent.iter().map(Vec::len).sum::<usize>(), 6);
}

/// The unit faces of a fluid, checked for holes: each edge of one is an edge of another, the other
/// way round.
fn assert_closed(surface: &Surface) {
    let mut edges = HashMap::<_, i32>::new();
    for corners in surface.values() {
        for k in 0..4 {
            let (a, b) = (corners[k].0, corners[(k + 1) % 4].0);
            *edges.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
        }
    }
    for (edge, count) in edges {
        assert_eq!(count, 0, "a gap at {edge:?}");
    }
}

fn any_blocks(names: &'static [&'static str]) -> impl Strategy<Value = Vec<BlockState>> {
    let of_kind = |name: &&str| {
        let block = registry().block_of(registry().state(name).unwrap());
        let all = (0..registry().len()).map(|i| BlockState(i as u16));
        all.filter(|&s| registry().block_of(s) == block)
            .collect::<Vec<_>>()
    };
    let states: Vec<_> = names.iter().map(of_kind).collect();
    // First the kind, so that those with many states are no more frequent.
    let any = prop::sample::select(states).prop_flat_map(prop::sample::select);
    prop::collection::vec(any, 7 * 7 * 7)
}

/// A clump of blocks in the air, over an edge of the section or not.
fn clump(blocks: &[BlockState], corner: i32) -> World {
    let mut world = World::empty();
    for (i, &state) in blocks.iter().enumerate() {
        let i = i as i32;
        let p = [i % 7, i / 49, i / 7 % 7].map(|c| c + corner);
        world.states[common::index(p)] = state;
    }
    world
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// Any levels side by side and over one another, among all other shapes.
    #[test]
    fn fluids_match_the_simple_version(
        blocks in any_blocks(&["air", "water", "water", "lava", "stone", "slab", "stairs", "glass"]),
        corner in 28_i32..60,
    ) {
        assert_like_the_simple_one(&clump(&blocks, corner));
    }

    /// Between blocks of different levels there is no gap, without a face between them.
    #[test]
    fn fluids_are_closed(blocks in any_blocks(&["air", "water"])) {
        let world = clump(&blocks, 40);
        let mesh = assert_like_the_simple_one(&world);
        assert_closed(&simple_surface(&world));
        prop_assert!(mesh.models.is_empty());
    }

    /// The camera and the mesh agree about where the water ends.
    #[test]
    fn the_surface_at_a_point_is_that_of_the_mesh(
        blocks in any_blocks(&["air", "water", "water", "stone"]),
        at in prop::array::uniform3(0.0..7.0_f64),
    ) {
        let world = clump(&blocks, 40);
        let get = |p: BlockPos| {
            let p = [p.x, p.y, p.z];
            common::inside(p).then(|| world.states[common::index(p)])
        };
        let at = DVec3::from(at) + 40.0;
        let block = BlockPos::containing(at);
        let found = fluid_surface(registry(), at, 0.0, get);
        let water = is(&world, [block.x, block.y, block.z], state("water"));
        // Straight up to the top of the water that this is in.
        let mut top = [block.x, block.y, block.z];
        while water && is(&world, neighbour(top, Direction::Up), state("water")) {
            top = neighbour(top, Direction::Up);
        }
        let height = |x, z| {
            let height = simple_height(&world, state("water"), [top[0] + x, top[1], top[2] + z]);
            f64::from(top[1]) + f64::from(height) / 16.0
        };
        let (s, t) = (at.x.fract(), at.z.fract());
        let want = (height(0, 0) * (1.0 - s) + height(1, 0) * s) * (1.0 - t)
            + (height(0, 1) * (1.0 - s) + height(1, 1) * s) * t;
        match found {
            Some(found) => {
                prop_assert!(water);
                prop_assert!((found.height - want).abs() < 1e-9);
                prop_assert!(at.y <= found.height);
            }
            None => prop_assert!(!water || at.y > want),
        }
        // From just above it, by looking down a little.
        if water {
            let above = DVec3::new(at.x, want + 0.05, at.z);
            let near = fluid_surface(registry(), above, 0.1, get);
            prop_assert!(near.is_some_and(|near| (near.height - want).abs() < 1e-9));
        }
    }
}
