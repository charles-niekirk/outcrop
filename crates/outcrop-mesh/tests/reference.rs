//! The mesher's cubes against a simple mesher that makes one quad per face, and the cases worth
//! naming. For the other shapes see `models.rs`.

mod common;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use common::{MIDDLE, POS, World, neighbour};
use outcrop_content::{BlockRegistry, Content, RenderLayer, Shape, TextureId};
use outcrop_mesh::{Neighbourhood, Quad, QuadFields, Scratch, SectionMesh, layout, mesh_section};
use outcrop_types::{BlockState, Direction, MAX_Y, MIN_SECTION_Y, SECTION_VOLUME, SectionPos};
use outcrop_world::Light;
use proptest::prelude::*;

/// One block for each way a block can matter to the mesher.
const PACK: &str = r#"{
    "stone": (),
    "turf": (textures: ["block/turf", "block/stone", "block/side"], tint: Grass),
    "pillar": (properties: [Axis], textures: ["block/end", "block/end", "block/side"]),
    "leaves": (render: Cutout, tint: Foliage),
    // Looks like stone but for the layer it is drawn in.
    "grate": (render: Cutout, textures: ["block/stone"]),
    "pane": (render: Translucent, textures: ["block/stone"]),
    // Two states that are one block.
    "crystal": (render: Translucent, properties: [Axis]),
    "water": (shape: Fluid, render: Translucent, tint: Water),
    "lava": (shape: Fluid),
    // They hide nothing, but they darken what is next to a side they fill.
    "slab": (shape: Slab, properties: [Half]),
    "stairs": (shape: Stairs, properties: [Facing, Half, Corner]),
    // This one lets light through, and is like air.
    "clear_slab": (shape: Slab, render: Translucent),
}"#;

static CONTENT: LazyLock<Arc<Content>> = LazyLock::new(|| common::content_of(PACK));

fn registry() -> &'static BlockRegistry {
    &CONTENT.blocks
}

fn state(name: &str) -> BlockState {
    registry().state(name).unwrap()
}

fn mesh(around: &Neighbourhood, registry: &BlockRegistry) -> SectionMesh {
    let mut mesh = SectionMesh::default();
    mesh_section(around, registry, &mut Scratch::default(), &mut mesh);
    mesh
}

thread_local! {
    /// Never replaced, so that what one call leaves behind could reach the next.
    static REUSED: RefCell<(Scratch, SectionMesh)> = RefCell::default();
}

fn layers(mesh: &SectionMesh) -> [(RenderLayer, &[Vec<Quad>; 6]); 3] {
    [
        (RenderLayer::Opaque, &mesh.opaque),
        (RenderLayer::Cutout, &mesh.cutout),
        (RenderLayer::Translucent, &mesh.translucent),
    ]
}

/// One visible block face. Corners are those of the block, in the order of the layout.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Face {
    layer: RenderLayer,
    texture: TextureId,
    tint: u8,
    ao: [u32; 4],
    sky: [u32; 4],
    block: [u32; 4],
}

/// By direction and voxel.
type Faces = Vec<Option<Face>>;

fn face_index(face: Direction, [x, y, z]: [u32; 3]) -> usize {
    face.index() * SECTION_VOLUME + ((y * 32 + z) * 32 + x) as usize
}

/// What the naive mesher sees of one voxel.
#[derive(Clone, Copy)]
enum Voxel {
    Unknown,
    Known(BlockState, Light),
}

