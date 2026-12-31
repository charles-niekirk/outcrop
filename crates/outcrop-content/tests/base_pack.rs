//! The shipped pack in `assets/base`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use outcrop_content::{
    Behaviour, Content, DEFAULT_TINTS, Fluid, Hardens, RenderLayer, Shape, Spreads, TextureId, Tint,
};
use outcrop_types::{BiomeId, BlockId, BlockState, Direction, ItemId};

fn base() -> Arc<Content> {
    let pack = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/base"));
    Content::load(&[pack]).expect("the base pack loads")
}

const BLOCKS: [&str; 65] = [
    "air",
    "stone",
    "cobble",
    "dirt",
    "grass_block",
    "sand",
    "sandstone",
    "gravel",
    "clay",
    "bedrock",
    "ice",
    "snow_block",
    "water",
    "lava",
    "coal_ore",
    "iron_ore",
    "unknown",
    "log",
    "leaves",
    "planks",
    "planks_slab",
    "planks_stairs",
    "pine_log",
    "pine_leaves",
    "pine_planks",
    "pine_planks_slab",
    "pine_planks_stairs",
    "cobble_slab",
    "cobble_stairs",
    "mossy_cobble",
    "stone_bricks",
    "bricks",
    "bricks_slab",
    "bricks_stairs",
    "sandstone_slab",
    "sandstone_stairs",
    "glass",
    "basalt_glass",
    "torch",
    "emberstone",
    "workbench",
    "furnace",
    "chest",
    "coal_block",
    "iron_block",
    "copper_block",
    "gold_block",
    "starstone_block",
    "wool",
    "red_wool",
    "yellow_wool",
    "green_wool",
    "blue_wool",
    "black_wool",
    "grass_tuft",
    "fern",
    "dead_bush",
    "emberbell",
    "skyflax",
    "moonpetal",
    "berry_bush",
    "cactus",
    "copper_ore",
    "gold_ore",
    "starstone_ore",
];

fn textures_of<'a>(content: &'a Content, state: &str) -> [&'a str; 6] {
    let state = content.blocks.state(state).expect(state);
    content
        .blocks
        .props(state)
        .textures
        .map(|id| content.textures()[id.index()].as_str())
}

#[test]
fn holds_the_first_blocks() {
    let content = base();
    for name in BLOCKS {
        assert!(content.blocks.state(name).is_some(), "{name}");
    }
    // 48 blocks of one state, two logs of 3, five slabs of 2, five stairs of 40, 5 of the torch,
    // 8 of the furnace, 4 of the chest and 8 levels each of water and lava.
    assert_eq!(
        content.blocks.len(),
        48 + 2 * 3 + 5 * 2 + 5 * 40 + 5 + 8 + 4 + 2 * 8
    );
    assert_eq!(content.blocks.state("air"), Some(BlockState::AIR));
}

#[test]
fn blocks_are_numbered_by_name_after_air() {
    let content = base();
    let mut sorted = BLOCKS[1..].to_vec();
    sorted.sort_unstable();
    let states: Vec<_> = sorted
        .iter()
        .map(|name| content.blocks.state(name).unwrap())
        .collect();
    assert!(states.is_sorted());
    for (i, &state) in states.iter().enumerate() {
        let id = BlockId(i as u16 + 1);
        assert_eq!(content.blocks.block_of(state), id);
        assert_eq!(content.blocks.default_state(id), state);
    }
}

#[test]
fn two_loads_are_identical() {
    let (a, b) = (base(), base());
    assert_eq!(a.textures(), b.textures());
    assert_eq!(a.blocks.len(), b.blocks.len());
    for i in 0..a.blocks.len() {
        let state = BlockState(i as u16);
        assert_eq!(a.blocks.name(state), b.blocks.name(state));
        assert_eq!(a.blocks.props(state), b.blocks.props(state));
    }
    assert_eq!(a.items.len(), b.items.len());
    for i in 0..a.items.len() {
        let item = ItemId(i as u16);
        assert_eq!(a.items.name(item), b.items.name(item));
        assert_eq!(a.items.get(item), b.items.get(item));
    }
}

