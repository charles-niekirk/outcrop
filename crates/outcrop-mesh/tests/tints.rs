//! The colours of biomes, against the mean of 5×5 worked out for every block on its own.

mod common;

use std::sync::Arc;

use common::{MIDDLE, World};
use outcrop_content::{Content, DEFAULT_TINTS, Tint};
use outcrop_mesh::{Neighbourhood, Scratch, SectionMesh, layout, mesh_section};
use outcrop_types::{BiomeId, BlockState, COLUMN_AREA};

/// A biome for each block column of a [`World`].
type Map = dyn Fn(i32, i32) -> BiomeId;

fn biomes_of(map: &Map, column: usize) -> Arc<[BiomeId]> {
    let [cx, cz] = [column % 3, column / 3].map(|c| 32 * c as i32);
    let ids = (0..COLUMN_AREA as i32).map(|i| map(cx + i % 32, cz + i / 32));
    ids.collect()
}

fn with_biomes(around: Neighbourhood, map: &Map, content: &Content) -> Neighbourhood {
    let ids = std::array::from_fn(|i| biomes_of(map, i));
    around.with_biomes(ids, Arc::clone(content.biomes.tints()))
}

/// The slow way: the number for a place in the world.
fn expected(content: &Content, map: &Map, tint: Tint, x: i32, z: i32) -> u8 {
    let tints = content.biomes.tints();
    let mut sum = [0; 3];
    for (dx, dz) in (-2..=2).flat_map(|dx| (-2..=2).map(move |dz| (dx, dz))) {
        let colour = tints.colour(tint, map(x + dx, z + dz));
        sum = std::array::from_fn(|c| sum[c] + u32::from(colour[c]));
    }
    match tint {
        Tint::None | Tint::Lava => tint as u8,
        _ => tints.blended(sum, 25),
    }
}

/// Checks every quad against what each block column that it covers should have. Returns how many
/// different tints there are.
fn check(content: &Content, mesh: &SectionMesh, world: &World, map: &Map) -> usize {
    let blocks = &content.blocks;
    let mut seen = std::collections::BTreeSet::new();
    let mut see = |block: [i32; 3], tint: u8| {
        let state = world.states[common::index(block.map(|c| c + MIDDLE))];
        let [x, _, z] = block.map(|c| c + MIDDLE);
        let own = blocks.props(state).tint;
        assert_eq!(tint, expected(content, map, own, x, z), "{block:?} {own:?}");
        seen.insert(tint);
    };
    for quad in [&mesh.opaque, &mesh.cutout, &mesh.translucent]
        .into_iter()
        .flatten()
        .flatten()
    {
        let fields = quad.fields().expect("a valid quad");
        let [u, v] = layout::AXES[fields.face.index()].map(|axis| axis as usize);
        for i in 0..fields.width {
            for j in 0..fields.height {
                let mut block = fields.block.map(|c| c as i32);
                block[u] += i as i32;
                block[v] += j as i32;
                see(block, fields.tint);
            }
        }
    }
    for quad in mesh.models.iter().chain(&mesh.blended) {
        let fields = quad.fields();
        let ends = fields.corners.map(|corner| corner.at);
        let side = fields.side;
        // The blocks behind a side, and the one that a plane without a side goes through.
        let range = |axis: usize| {
            let low = ends.iter().map(|at| at[axis]).min().unwrap_or(0);
            let high = ends.iter().map(|at| at[axis]).max().unwrap_or(0);
            let outer = side.is_some_and(|d| d.axis() as usize == axis && d.is_positive());
            let first = if outer { (high - 1) / 16 } else { low / 16 };
            first..=first.max(high.saturating_sub(1) / 16)
        };
        for x in range(0) {
            for z in range(2) {
                let y = *range(1).start();
                see([x, y, z].map(i32::from), fields.tint);
            }
        }
    }
    seen.len()
}

fn mesh(around: &Neighbourhood, content: &Content) -> SectionMesh {
    let mut mesh = SectionMesh::default();
    mesh_section(around, &content.blocks, &mut Scratch::default(), &mut mesh);
    mesh
}

/// Turf with plants on one side, and a lake with leaves over it on the other.
fn meadow(content: &Content) -> World {
    let state = |name| content.blocks.state(name).unwrap();
    let (turf, water, leaves) = (state("grass_block"), state("water"), state("leaves"));
    let plant = (0..content.blocks.len())
        .map(|i| BlockState(i as u16))
        .find(|&s| {
            let props = content.blocks.props(s);
            props.shape == outcrop_content::Shape::Cross && props.tint == Tint::Grass
        })
        .expect("a plant that is tinted");
    World::new(|[x, y, z]| match y - MIDDLE {
        ..4 => turf,
        4..8 if x > 45 => water,
        4 if (x + z) % 3 == 0 => plant,
        12 if z % 7 > 2 => leaves,
        _ => BlockState::AIR,
    })
}

/// Nothing but the map decides, so two sections agree at their border: one lies along it here.
///
/// Stripes, a checkerboard and single specks, with ids that no pack has among them.
fn maps() -> [Box<Map>; 4] {
    [
        Box::new(|x, z| BiomeId(((x + z / 3) / 11 % 6) as u8)),
        Box::new(|x, z| BiomeId(((x / 4 + z / 4) % 5) as u8)),
        Box::new(|x, z| match (x * 7 + z * 13) % 31 {
            0 => BiomeId(1),
            1 => BiomeId::UNKNOWN,
            _ => BiomeId(4),
        }),
        Box::new(|x, _| BiomeId(if x < 34 { 0 } else { 3 })),
    ]
}

#[test]
fn every_block_has_the_mean_colour_of_the_biomes_around_it() {
    let content = common::base_content();
    let world = meadow(&content);
    let mut reused = (Scratch::default(), SectionMesh::default());
    for map in maps() {
        let around = with_biomes(world.neighbourhood(), &*map, &content);
        let fresh = mesh(&around, &content);
        assert!(check(&content, &fresh, &world, &*map) > 4);
        // Nothing stays from the maps before.
        let (scratch, mesh) = &mut reused;
        mesh_section(&around, &content.blocks, scratch, mesh);
        assert_eq!(*mesh, fresh);
    }
}

/// In one biome all over, the colours are its own, and surfaces merge as they do without any.
#[test]
fn one_biome_changes_only_the_colours() {
    let content = common::base_content();
    let world = meadow(&content);
    let plain = mesh(&world.neighbourhood(), &content);
    assert_eq!(check(&content, &plain, &world, &|_, _| BiomeId::UNKNOWN), 3);
    let tints = content.biomes.tints();
    for (i, props) in (0..).zip(content.biomes.iter()) {
        let map = move |_: i32, _: i32| BiomeId(i);
        let around = with_biomes(world.neighbourhood(), &map, &content);
        let mesh = mesh(&around, &content);
        assert_eq!(mesh.quad_count(), plain.quad_count());
        check(&content, &mesh, &world, &map);
        let shown = |tint| tints.palette()[usize::from(tints.number(tint, BiomeId(i)))];
        assert_eq!(shown(Tint::Grass), props.colours.grass);
        assert_eq!(shown(Tint::Water), props.colours.water);
    }
    assert_eq!(tints.palette()[..DEFAULT_TINTS.len()], DEFAULT_TINTS);
}