/// The slow way: every face on its own, by the textbook.
fn naive(registry: &BlockRegistry, voxel: impl Fn([i32; 3]) -> Voxel) -> Faces {
    let partial = |p| match voxel(p) {
        Voxel::Known(state, _) => {
            let props = registry.props(state);
            matches!(props.shape, Shape::Slab | Shape::Stairs)
                && props.render == RenderLayer::Opaque
        }
        Voxel::Unknown => false,
    };
    // Whether `p` is solid where its sides that look to `towards` meet.
    let solid = |p, towards: &[Direction]| match voxel(p) {
        Voxel::Unknown => true,
        Voxel::Known(state, _) if partial(p) => {
            towards.iter().any(|&d| registry.props(state).covers(d))
        }
        Voxel::Known(state, _) => registry.props(state).occludes,
    };
    // A slab is as bright as the brightest that it touches.
    let light_in =
        |p| match voxel(p) {
            Voxel::Known(_, light) if !partial(p) => light,
            _ => Direction::ALL.into_iter().fold(Light::DARK, |light, d| {
                match voxel(neighbour(p, d)) {
                    Voxel::Known(_, other) => Light::new(
                        light.sky().max(other.sky()),
                        light.block().max(other.block()),
                    ),
                    Voxel::Unknown => light,
                }
            }),
        };
    let mut faces = vec![None; 6 * SECTION_VOLUME];
    let middle = common::positions().filter(|p| p.iter().all(|c| (32..64).contains(c)));
    for p in middle {
        let Voxel::Known(state, _) = voxel(p) else {
            continue;
        };
        let props = registry.props(state);
        if props.shape != Shape::Cube {
            continue;
        }
        for direction in Direction::ALL {
            let front = neighbour(p, direction);
            let Voxel::Known(other, _) = voxel(front) else {
                continue;
            };
            let see_through = props.render == RenderLayer::Translucent;
            let same = registry.block_of(state) == registry.block_of(other);
            if registry.props(other).occludes || (see_through && same) {
                continue;
            }

            let axes = layout::AXES[direction.index()].map(|axis| axis as usize);
            let corners = layout::CORNERS.map(|corner| {
                let beside = |towards_u: bool, towards_v: bool| {
                    let mut q = front;
                    for (i, towards) in [towards_u, towards_v].into_iter().enumerate() {
                        if towards {
                            q[axes[i]] += if corner[i] == 1 { 1 } else { -1 };
                        }
                    }
                    q
                };
                let sides = [beside(true, false), beside(false, true)];
                let diagonal = beside(true, true);
                // The sides of the voxel in front that meet at the corner. One further along an
                // axis touches it with the opposite side.
                let touched = [0, 1].map(|i| {
                    let axis = layout::AXES[direction.index()][i];
                    let mut found = Direction::ALL.into_iter().filter(|d| d.axis() == axis);
                    found.find(|d| d.is_positive() == (corner[i] == 1)).unwrap()
                });
                let [u, v] = touched;
                let m = solid(front, &touched);
                let a = solid(sides[0], &[u.opposite(), v]);
                let b = solid(sides[1], &[u, v.opposite()]);
                let blocked = sides.iter().all(|&p| solid(p, &[]) && !partial(p));
                let c = blocked || solid(diagonal, &[u.opposite(), v.opposite()]);
                let open = [(front, !m), (sides[0], !a), (sides[1], !b), (diagonal, !c)];
                let open = open.into_iter().filter(|(_, open)| *open);
                let mut lights: Vec<_> = open.map(|(q, _)| light_in(q)).collect();
                if lights.is_empty() {
                    lights.push(Light::DARK);
                }
                let ao = lights.len() as u32 - 1;
                let mean = |channel: fn(Light) -> u8| {
                    let sum: f64 = lights.iter().map(|&l| f64::from(channel(l))).sum();
                    (sum / lights.len() as f64).round() as u32
                };
                [ao, mean(Light::sky), mean(Light::block)]
            });
            faces[face_index(direction, p.map(|c| (c - MIDDLE) as u32))] = Some(Face {
                layer: props.render,
                texture: props.textures[direction.index()],
                tint: props.tint as u8,
                ao: corners.map(|c| c[0]),
                sky: corners.map(|c| c[1]),
                block: corners.map(|c| c[2]),
            });
        }
    }
    faces
}

/// Cuts the quads into single faces, blending their corners as the GPU would.
fn rasterise(mesh: &SectionMesh) -> Faces {
    let mut faces = vec![None; 6 * SECTION_VOLUME];
    for (layer, quads) in layers(mesh) {
        for (direction, quads) in Direction::ALL.into_iter().zip(quads) {
            for quad in quads {
                let f = quad.fields().unwrap();
                assert_eq!(f.face, direction);
                // Nothing but the fields: the flip is right and the spare bits are zero.
                assert_eq!(Quad::new(&f), *quad);
                let [u, v] = layout::AXES[direction.index()].map(|axis| axis as usize);
                let (w, h) = (f.width, f.height);
                assert!(f.block[u] + w <= 32 && f.block[v] + h <= 32, "{f:?}");
                for (i, j) in (0..h).flat_map(|j| (0..w).map(move |i| (i, j))) {
                    let blend = |corners: [u32; 4]| {
                        layout::CORNERS.map(|[du, dv]| {
                            let (s, t) = (i + du, j + dv);
                            let sum = corners[0] * (w - s) * (h - t)
                                + corners[1] * s * (h - t)
                                + corners[2] * s * t
                                + corners[3] * (w - s) * t;
                            assert_eq!(sum % (w * h), 0, "a gradient was stretched: {f:?}");
                            sum / (w * h)
                        })
                    };
                    let mut block = f.block;
                    block[u] += i;
                    block[v] += j;
                    let face = Face {
                        layer,
                        texture: f.texture,
                        tint: f.tint,
                        ao: blend(f.ao.map(u32::from)),
                        sky: blend(f.light.map(|l| l.sky().into())),
                        block: blend(f.light.map(|l| l.block().into())),
                    };
                    let old = faces[face_index(direction, block)].replace(face);
                    assert_eq!(old, None, "two quads overlap at {block:?} {direction:?}");
                }
            }
        }
    }
    faces
}