#[test]
fn every_state_round_trips_through_its_name() {
    let content = base();
    for i in 0..content.blocks.len() {
        let state = BlockState(i as u16);
        let name = content.blocks.name(state);
        assert_eq!(content.blocks.state(&name), Some(state), "{name}");
    }
}

#[test]
fn state_strings() {
    let blocks = &base().blocks;
    let log = blocks.state("log").unwrap();
    assert_eq!(blocks.name(log), "log[axis=y]");
    assert_eq!(blocks.state("log[axis=y]"), Some(log));
    let across = blocks.state("log[axis=x]").unwrap();
    assert_ne!(across, log);
    assert_eq!(blocks.block_of(across), blocks.block_of(log));
    assert_eq!(blocks.name(blocks.state("stone").unwrap()), "stone");
    for wrong in [
        "",
        "Stone",
        "nothing",
        "stone[axis=x]",
        "stone[]",
        "log[",
        "log[]",
        "log[axis]",
        "log[axis=w]",
        "log[facing=x]",
        "log[axis=x]y",
        "log[axis=x,axis=x]",
        "log[axis=x,]",
    ] {
        assert_eq!(blocks.state(wrong), None, "{wrong}");
    }
}

#[test]
fn foreign_ids_read_as_air() {
    let content = base();
    let blocks = &content.blocks;
    for state in [BlockState(blocks.len() as u16), BlockState(u16::MAX)] {
        assert_eq!(blocks.props(state), blocks.props(BlockState::AIR));
        assert_eq!(blocks.block_of(state), BlockId::AIR);
        assert_eq!(blocks.name(state), "air");
    }
    assert_eq!(blocks.default_state(BlockId(u16::MAX)), BlockState::AIR);
    assert_eq!(content.items.get(ItemId(u16::MAX)), None);
    assert_eq!(content.items.name(ItemId(u16::MAX)), None);
}

#[test]
fn properties() {
    let content = base();
    let props = |name: &str| *content.blocks.props(content.blocks.state(name).unwrap());

    let air = props("air");
    assert_eq!(air.shape, Shape::None);
    assert!(!air.occludes && !air.collision && air.replaceable);
    assert_eq!(air.light_filter, 0);

    let stone = props("stone");
    assert_eq!(stone.shape, Shape::Cube);
    assert!(stone.occludes && stone.collision && !stone.replaceable);
    assert_eq!(stone.light_filter, 15);

    let water = props("water");
    assert_eq!(water.shape, Shape::Fluid);
    assert_eq!(water.render, RenderLayer::Translucent);
    assert_eq!(water.tint, Tint::Water);
    assert!(!water.occludes && !water.collision && water.replaceable);
    assert_eq!(water.light_filter, 1);

    let leaves = props("leaves");
    assert_eq!(leaves.render, RenderLayer::Cutout);
    assert_eq!(leaves.tint, Tint::Foliage);
    assert!(!leaves.occludes && leaves.collision);

    for glass in ["glass", "ice"] {
        assert_eq!(props(glass).render, RenderLayer::Translucent);
        assert!(!props(glass).occludes && props(glass).collision);
    }
    assert_eq!(props("grass_block").tint, Tint::Grass);
    assert!(props("bedrock").hardness.is_infinite());
}

