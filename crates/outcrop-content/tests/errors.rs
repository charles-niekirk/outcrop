//! Mistakes in a pack are refused, naming the file and the entry.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use outcrop_content::{Content, Material, RenderLayer, Shape, Tint};
use outcrop_types::{BlockState, Error};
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
        &[("items/a.ron", r#"{ "pick": (), "pick": () }"#)],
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