/// Fails if two quads of the same looks lie side by side and could have been one.
fn assert_merged(mesh: &SectionMesh) {
    for (_, quads) in layers(mesh) {
        for quads in quads {
            let quads: Vec<QuadFields> = quads.iter().map(|q| q.fields().unwrap()).collect();
            let by_block: HashMap<_, _> = quads.iter().map(|q| (q.block, q)).collect();
            for quad in &quads {
                let [u, v] = layout::AXES[quad.face.index()].map(|axis| axis as usize);
                for (axis, length) in [(u, quad.width), (v, quad.height)] {
                    let mut block = quad.block;
                    block[axis] += length;
                    let Some(&&next) = by_block.get(&block) else {
                        continue;
                    };
                    let mut joined = QuadFields {
                        block: quad.block,
                        ..next
                    };
                    if axis == u {
                        joined.width = quad.width;
                    } else {
                        joined.height = quad.height;
                    }
                    assert_ne!(joined, *quad, "could merge with the quad at {block:?}");
                }
            }
        }
    }
}

fn assert_same(got: &Faces, want: &Faces) {
    for (i, (got, want)) in got.iter().zip(want).enumerate() {
        let face = Direction::ALL[i / SECTION_VOLUME];
        let voxel = i % SECTION_VOLUME;
        let (x, y, z) = (voxel % 32, voxel / 1024, voxel / 32 % 32);
        assert_eq!(
            got, want,
            "left: mesh, right: naive, {face:?} of {x} {y} {z}"
        );
    }
}

/// Meshes the middle of `world`, checks it against the naive mesher and returns it.
fn check(
    world: &World,
    registry: &BlockRegistry,
    pos: SectionPos,
    known: &[bool; 27],
) -> SectionMesh {
    let is_known = |[x, y, z]: [usize; 3]| known[y * 9 + z * 3 + x];
    let around = world.around(pos, is_known);
    let mesh = mesh(&around, registry);
    REUSED.with_borrow_mut(|(scratch, reused)| {
        mesh_section(&around, registry, scratch, reused);
        assert!(*reused == mesh, "an earlier call changed the mesh");
    });
    let faces = naive(registry, |p| {
        let place = p.map(|c| (c / 32) as usize);
        let y = pos.origin().y + p[1] - MIDDLE;
        if is_known(place) {
            Voxel::Known(
                world.states[common::index(p)],
                world.lights[common::index(p)],
            )
        } else if y >= MAX_Y {
            Voxel::Known(BlockState::AIR, Light::FULL_SKY)
        } else {
            Voxel::Unknown
        }
    });
    assert_same(&rasterise(&mesh), &faces);
    assert_merged(&mesh);
    mesh
}

fn check_all_known(world: &World) -> SectionMesh {
    check(world, registry(), POS, &[true; 27])
}

fn in_middle(p: [i32; 3]) -> bool {
    p.iter().all(|c| (32..64).contains(c))
}

/// The middle section full of one block, with another all around.
fn filled(inner: &str, outer: BlockState) -> World {
    let inner = state(inner);
    World::new(|p| if in_middle(p) { inner } else { outer })
}

fn counts(quads: &[Vec<Quad>; 6]) -> [usize; 6] {
    std::array::from_fn(|i| quads[i].len())
}

#[test]
fn a_solid_section_in_air_is_six_quads() {
    let mesh = check_all_known(&filled("stone", BlockState::AIR));
    assert_eq!(counts(&mesh.opaque), [1; 6]);
    assert_eq!(mesh.quad_count(), 6);
}

#[test]
fn a_hidden_section_is_empty() {
    let world = World::new(|_| state("stone"));
    assert!(check_all_known(&world).is_empty());
    // Nothing is known about the surroundings.
    let mut known = [false; 27];
    known[13] = true;
    assert!(check(&world, registry(), POS, &known).is_empty());
}