#[test]
fn textures() {
    let content = base();
    assert!(content.textures().is_sorted());
    assert!(content.textures().windows(2).all(|w| w[0] != w[1]));
    // The painter (PR-104) draws exactly these.
    assert_eq!(
        content.textures(),
        [
            "basalt_glass",
            "bedrock",
            "berry_bush",
            "black_wool",
            "blue_wool",
            "bricks",
            "cactus_side",
            "cactus_top",
            "chest_front",
            "chest_side",
            "chest_top",
            "clay",
            "coal_block",
            "coal_ore",
            "cobble",
            "copper_block",
            "copper_ore",
            "dead_bush",
            "dirt",
            "emberbell",
            "emberstone",
            "fern",
            "furnace_front",
            "furnace_front_lit",
            "furnace_side",
            "furnace_top",
            "glass",
            "gold_block",
            "gold_ore",
            "grass_block_side",
            "grass_block_top",
            "grass_tuft",
            "gravel",
            "green_wool",
            "ice",
            "iron_block",
            "iron_ore",
            "lava",
            "leaves",
            "log_side",
            "log_top",
            "moonpetal",
            "mossy_cobble",
            "pine_leaves",
            "pine_log_side",
            "pine_log_top",
            "pine_planks",
            "planks",
            "red_wool",
            "sand",
            "sandstone",
            "skyflax",
            "snow_block",
            "starstone_block",
            "starstone_ore",
            "stone",
            "stone_bricks",
            "torch",
            "unknown",
            "water",
            "wool",
            "workbench_side",
            "workbench_top",
            "yellow_wool",
        ]
        .map(|name| format!("block/{name}"))
    );

    assert_eq!(textures_of(&content, "stone"), ["block/stone"; 6]);

    let grass = textures_of(&content, "grass_block");
    assert_eq!(grass[Direction::Up.index()], "block/grass_block_top");
    assert_eq!(grass[Direction::Down.index()], "block/dirt");
    for side in [
        Direction::North,
        Direction::South,
        Direction::West,
        Direction::East,
    ] {
        assert_eq!(grass[side.index()], "block/grass_block_side");
    }
}

#[test]
fn log_textures_turn_with_the_axis() {
    let content = base();
    for (state, ends) in [
        ("log[axis=y]", [Direction::Down, Direction::Up]),
        ("log[axis=x]", [Direction::West, Direction::East]),
        ("log[axis=z]", [Direction::North, Direction::South]),
    ] {
        let faces = textures_of(&content, state);
        for face in Direction::ALL {
            let expected = if ends.contains(&face) {
                "block/log_top"
            } else {
                "block/log_side"
            };
            assert_eq!(faces[face.index()], expected, "{state} {face:?}");
        }
    }
}

/// A chest and a furnace have a front, and a furnace burns or not.
#[test]
fn fronts_turn_and_furnaces_burn() {
    let content = base();
    let front = |state: &str| {
        let faces = textures_of(&content, state);
        Direction::ALL
            .into_iter()
            .filter(|face| faces[face.index()].contains("_front"))
            .map(|face| (face, faces[face.index()].to_owned()))
            .collect::<Vec<_>>()
    };
    for (name, facing) in [
        ("north", Direction::North),
        ("east", Direction::East),
        ("south", Direction::South),
        ("west", Direction::West),
    ] {
        let seen = front(&format!("chest[facing={name}]"));
        assert_eq!(seen, [(facing, "block/chest_front".to_owned())]);
        for (lit, texture) in [
            ("false", "block/furnace_front"),
            ("true", "block/furnace_front_lit"),
        ] {
            let seen = front(&format!("furnace[facing={name},lit={lit}]"));
            assert_eq!(seen, [(facing, texture.to_owned())]);
        }
    }
    let blocks = &content.blocks;
    let [cold, burning] = ["furnace", "furnace[lit=true]"].map(|s| blocks.state(s).unwrap());
    assert_eq!(blocks.name(cold), "furnace[facing=north,lit=false]");
    assert_eq!(blocks.block_of(cold), blocks.block_of(burning));
    assert_eq!(blocks.props(cold).light_emission, 0);
    assert_eq!(blocks.props(burning).light_emission, 13);
    assert_eq!(
        blocks
            .props(blocks.state("emberstone").unwrap())
            .light_emission,
        15
    );
}

