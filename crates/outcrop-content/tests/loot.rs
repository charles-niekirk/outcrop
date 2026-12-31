//! What a table leaves may depend on the tool.

use std::fs;

use outcrop_content::{Content, Dice, ToolKind, ToolProps};

#[test]
fn an_entry_with_a_condition_is_only_for_such_a_tool() {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("blocks/a.ron", r#"{ "seam": () }"#),
        (
            "items/a.ron",
            r#"{
                "any": (texture: "item/any"),
                "tier": (texture: "item/tier"),
                "axe": (texture: "item/axe"),
                "pick": (texture: "item/pick"),
            }"#,
        ),
        (
            "loot/a.ron",
            r#"{ "seam": [
                (item: "any"),
                (item: "tier", with: (tier: 2)),
                (item: "axe", with: (tool: Axe)),
                (item: "pick", with: (tool: Pickaxe, tier: 2)),
            ] }"#,
        ),
    ] {
        let path = dir.path().join("data").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let content = Content::load(&[dir.path().to_owned()]).unwrap();
    let seam = content
        .blocks
        .block_of(content.blocks.state("seam").unwrap());
    let tool = |kind, tier| ToolProps {
        kind,
        tier,
        speed: 2.0,
        uses: 1,
    };
    for (held, expected) in [
        (None, vec!["any"]),
        (Some(tool(ToolKind::Shovel, 1)), vec!["any"]),
        (Some(tool(ToolKind::Shovel, 2)), vec!["any", "tier"]),
        (Some(tool(ToolKind::Axe, 1)), vec!["any", "axe"]),
        (Some(tool(ToolKind::Pickaxe, 1)), vec!["any"]),
        (
            Some(tool(ToolKind::Pickaxe, 3)),
            vec!["any", "tier", "pick"],
        ),
    ] {
        let mut got = Vec::new();
        content
            .loot
            .draw(seam, held.as_ref(), &mut Dice::new(1), |stack| {
                got.push(stack.item);
            });
        let expected: Vec<_> = expected
            .iter()
            .map(|name| content.items.id(name).unwrap())
            .collect();
        assert_eq!(got, expected, "{held:?}");
    }
}