#[test]
fn only_the_sky_side_of_the_world_is_open() {
    let world = World::new(|_| state("stone"));
    let mut known = [false; 27];
    known[13] = true;
    // First, so that the top is meshed with memory that a buried section has used.
    let bottom = SectionPos::new(0, MIN_SECTION_Y, 0);
    assert!(check(&world, registry(), bottom, &known).is_empty());

    let top = SectionPos::new(0, MIN_SECTION_Y + 15, 0);
    let mesh = check(&world, registry(), top, &known);
    assert_eq!(counts(&mesh.opaque), [0, 1, 0, 0, 0, 0]);
    let quad = mesh.opaque[Direction::Up.index()][0].fields().unwrap();
    assert_eq!((quad.width, quad.height), (32, 32));
    assert_eq!(quad.light, [Light::FULL_SKY; 4]);
}

#[test]
fn an_unknown_section_has_no_mesh() {
    // An old mesh must go.
    let mut mesh = mesh(
        &filled("stone", BlockState::AIR).neighbourhood(),
        registry(),
    );
    let nothing = Neighbourhood::gather(POS, |_| None);
    mesh_section(&nothing, registry(), &mut Scratch::default(), &mut mesh);
    assert!(mesh.is_empty());
}

/// Also checks that every kind of block lands in its layer.
#[test]
fn blocks_of_one_kind_join_if_they_are_see_through() {
    // Alone, then in the middle of more of the same.
    for (name, layer, inside) in [
        ("crystal", RenderLayer::Translucent, 0),
        ("pane", RenderLayer::Translucent, 0),
        ("leaves", RenderLayer::Cutout, 6 * 32),
    ] {
        for (outer, faces) in [(BlockState::AIR, 6), (state(name), 0)] {
            let mesh = check_all_known(&filled(name, outer));
            for (other, quads) in layers(&mesh) {
                let slices = if faces == 0 { inside } else { inside.max(6) };
                let want = if other == layer { slices } else { 0 };
                let got: usize = counts(quads).iter().sum();
                assert_eq!(got, want, "{name} in {outer:?}, {other:?}");
            }
        }
    }
    // Between two kinds, both faces stay.
    let world = World::new(|p| state(if p[0] < 48 { "crystal" } else { "pane" }));
    let mesh = check_all_known(&world);
    assert_eq!(counts(&mesh.translucent), [0, 0, 0, 0, 1, 1]);
    // Water hides nothing of what is under it.
    let mesh = check_all_known(&filled("pane", state("water")));
    assert_eq!(counts(&mesh.translucent), [1; 6]);
    // Two states of one block join.
    let world = World::new(|p| {
        let axis = ["x", "y", "z"][(p[0] + p[1] + p[2]) as usize % 3];
        state(&format!("crystal[axis={axis}]"))
    });
    assert!(check_all_known(&world).is_empty());
}

#[test]
fn other_shapes_hide_no_faces_of_cubes() {
    for name in ["slab", "stairs", "clear_slab", "water", "lava"] {
        let mesh = check_all_known(&filled("stone", state(name)));
        assert_eq!(counts(&mesh.opaque), [1; 6], "{name}");
        assert!(mesh.models.is_empty() && mesh.blended.is_empty());
    }
}

/// A floor, and on it a slab or a flight of stairs: dark only along sides that are filled.
#[test]
fn a_slab_darkens_the_floor_where_its_side_is_whole() {
    let darkened = |name: &str| {
        let shape = state(name);
        let world = World::new(|p| match p {
            [_, ..48, _] => state("stone"),
            [48, 48, 48] => shape,
            _ => BlockState::AIR,
        });
        let up = &check_all_known(&world).opaque[Direction::Up.index()];
        let dark = up.iter().map(|q| q.fields().unwrap());
        dark.filter(|q| q.ao != [3; 4])
            .map(|q| q.width * q.height)
            .sum::<u32>()
    };
    assert_eq!(darkened("stone"), 8);
    assert_eq!(darkened("slab[half=bottom]"), 0);
    assert_eq!(darkened("slab[half=top]"), 0);
    // Three beside it, those before and behind towards that side, and the one under it.
    assert_eq!(darkened("stairs[facing=east,half=bottom]"), 6);
}

/// A floor in the lower half, and one block in the neighbour across an edge or corner.
#[test]
fn neighbours_across_edges_and_corners_darken() {
    let stone = state("stone");
    for (block, darkened) in [([31, 48, 31], 1), ([31, 48, 40], 3), ([64, 48, 64], 1)] {
        let world = World::new(|p| {
            if p[1] < 48 || p == block {
                stone
            } else {
                BlockState::AIR
            }
        });
        let up = &check_all_known(&world).opaque[Direction::Up.index()];
        let dark = up.iter().map(|q| q.fields().unwrap());
        let dark: u32 = dark
            .filter(|q| q.ao != [3; 4])
            .map(|q| q.width * q.height)
            .sum();
        assert_eq!(dark, darkened, "{block:?}");
    }
}

