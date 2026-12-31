//! Mistakes in a pack are refused, naming the file and the entry.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use outcrop_content::{
    Content, MAX_FRAME_MS, MAX_SURFACE_DEPTH, MAX_TEXTURES, MIN_FRAME_MS, Material, Property,
    RenderLayer, Shape, TextureId, Tint,
};
use outcrop_types::{BlockState, Direction, Error, ItemId};
use tempfile::TempDir;

/// A pack in a temporary directory holding the given files under `data/`.
fn pack(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("data")).unwrap();
    for (path, text) in files {
        let path = dir.path().join("data").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

fn load(files: &[(&str, &str)]) -> outcrop_types::Result<Arc<Content>> {
    let dir = pack(files);
    Content::load(&[dir.path().to_owned()])
}

/// Loads, expects a content error about `file`, and returns its message.
fn refuse(files: &[(&str, &str)], file: &str) -> String {
    match load(files).expect_err("the pack should be refused") {
        Error::Content { file: at, message } => {
            // Compared by component, so either separator does.
            assert!(
                Path::new(&at).ends_with(Path::new("data").join(file)),
                "{at} is not {file}: {message}"
            );
            message
        }
        other => panic!("not a content error: {other}"),
    }
}

/// Refuses one block file and returns the message.
fn refuse_block(text: &str) -> String {
    refuse(&[("blocks/a.ron", text)], "blocks/a.ron")
}

#[track_caller]
fn assert_mentions(message: &str, parts: &[&str]) {
    for part in parts {
        assert!(message.contains(part), "`{part}` is not in: {message}");
    }
}

#[test]
fn unknown_field() {
    let message =
        refuse_block("{\n    \"ok\": (),\n    \"stone\": (\n        hardnes: 2.0,\n    ),\n}");
    // The position is in the file, not in the entry.
    assert_mentions(&message, &["block `stone`", "hardnes", "at 4:"]);

    let message = refuse_block(r#"{ "stone": (hardnes: 2.0) }"#);
    assert_mentions(&message, &["block `stone`", "hardnes", "at 1:"]);

    let message = refuse(
        &[("items/a.ron", r#"{ "pick": (stack: 1) }"#)],
        "items/a.ron",
    );
    assert_mentions(&message, &["item `pick`", "stack"]);
}

#[test]
fn unknown_variant_and_wrong_type() {
    let message = refuse_block(r#"{ "stone": (shape: Ball) }"#);
    assert_mentions(&message, &["block `stone`", "Ball"]);
    let message = refuse_block(r#"{ "stone": (hardness: "soft") }"#);
    assert_mentions(&message, &["block `stone`"]);
}

#[test]
fn duplicate_name() {
    let message = refuse_block(r#"{ "stone": (), "stone": () }"#);
    assert_mentions(&message, &["block `stone`", "already defined", "a.ron"]);

    let message = refuse(
        &[
            ("blocks/a.ron", r#"{ "stone": () }"#),
            ("blocks/b.ron", r#"{ "stone": () }"#),
        ],
        "blocks/b.ron",
    );
    assert_mentions(&message, &["block `stone`", "already defined", "a.ron"]);

    let message = refuse(
        &[(
            "items/a.ron",
            r#"{ "pick": (texture: "a"), "pick": (texture: "a") }"#,
        )],
        "items/a.ron",
    );
    assert_mentions(&message, &["item `pick`", "already defined"]);

    let message = refuse_block(r#"{ "stone": (hardness: 1.0, hardness: 2.0) }"#);
    assert_mentions(&message, &["block `stone`", "hardness"]);
}

#[test]
fn duplicate_name_across_packs() {
    let first = pack(&[("blocks/a.ron", r#"{ "stone": () }"#)]);
    let second = pack(&[("blocks/b.ron", r#"{ "stone": () }"#)]);
    let error = Content::load(&[first.path().to_owned(), second.path().to_owned()]).unwrap_err();
    assert_mentions(&error.to_string(), &["a.ron", "b.ron", "block `stone`"]);
}

#[test]
fn bad_texture_list() {
    for list in ["[]", r#"["a", "b"]"#, r#"["a", "b", "c", "d"]"#] {
        let message = refuse_block(&format!(r#"{{ "stone": (textures: {list}) }}"#));
        assert_mentions(&message, &["block `stone`", "textures", "expected 1"]);
    }
    for name in [
        "",
        "../secret",
        "/root",
        "block//stone",
        "block/Stone",
        "a\\b",
        "a.png",
    ] {
        let message = refuse_block(&format!(r#"{{ "stone": (textures: [{name:?}]) }}"#));
        assert_mentions(&message, &["block `stone`", "textures"]);
    }
    let message = refuse_block(r#"{ "gap": (shape: None, textures: ["block/gap"]) }"#);
    assert_mentions(&message, &["block `gap`", "textures"]);
}

#[test]
fn unknown_reference() {
    for target in ["nothing", "stone[axis=x]"] {
        let message = refuse(
            &[
                ("blocks/a.ron", r#"{ "stone": () }"#),
                (
                    "items/a.ron",
                    &format!(r#"{{ "pick": (places: "{target}") }}"#),
                ),
            ],
            "items/a.ron",
        );
        assert_mentions(&message, &["item `pick`", "unknown block state", target]);
    }
}

#[test]
fn bad_values() {
    for (field, value) in [
        ("light_emission", "16"),
        ("light_filter", "16"),
        ("hardness", "-1.0"),
        ("hardness", "NaN"),
        ("hardness", "-inf"),
        ("hardness", "1e40"),
        ("hardness", "1e400"),
        ("hardness", "\"soft\""),
    ] {
        let message = refuse_block(&format!(r#"{{ "stone": ({field}: {value}) }}"#));
        assert_mentions(&message, &["block `stone`", field]);
    }
    let message = refuse_block(r#"{ "log": (properties: [Axis, Axis]) }"#);
    assert_mentions(&message, &["block `log`", "axis"]);
    let message = refuse(
        &[("items/a.ron", r#"{ "pick": (max_stack: 0) }"#)],
        "items/a.ron",
    );
    assert_mentions(&message, &["item `pick`"]);
    // Nobody could see it.
    let message = refuse(&[("items/a.ron", r#"{ "pick": () }"#)], "items/a.ron");
    assert_mentions(&message, &["item `pick`", "texture"]);
    for texture in ["", "item/Pick", "../pick", "item//pick"] {
        let message = refuse(
            &[(
                "items/a.ron",
                &format!(r#"{{ "pick": (texture: "{texture}") }}"#),
            )],
            "items/a.ron",
        );
        assert_mentions(&message, &["item `pick`", "texture"]);
    }
}

#[test]
fn food_and_what_hurts_are_checked() {
    let message = refuse_block(r#"{ "thorn": (hurts: (damage: 0)) }"#);
    assert_mentions(&message, &["block `thorn`", "damage"]);
    let items = ("items/a.ron", r#"{ "bun": (texture: "item/bun") }"#);
    let hunger = |point: &str, sprint: &str, eat: &str| {
        format!(
            "Hunger(sprint: {sprint}, swim: 0.0, jump: 0.0, sprint_jump: 0.0, mining: 0.0, \
             healing: 0.0, point: {point}, heals_from: 18, heal_ticks: 1, starve_ticks: 1, \
             eat_ticks: {eat})"
        )
    };
    let twice = format!(
        r#"{{ "a": {}, "b": {} }}"#,
        hunger("4.0", "0.0", "1"),
        hunger("4.0", "0.0", "1")
    );
    let cases = [
        (
            r#"{ "bun": Food(points: 0, saturation: 1.0) }"#.into(),
            "points",
        ),
        (
            r#"{ "bun": Food(points: 21, saturation: 1.0) }"#.into(),
            "points",
        ),
        (
            r#"{ "bun": Food(points: 1, saturation: -1.0) }"#.into(),
            "saturation",
        ),
        (
            r#"{ "bun": Food(points: 1, saturation: NaN) }"#.into(),
            "saturation",
        ),
        (
            r#"{ "pie": Food(points: 1, saturation: 1.0) }"#.into(),
            "no such item",
        ),
        (
            format!(r#"{{ "a": {} }}"#, hunger("0.0", "0.0", "1")),
            "point",
        ),
        (
            format!(r#"{{ "a": {} }}"#, hunger("4.0", "-1.0", "1")),
            "work",
        ),
        (
            format!(r#"{{ "a": {} }}"#, hunger("4.0", "0.0", "0")),
            "eat_ticks",
        ),
        (twice, "rules already"),
    ];
    for (entry, part) in cases {
        let entry: String = entry;
        let message = refuse(&[items, ("food/a.ron", &entry)], "food/a.ron");
        assert_mentions(&message, &[part]);
    }
}

#[test]
fn bad_names() {
    for name in ["", "Stone", "a b", "log[axis=x]", &"a".repeat(65)] {
        let message = refuse_block(&format!(r#"{{ {name:?}: () }}"#));
        assert_mentions(&message, &["block `", "name"]);
    }
    let message = refuse_block(r#"{ "air": () }"#);
    assert_mentions(&message, &["block `air`", "built in"]);
}

#[test]
fn damaged_files() {
    let message = refuse_block("{ \"stone\": (");
    assert_mentions(&message, &["at 1:"]);
    refuse_block(r#"[ (name: "stone") ]"#);
    refuse_block("");
    // Deep nesting ends in an error, not in a stack overflow.
    let deep = format!(
        r#"{{ "stone": {}{} }}"#,
        "[".repeat(100_000),
        "]".repeat(100_000)
    );
    refuse_block(&deep);
    let huge = format!("{{}} //{}", "x".repeat(1 << 20));
    assert_mentions(&refuse_block(&huge), &["larger than"]);

    let dir = pack(&[]);
    fs::create_dir(dir.path().join("data/blocks")).unwrap();
    fs::write(dir.path().join("data/blocks/a.ron"), [0xff, 0xfe]).unwrap();
    let error = Content::load(&[dir.path().to_owned()]).unwrap_err();
    assert_mentions(&error.to_string(), &["a.ron", "UTF-8"]);
}

#[test]
fn stray_files() {
    let message = refuse(&[("blocks/a.rno", "{}")], "blocks/a.rno");
    assert_mentions(&message, &[".ron"]);
    let message = refuse(&[("block/a.ron", "{}")], "block");
    assert_mentions(&message, &["unknown folder"]);
    load(&[(".DS_Store", "?"), ("blocks/.a.ron.swp", "?")]).unwrap();
}

#[test]
fn missing_pack() {
    let dir = tempfile::tempdir().unwrap();
    // Neither a directory that is not there nor one without `data` is a pack.
    for path in [dir.path().join("nowhere"), dir.path().to_owned()] {
        let error = Content::load(&[path]).unwrap_err();
        assert!(matches!(error, Error::Io { .. }), "{error}");
    }
}

#[test]
fn empty_pack_holds_air() {
    let content = load(&[]).unwrap();
    assert_eq!(content.blocks.len(), 1);
    assert_eq!(content.blocks.name(BlockState::AIR), "air");
    assert!(content.items.is_empty());
    assert!(content.textures().is_empty());
}

#[test]
fn every_field_can_be_written() {
    let content = load(&[(
        "blocks/a.ron",
        r#"{
            "full": (
                properties: [Axis],
                shape: Stairs,
                render: Cutout,
                collision: false,
                light_emission: 14,
                light_filter: 3,
                textures: ["a", "b", "c", "d", "e", "f"],
                tint: Foliage,
                replaceable: true,
                hardness: 2.5,
                material: Snow,
            ),
            "quiet": (shape: None, tint: None, material: None),
        }"#,
    )])
    .unwrap();
    let blocks = &content.blocks;

    let full = blocks.props(blocks.state("full").unwrap());
    assert_eq!(full.shape, Shape::Stairs);
    assert_eq!(full.render, RenderLayer::Cutout);
    assert!(!full.collision && !full.occludes && full.replaceable);
    assert_eq!((full.light_emission, full.light_filter), (14, 3));
    assert_eq!(full.textures.map(|t| t.0), [0, 1, 2, 3, 4, 5]);
    assert_eq!(full.tint, Tint::Foliage);
    assert_eq!(full.hardness, 2.5);
    assert_eq!(full.material, Material::Snow);

    let quiet = blocks.props(blocks.state("quiet").unwrap());
    assert_eq!(quiet.shape, Shape::None);
    assert_eq!(quiet.tint, Tint::None);
    assert_eq!(quiet.material, Material::None);
    assert!(!quiet.collision);
}

#[test]
fn numbering_ignores_how_files_split_the_blocks() {
    let one = load(&[(
        "blocks/a.ron",
        r#"{ "b": (), "a": (properties: [Axis]), "c": () }"#,
    )]);
    let other = load(&[
        ("blocks/1.ron", r#"{ "c": () }"#),
        ("blocks/2.ron", r#"{ "a": (properties: [Axis]) }"#),
        ("blocks/3.ron", r#"{ "b": () }"#),
    ]);
    let (one, other) = (one.unwrap(), other.unwrap());
    let names = |content: &Content| -> Vec<String> {
        (0..content.blocks.len())
            .map(|i| content.blocks.name(BlockState(i as u16)))
            .collect()
    };
    assert_eq!(
        names(&one),
        ["air", "a[axis=y]", "a[axis=x]", "a[axis=z]", "b", "c"]
    );
    assert_eq!(names(&one), names(&other));
    assert_eq!(one.textures(), other.textures());
}

#[test]
fn only_inf_is_unbreakable() {
    let content = load(&[(
        "blocks/a.ron",
        r#"{ "hard": (hardness: 1e38), "never": (hardness: /* bedrock */ inf ) }"#,
    )])
    .unwrap();
    let hardness = |name| {
        content
            .blocks
            .props(content.blocks.state(name).unwrap())
            .hardness
    };
    assert_eq!(hardness("hard"), 1e38);
    assert_eq!(hardness("never"), f32::INFINITY);
}

#[test]
fn a_definition_is_checked_as_its_file_is_read() {
    // The second file does not parse, so naming the first shows it was checked before.
    for (folder, entry) in [
        ("blocks", r#"{ "x": (textures: ["a", "b"]) }"#.to_owned()),
        ("blocks", r#"{ "x": (textures: ["Bad"]) }"#.to_owned()),
        (
            "items",
            format!(r#"{{ "x": (places: "{}") }}"#, "a".repeat(257)),
        ),
    ] {
        let first = format!("{folder}/a.ron");
        let second = format!("{folder}/b.ron");
        let message = refuse(&[(&first, &entry), (&second, "{")], &first);
        assert_mentions(&message, &["`x`"]);
    }
}

#[test]
fn a_quarter_turn_takes_each_texture_to_the_next_face() {
    let content = load(&[(
        "blocks/a.ron",
        r#"{ "die": (properties: [Axis], textures: ["d", "u", "n", "s", "w", "e"]) }"#,
    )])
    .unwrap();
    // In `Direction` order: down, up, north, south, west, east.
    for (state, expected) in [
        ("die[axis=y]", ["d", "u", "n", "s", "w", "e"]),
        // Up goes to east, east to down, down to west and west to up.
        ("die[axis=x]", ["e", "w", "n", "s", "d", "u"]),
        // Up goes to south, south to down, down to north and north to up.
        ("die[axis=z]", ["s", "n", "d", "u", "w", "e"]),
    ] {
        let state = content.blocks.state(state).unwrap();
        let faces = content.blocks.props(state).textures;
        for face in Direction::ALL {
            assert_eq!(
                content.textures()[faces[face.index()].index()],
                expected[face.index()],
                "{state:?} {face:?}"
            );
        }
    }
}

#[test]
fn the_order_of_packs_does_not_matter() {
    let a = pack(&[
        (
            "blocks/a.ron",
            r#"{ "m": (properties: [Axis]), "z": (textures: ["late"]) }"#,
        ),
        ("items/a.ron", r#"{ "z": (places: "z") }"#),
    ]);
    let b = pack(&[
        ("blocks/b.ron", r#"{ "b": (textures: ["early"]) }"#),
        // Places a block of the other pack.
        ("items/b.ron", r#"{ "b": (places: "m[axis=x]") }"#),
    ]);
    let load = |packs: [&TempDir; 2]| {
        Content::load(&packs.map(|p| p.path().to_owned())).expect("the packs load")
    };
    let (ab, ba) = (load([&a, &b]), load([&b, &a]));

    assert_eq!(ab.textures(), ba.textures());
    assert_eq!(ab.blocks.len(), ba.blocks.len());
    for i in 0..ab.blocks.len() {
        let state = BlockState(i as u16);
        assert_eq!(ab.blocks.name(state), ba.blocks.name(state));
        assert_eq!(ab.blocks.props(state), ba.blocks.props(state));
    }
    assert_eq!(ab.items.len(), 2);
    assert_eq!(ba.items.len(), 2);
    for i in 0..2 {
        let item = ItemId(i);
        assert_eq!(ab.items.name(item), ba.items.name(item));
        assert_eq!(ab.items.get(item), ba.items.get(item));
    }
}

/// A block file of `count` entries `b0`, `b1`, ... that all have the same fields.
fn many(count: usize, fields: &str) -> String {
    let entries: String = (0..count)
        .map(|i| format!("\"b{i}\":({fields}),\n"))
        .collect();
    format!("{{\n{entries}}}")
}

#[test]
fn state_limit() {
    // Air and 21,845 blocks of three states are 65,536.
    let full = many(21_845, "shape: None, properties: [Axis]");
    let content = load(&[("blocks/a.ron", &full)]).unwrap();
    assert_eq!(content.blocks.len(), 1 << 16);
    let last = BlockState(u16::MAX);
    assert_eq!(content.blocks.state(&content.blocks.name(last)), Some(last));

    let message = refuse(
        &[
            ("blocks/a.ron", &full),
            // Numbered last, so it is the one that does not fit.
            ("blocks/b.ron", r#"{ "z": (shape: None) }"#),
        ],
        "blocks/b.ron",
    );
    assert_mentions(&message, &["block `z`", "too many block states"]);
}

#[test]
fn texture_limit() {
    let full = many(MAX_TEXTURES, "");
    let content = load(&[("blocks/a.ron", &full)]).unwrap();
    assert_eq!(content.textures().len(), MAX_TEXTURES);

    let message = refuse(
        &[("blocks/a.ron", &full), ("blocks/b.ron", r#"{ "z": () }"#)],
        "blocks/b.ron",
    );
    assert_mentions(&message, &["block `z`", "too many textures"]);
}

#[test]
fn default_light_filter() {
    let content = load(&[(
        "blocks/a.ron",
        r#"{
            "cube": (),
            "cutout": (render: Cutout),
            "translucent": (render: Translucent),
            "slab": (shape: Slab),
            "flight": (shape: Stairs),
            "clear_slab": (shape: Slab, render: Translucent),
            "plant": (shape: Cross, render: Cutout),
        }"#,
    )])
    .unwrap();
    let filter = |name| {
        let props = content.blocks.props(content.blocks.state(name).unwrap());
        (props.occludes, props.light_filter)
    };
    assert_eq!(filter("cube"), (true, 15));
    // They keep the light out, but hide no faces.
    for name in ["slab", "flight"] {
        assert_eq!(filter(name), (false, 15), "{name}");
    }
    for name in ["cutout", "translucent", "clear_slab", "plant"] {
        assert_eq!(filter(name), (false, 0), "{name}");
    }
}

#[test]
fn a_property_has_to_suit_the_shape() {
    for (fields, name) in [
        ("shape: Cross, properties: [Facing]", "facing"),
        ("shape: Slab, properties: [Facing]", "facing"),
        ("shape: Slab, properties: [Lit], lit: ()", "lit"),
        ("properties: [Half]", "half"),
        ("shape: Fluid, properties: [Mount]", "mount"),
        ("shape: Torch, properties: [Level]", "level"),
        ("shape: Slab, properties: [Corner]", "corner"),
    ] {
        let entry = format!("{{ \"x\": ({fields}) }}");
        let message = refuse(&[("blocks/a.ron", &entry)], "blocks/a.ron");
        assert_mentions(&message, &["`x`", name]);
    }
}

#[test]
fn lit_needs_the_property_and_the_description() {
    for fields in ["properties: [Lit]", "lit: (light_emission: 3)"] {
        let message = refuse_block(&format!(r#"{{ "x": ({fields}) }}"#));
        assert_mentions(&message, &["`x`", "belong together"]);
    }
    for (lit, why) in [
        ("light_emission: 16", "at most 15"),
        (r#"textures: ["a", "b"]"#, "expected 1"),
        (r#"textures: ["../a"]"#, "textures"),
        ("glow: 1", "glow"),
    ] {
        let entry = format!(r#"{{ "x": (properties: [Lit], lit: ({lit})) }}"#);
        assert_mentions(&refuse_block(&entry), &["`x`", why]);
    }
}

#[test]
fn a_cube_turns_its_front_and_burns_with_other_textures() {
    let content = load(&[(
        "blocks/a.ron",
        r#"{
            "oven": (
                properties: [Facing, Lit],
                textures: ["down", "up", "front", "back", "west", "east"],
                lit: (textures: ["down", "up", "fire", "back", "west", "east"], light_emission: 7),
            ),
            "lamp": (properties: [Lit], lit: (light_emission: 9)),
        }"#,
    )])
    .unwrap();
    let blocks = &content.blocks;
    let faces = |state: &str| {
        let textures = blocks.props(blocks.state(state).expect(state)).textures;
        textures.map(|id| content.textures()[id.index()].as_str())
    };
    // By direction: down, up, north, south, west, east.
    assert_eq!(
        faces("oven"),
        ["down", "up", "front", "back", "west", "east"]
    );
    assert_eq!(
        faces("oven[facing=east]"),
        ["down", "up", "west", "east", "back", "front"]
    );
    assert_eq!(
        faces("oven[facing=south,lit=true]"),
        ["down", "up", "back", "fire", "east", "west"]
    );
    let light = |state: &str| {
        blocks
            .props(blocks.state(state).expect(state))
            .light_emission
    };
    assert_eq!(light("oven"), 0);
    assert_eq!(light("oven[lit=true]"), 7);
    assert_eq!(light("lamp[lit=true]"), 9);
    assert_eq!(faces("lamp[lit=true]"), faces("lamp"));
}

#[test]
fn animations_name_a_texture_of_a_block_once() {
    let blocks = ("blocks/a.ron", r#"{ "sea": (textures: ["sea"]) }"#);
    let load_with = |animations: &str| {
        refuse(
            &[blocks, ("animations/a.ron", animations)],
            "animations/a.ron",
        )
    };
    let content = load(&[
        blocks,
        (
            "animations/a.ron",
            r#"{ "waves": (texture: "sea", frame_ms: 120) }"#,
        ),
    ])
    .unwrap();
    let sea = content.textures().iter().position(|t| t == "sea").unwrap();
    let animation = content.animation(TextureId(sea as u16)).unwrap();
    assert_eq!(animation.frame_ms, 120);
    assert_eq!(content.animation(TextureId(u16::MAX)), None);

    let message = load_with(r#"{ "waves": (texture: "lake", frame_ms: 120) }"#);
    assert_mentions(&message, &["animation `waves`", "lake"]);
    let message = load_with(
        r#"{ "a": (texture: "sea", frame_ms: 120), "b": (texture: "sea", frame_ms: 90) }"#,
    );
    assert_mentions(&message, &["animation `b`", "twice"]);
    for frame_ms in [0, MIN_FRAME_MS - 1, MAX_FRAME_MS + 1] {
        let message = load_with(&format!(
            r#"{{ "waves": (texture: "sea", frame_ms: {frame_ms}) }}"#
        ));
        assert_mentions(&message, &["animation `waves`", "frame_ms"]);
    }
    let message = load_with(r#"{ "waves": (texture: "sea", frame_ms: 120, frames: 2) }"#);
    assert_mentions(&message, &["animation `waves`", "frames"]);
}

#[test]
fn properties_say_how_a_shape_lies() {
    let content = load(&[(
        "blocks/a.ron",
        r#"{
            "slab": (shape: Slab, properties: [Half]),
            "flight": (shape: Stairs, properties: [Facing, Half]),
            "torch": (shape: Torch, properties: [Mount]),
            "water": (shape: Fluid, properties: [Level]),
            "plain": (shape: Stairs),
        }"#,
    )])
    .unwrap();
    let blocks = &content.blocks;
    let props = |name: &str| *blocks.props(blocks.state(name).expect(name));
    assert_eq!(props("slab").octants(), 0b0000_1111);
    assert_eq!(props("slab[half=top]").octants(), 0b1111_0000);
    assert_eq!(props("flight"), props("flight[half=bottom,facing=north]"));
    assert_eq!(props("flight").octants(), 0b0011_1111);
    assert_eq!(props("flight[facing=east]").octants(), 0b1010_1111);
    assert_eq!(
        props("flight[facing=south,half=top]").octants(),
        0b1111_1100
    );
    assert_eq!(props("plain").octants(), 0b0011_1111);
    for (state, full) in [
        ("slab", vec![Direction::Down]),
        ("slab[half=top]", vec![Direction::Up]),
        (
            "flight[facing=west]",
            vec![Direction::Down, Direction::West],
        ),
        ("torch", vec![]),
        ("water", vec![]),
    ] {
        let covered = Direction::ALL
            .into_iter()
            .filter(|&d| props(state).covers(d));
        assert_eq!(covered.collect::<Vec<_>>(), full, "{state}");
    }
    assert_eq!(props("torch").facing, Direction::Down);
    assert_eq!(props("torch[mount=west]").facing, Direction::West);
    assert_eq!(props("water").level, 0);
    assert_eq!(props("water[level=7]").level, 7);
}

#[test]
fn a_property_can_be_changed_by_itself() {
    let content = load(&[(
        "blocks/a.ron",
        r#"{ "flight": (shape: Stairs, properties: [Axis, Facing, Half]), "z": () }"#,
    )])
    .unwrap();
    let blocks = &content.blocks;
    let flight = blocks.state("flight").unwrap();
    assert_eq!(
        blocks.properties(flight),
        [Property::Axis, Property::Facing, Property::Half]
    );
    // Every state from every other, one step at a time.
    for i in 0..24 {
        let state = BlockState(flight.0 + i);
        for property in [Property::Axis, Property::Facing, Property::Half] {
            for value in property.values() {
                let changed = blocks.with(state, property, value).unwrap();
                let name = blocks.name(state);
                let (before, after) = name.split_once(&format!("{}=", property.name())).unwrap();
                let rest = after.trim_start_matches(|c| c != ',' && c != ']');
                let want = format!("{before}{}={value}{rest}", property.name());
                assert_eq!(blocks.name(changed), want);
            }
        }
    }
    assert_eq!(blocks.with(flight, Property::Half, "middle"), None);
    assert_eq!(blocks.with(flight, Property::Level, "1"), None);
    let plain = blocks.state("z").unwrap();
    assert_eq!(blocks.with(plain, Property::Half, "top"), None);
    assert_eq!(blocks.with(BlockState::AIR, Property::Half, "top"), None);
    assert_eq!(
        blocks.with(BlockState(u16::MAX), Property::Half, "top"),
        None
    );
}

#[test]
fn behaviours_that_make_no_sense() {
    for (fields, parts) in [
        ("behaviour: hovers", ["`behaviour`", "hovers"]),
        ("behaviour: fluid(ticks: 5)", ["`Fluid`", "`Level`"]),
        (
            "shape: Fluid, behaviour: fluid(ticks: 5)",
            ["`Fluid`", "`Level`"],
        ),
        (
            "shape: Fluid, properties: [Level], behaviour: fluid(ticks: 0)",
            ["ticks", "1 to"],
        ),
        (
            "shape: Fluid, behaviour: falls",
            ["behaviour", "fluid(...)"],
        ),
        ("behaviour: spreads(over: \"mud\")", ["no block", "`mud`"]),
        (
            "shape: Fluid, properties: [Level], behaviour: fluid(ticks: 5, hardens: \
             (by: \"ice\", source: \"stone\", flowing: \"stone\"))",
            ["no block", "`ice`"],
        ),
    ] {
        let message = refuse_block(&format!(r#"{{ "stone": ({fields}) }}"#));
        assert_mentions(&message, &["block `stone`"]);
        assert_mentions(&message, &parts);
    }
}

const BIOME_BLOCKS: (&str, &str) = (
    "blocks/a.ron",
    r#"{ "rock": (), "turf": (), "sea": (shape: Fluid) }"#,
);

/// A biome with these fields after those that it has to have.
fn biome(fields: &str) -> String {
    format!(
        r#"{{ "moor": (
            colours: (grass: (1, 2, 3), foliage: (4, 5, 6), water: (7, 8, 9)),
            ground: (floor: "rock", rock: "rock", sea: "sea"),
            {fields}
        ) }}"#
    )
}

#[test]
fn a_biome_says_where_it_is_and_what_it_is_made_of() {
    let fields = r#"
        climate: (temperature: (max: -0.5), erosion: (min: 0.0, max: 0.25)),
        relief: (crags: 0.5),
        surface: [
            (block: "rock", depth: 3, slope: (min: 2)),
            (block: "turf", height: (max: 90), noise: (min: 0.1), shore: (max: 8)),
        ],
    "#;
    let content = load(&[BIOME_BLOCKS, ("biomes/a.ron", &biome(fields))]).unwrap();
    let state = |name| content.blocks.state(name).unwrap();
    let moor = content
        .biomes
        .get(content.biomes.id("moor").unwrap())
        .unwrap();
    assert!(moor.climate.temperature.contains(-0.9));
    assert_eq!(moor.climate.temperature.distance(0.0), 0.5);
    assert!(moor.climate.humidity.is_all());
    assert_eq!((moor.relief.hills, moor.relief.crags), (1.0, 0.5));
    assert_eq!(moor.colours.foliage, [4, 5, 6]);
    assert_eq!(moor.ground.sea, state("sea"));
    let [cliff, turf] = &moor.surface[..] else {
        panic!("two rules");
    };
    assert_eq!((cliff.block, cliff.depth), (state("rock"), 3));
    assert!(!cliff.slope.contains(1.9) && cliff.shore.is_all());
    assert_eq!((turf.block, turf.depth), (state("turf"), 1));
    assert!(turf.shore.contains(8.0) && !turf.shore.contains(f32::INFINITY));

    // Without any, there is nothing wrong until terrain is asked for.
    assert!(load(&[BIOME_BLOCKS]).unwrap().biomes.is_empty());
}

#[test]
fn bad_biomes() {
    let too_deep = format!(
        "surface: [(block: \"rock\", depth: {})]",
        MAX_SURFACE_DEPTH + 1
    );
    let too_many = format!("surface: [{}]", "(block: \"rock\"),".repeat(65));
    for (fields, parts) in [
        ("wind: 3", &["wind"][..]),
        (
            "climate: (temperature: (min: 0.5, max: 0.2))",
            &["temperature", "min"],
        ),
        ("climate: (humidity: (min: NaN))", &["humidity"]),
        ("climate: (erosion: (min: inf))", &["erosion"]),
        ("relief: (hills: 1.5)", &["hills", "0 to 1"]),
        ("relief: (crags: NaN)", &["crags"]),
        (
            "surface: [(block: \"mud\")]",
            &["unknown block state `mud`"],
        ),
        (
            "surface: [(block: \"rock\"), (block: \"rock\", depth: 0)]",
            &["rule 2", "depth"],
        ),
        (
            "surface: [(block: \"rock\", shore: (max: 40))]",
            &["rule 1", "shore"],
        ),
        (
            "surface: [(block: \"rock\", slope: (min: 3, max: 2))]",
            &["rule 1", "slope"],
        ),
        (&too_deep, &["rule 1", "depth"]),
        (&too_many, &["at most 64"]),
    ] {
        let files = [BIOME_BLOCKS, ("biomes/a.ron", &biome(fields))];
        let message = refuse(&files, "biomes/a.ron");
        assert_mentions(&message, &["biome `moor`"]);
        assert_mentions(&message, parts);
    }
    let twice = [
        BIOME_BLOCKS,
        ("biomes/a.ron", &biome("")),
        ("biomes/b.ron", &biome("")),
    ];
    let message = refuse(&twice, "biomes/b.ron");
    assert_mentions(&message, &["biome `moor`", "already defined", "a.ron"]);
}

/// A block, a tool that can be one and an item that stacks, with `file` on top.
#[track_caller]
fn refuse_with(file: &str, text: &str) -> String {
    let blocks = r#"{ "stone": (), "log": (properties: [Axis]) }"#;
    let items = r#"{
        "pick": (texture: "item/pick", max_stack: 1),
        "pebble": (texture: "item/pebble"),
    }"#;
    refuse(
        &[
            ("blocks/a.ron", blocks),
            ("items/a.ron", items),
            (file, text),
        ],
        file,
    )
}

#[test]
fn bad_tools() {
    let tool = |name: &str, fields: &str| {
        refuse_with("tools/a.ron", &format!(r#"{{ "{name}": ({fields}) }}"#))
    };
    let good = "kind: Pickaxe, tier: 1, speed: 2.0, uses: 10";
    assert_mentions(&tool("spoon", good), &["tool `spoon`", "no item"]);
    // Wear is that of a whole stack.
    assert_mentions(&tool("pebble", good), &["tool `pebble`", "max_stack"]);
    for (field, bad) in [
        ("tier: 1", "tier: 0"),
        ("speed: 2.0", "speed: 0.5"),
        ("speed: 2.0", "speed: NaN"),
        ("speed: 2.0", "speed: inf"),
        ("uses: 10", "uses: 0"),
        ("kind: Pickaxe", "kind: Spoon"),
        ("uses: 10", "uses: 10, edge: 3"),
    ] {
        assert_mentions(&tool("pick", &good.replace(field, bad)), &["tool `pick`"]);
    }
}

#[test]
fn bad_loot_tables() {
    let table = |name: &str, entries: &str| {
        refuse_with("loot/a.ron", &format!(r#"{{ "{name}": [{entries}] }}"#))
    };
    let pebble = r#"(item: "pebble")"#;
    assert_mentions(&table("gravel", pebble), &["`gravel`", "no block"]);
    // A table is for the whole block, so it cannot name one of its states.
    assert_mentions(&table("log[axis=x]", pebble), &["log[axis=x]", "a name is"]);
    let many = [pebble; 17].join(", ");
    assert_mentions(&table("stone", &many), &["at most 16"]);
    for (entry, part) in [
        (r#"(item: "nothing")"#, "unknown item"),
        (r#"(item: "pebble", chance: 0.0)"#, "chance"),
        (r#"(item: "pebble", chance: 1.5)"#, "chance"),
        (r#"(item: "pebble", chance: NaN)"#, "chance"),
        (r#"(item: "pebble", count: (min: 0, max: 1))"#, "count"),
        (r#"(item: "pebble", count: (min: 3, max: 2))"#, "count"),
        (r#"(item: "pebble", count: (min: 1, max: 65))"#, "holds 64"),
        (r#"(item: "pick", count: (min: 1, max: 2))"#, "holds 1"),
        (r#"(item: "pebble", with: (tool: Spoon))"#, "Spoon"),
        (r#"(item: "pebble", luck: 1)"#, "luck"),
    ] {
        assert_mentions(&table("stone", entry), &["`stone`", part]);
    }
}

#[test]
fn bad_digging() {
    for (dig, part) in [
        ("(tier: 1)", "a tier needs a tool"),
        ("(tool: Spoon)", "Spoon"),
        ("(tool: Pickaxe, tier: -1)", "stone"),
        ("(speed: 2.0)", "speed"),
    ] {
        let message = refuse_block(&format!(r#"{{ "stone": (dig: {dig}) }}"#));
        assert_mentions(&message, &["block `stone`", part]);
    }
}