#[test]
fn fluids_and_the_fire_of_a_furnace_are_animated() {
    let content = base();
    let animated: Vec<_> = (0..content.textures().len())
        .filter(|&i| content.animation(TextureId(i as u16)).is_some())
        .map(|i| content.textures()[i].as_str())
        .collect();
    assert_eq!(
        animated,
        ["block/furnace_front_lit", "block/lava", "block/water"]
    );
}

/// What code asks for when it places or draws one of the new shapes.
#[test]
fn shapes_have_their_states() {
    let content = base();
    let props = |name: &str| *content.blocks.props(content.blocks.state(name).unwrap());
    let stairs = props("planks_stairs[facing=west,half=top]");
    assert_eq!((stairs.facing, stairs.upper), (Direction::West, true));
    assert!(stairs.covers(Direction::West) && stairs.covers(Direction::Up));
    assert!(!stairs.covers(Direction::East) && !stairs.occludes);
    assert!(props("cobble_slab").covers(Direction::Down));
    assert_eq!(props("torch").facing, Direction::Down);
    assert_eq!(props("torch[mount=north]").facing, Direction::North);
    assert_eq!(props("torch").light_emission, 14);
    assert_eq!(props("water").level, 0);
    assert_eq!(props("water[level=7]").level, 7);
    for plant in ["grass_tuft", "emberbell"] {
        assert_eq!(props(plant).shape, Shape::Cross);
        assert_eq!(props(plant).light_filter, 0);
        assert!(!props(plant).collision);
    }
}

#[test]
fn items_place_their_blocks() {
    let content = base();
    for name in BLOCKS {
        let item = content.items.id(name);
        // Nobody is to hold what stands for blocks that no pack defines.
        if name == "air" || name == "unknown" {
            assert_eq!(item, None, "{name}");
            continue;
        }
        let item = item.expect(name);
        assert_eq!(content.items.name(item), Some(name));
        let props = content.items.get(item).unwrap();
        assert_eq!(props.places, content.blocks.state(name));
        assert_eq!(props.max_stack.get(), 64);
        assert_eq!(content.items.texture(item), None);
        let block = content.blocks.block_of(props.places.unwrap());
        assert_eq!(content.items.placing(block), Some(item));
    }
    let placing = (0..content.items.len())
        .filter_map(|i| content.items.get(ItemId(i as u16)))
        .filter(|props| props.places.is_some());
    assert_eq!(placing.count(), 63);
}

#[test]
fn items_that_place_nothing_have_pictures() {
    let content = base();
    let materials = [
        "stick",
        "coal",
        "raw_iron",
        "raw_copper",
        "raw_gold",
        "iron_ingot",
        "copper_ingot",
        "gold_ingot",
        "starstone",
        "berries",
    ];
    let tools = ["wood", "stone", "iron", "starstone"]
        .into_iter()
        .flat_map(|of| ["pickaxe", "axe", "shovel"].map(|kind| (format!("{of}_{kind}"), 1)));
    let all = materials.map(|name| (name.to_owned(), 64));
    let mut count = 0;
    for (name, most) in all.into_iter().chain(tools) {
        let item = content.items.id(&name).expect(&name);
        let props = content.items.get(item).unwrap();
        assert_eq!(
            (props.places, props.max_stack.get()),
            (None, most),
            "{name}"
        );
        let texture = content.items.texture(item).unwrap();
        assert_eq!(texture, format!("item/{name}"));
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/base/textures")
            .join(format!("{texture}.png"));
        assert!(file.is_file(), "{}", file.display());
        count += 1;
    }
    assert_eq!(content.items.len(), 63 + count);
    let burns = |name| {
        let item = content.items.id(name).unwrap();
        content.items.get(item).unwrap().burns
    };
    assert!(burns("coal") > burns("stick") && burns("stick") > 0);
    assert_eq!(burns("stone"), 0);
}