/// Every face of a block that sticks out, seen by position rather than by the mesher's axes.
#[test]
fn a_single_block_has_its_faces_in_place() {
    let at = [40, 50, 60];
    let world = World::new(|p| {
        if p == at {
            state("turf")
        } else {
            BlockState::AIR
        }
    });
    let mesh = check_all_known(&world);
    let textures = CONTENT.textures();
    for face in Direction::ALL {
        let [quad] = mesh.opaque[face.index()][..] else {
            panic!("one quad for {face:?}");
        };
        let quad = quad.fields().unwrap();
        assert_eq!(quad.block, [8, 18, 28]);
        assert_eq!((quad.width, quad.height), (1, 1));
        let texture = match face {
            Direction::Up => "block/turf",
            Direction::Down => "block/stone",
            _ => "block/side",
        };
        assert_eq!(textures[quad.texture.index()], texture);
        assert_eq!(quad.tint, 1);
    }
}

#[test]
fn landscapes_match_the_naive_mesher() {
    let content = common::base_content();
    let registry = &content.blocks;
    std::thread::scope(|scope| {
        for world in [
            common::wooded_hills(registry, 3),
            common::caves(registry, 3),
            common::sea(registry, 3),
            common::checkerboard(registry),
        ] {
            scope.spawn(move || check(&world, registry, POS, &[true; 27]));
        }
    });
}

type Box3 = ([i32; 3], [i32; 3]);

/// Mostly near the middle section, where it matters.
fn boxes<T: std::fmt::Debug>(
    value: impl Strategy<Value = T>,
    count: usize,
) -> impl Strategy<Value = Vec<(Box3, T)>> {
    let corner = prop::array::uniform3(10..70_i32);
    let size = prop_oneof![
        prop::array::uniform3(1..4_i32),
        prop::array::uniform3(1..40_i32),
    ];
    prop::collection::vec(((corner, size), value), 0..count)
}

fn paint<T: Copy>(voxels: &mut [T], boxes: &[(Box3, T)]) {
    for ((corner, size), value) in boxes {
        for y in corner[1]..(corner[1] + size[1]).min(96) {
            for z in corner[2]..(corner[2] + size[2]).min(96) {
                for x in corner[0]..(corner[0] + size[0]).min(96) {
                    voxels[common::index([x, y, z])] = *value;
                }
            }
        }
    }
}

fn any_state() -> impl Strategy<Value = BlockState> {
    // One past the end: damaged data, which reads as air.
    let all = (0..=registry().len() as u16).map(BlockState);
    let mut blocks: Vec<Vec<_>> = Vec::new();
    for state in all {
        let block = |state| registry().block_of(state);
        match blocks.last_mut() {
            Some(states) if block(states[0]) == block(state) => states.push(state),
            _ => blocks.push(vec![state]),
        }
    }
    // First the block, or most would be the one with the most states.
    prop::sample::select(blocks).prop_flat_map(prop::sample::select)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Any blocks in any light, with some of the neighbours missing, at the top, in the middle and
    /// at the bottom of the world.
    #[test]
    fn matches_the_naive_mesher(
        fill in any_state(),
        blocks in boxes(any_state(), 60),
        light: u8,
        lights in boxes(any::<u8>().prop_map(Light), 30),
        noise in prop::option::weighted(0.3, 1_u64..),
        mut known in prop::collection::vec(prop::bool::weighted(0.8), 27),
        section_y in prop::sample::select(vec![MIN_SECTION_Y, 0, MIN_SECTION_Y + 15]),
    ) {
        let mut world = World::new(|_| fill);
        world.lights.fill(Light(light));
        if let Some(mut random) = noise {
            // One voxel in eight, so that some faces still merge.
            for (state, light) in world.states.iter_mut().zip(&mut world.lights) {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                if random & 7 == 0 {
                    *state = BlockState((random >> 8) as u16 % registry().len() as u16);
                    *light = Light((random >> 32) as u8);
                }
            }
        }
        paint(&mut world.states, &blocks);
        paint(&mut world.lights, &lights);
        known[13] = true;
        let known = known.try_into().unwrap();
        check(&world, registry(), SectionPos::new(5, section_y, -9), &known);
    }
}