#[test]
fn what_blocks_do_by_themselves() {
    let content = base();
    let blocks = &content.blocks;
    let state = |name: &str| blocks.state(name).unwrap();
    let of = |name: &str| blocks.behaviour(state(name));
    assert_eq!(of("sand"), Some(&Behaviour::Falls));
    assert_eq!(of("gravel"), Some(&Behaviour::Falls));
    let over = state("dirt");
    assert_eq!(
        of("grass_block"),
        Some(&Behaviour::Spreads(Spreads { over }))
    );
    let levels = |name: &str| std::array::from_fn(|i| state(&format!("{name}[level={i}]")));
    // Of every level.
    for water in ["water", "water[level=7]"] {
        let expected = Fluid {
            ticks: 5,
            levels: levels("water"),
            renews: true,
            hardens: None,
        };
        assert_eq!(of(water), Some(&Behaviour::Fluid(expected)));
    }
    let expected = Fluid {
        ticks: 30,
        levels: levels("lava"),
        renews: false,
        hardens: Some(Hardens {
            by: blocks.block_of(state("water")),
            source: state("stone"),
            flowing: state("cobble"),
        }),
    };
    assert_eq!(of("lava"), Some(&Behaviour::Fluid(expected)));
    assert!(blocks.props(state("lava")).light_emission == 15);
    for name in ["air", "stone", "dirt", "torch"] {
        assert_eq!(of(name), None, "{name}");
    }
    assert_eq!(blocks.behaviour(BlockState(u16::MAX)), None);
}

#[test]
fn holds_the_first_biomes() {
    let content = base();
    let names = [
        "desert",
        "forest",
        "mountains",
        "ocean",
        "plains",
        "snowy_taiga",
    ];
    assert_eq!(content.biomes.len(), names.len());
    for (i, name) in (0..).zip(names) {
        assert_eq!(content.biomes.id(name), Some(BiomeId(i)));
        assert_eq!(content.biomes.name(BiomeId(i)), Some(name));
    }
    assert!(content.biomes.get(BiomeId::UNKNOWN).is_none());
    // The colours that things have where no biome is known.
    let plains = content.biomes.id("plains").unwrap();
    let tints = content.biomes.tints();
    for tint in [
        Tint::None,
        Tint::Grass,
        Tint::Foliage,
        Tint::Water,
        Tint::Lava,
    ] {
        assert_eq!(tints.number(tint, plains), tint as u8);
        assert_eq!(tints.colour(tint, plains), DEFAULT_TINTS[tint as usize]);
    }
}

/// Between any two biomes, no step of the blend is far from a colour that the palette has.
#[test]
fn blended_colours_are_close() {
    let content = base();
    let tints = content.biomes.tints();
    let ids = || (0..content.biomes.len() as u8).map(BiomeId);
    for tint in [Tint::Grass, Tint::Foliage, Tint::Water] {
        for (a, b) in ids().flat_map(|a| ids().map(move |b| (a, b))) {
            let [from, to] = [a, b].map(|id| tints.colour(tint, id));
            for step in 0..=25 {
                let sum: [u32; 3] = std::array::from_fn(|c| {
                    u32::from(from[c]) * (25 - step) + u32::from(to[c]) * step
                });
                let shown = tints.palette()[usize::from(tints.blended(sum, 25))];
                for (shown, sum) in shown.into_iter().zip(sum) {
                    let off = (f64::from(shown) - f64::from(sum) / 25.0).abs();
                    assert!(off <= 4.0, "{tint:?} from {a:?} to {b:?}: {off}");
                }
            }
        }
    }
}

#[test]
fn holds_the_ores() {
    let content = base();
    let stone = content.blocks.state("stone").unwrap();
    let ores: Vec<_> = content.ores.iter().collect();
    let names = ["coal", "copper", "gold", "iron", "starstone"];
    assert_eq!(ores.len(), names.len());
    for ((name, ore), expected) in ores.into_iter().zip(names) {
        assert_eq!(name, expected);
        assert_eq!(content.blocks.name(ore.block), format!("{name}_ore"));
        assert_eq!(ore.host, stone);
    }
}
