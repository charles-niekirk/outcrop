//! What is over the hotbar: the bars, and the name of what has just been taken in the hand.

mod common;

use common::{packs, ui};
use outcrop_content::Content;
use outcrop_protocol::Vitals;
use outcrop_types::{ItemId, ItemStack};
use outcrop_ui::{Hud, Lang, Quad, ScreenCtx, ScreenStack, screens::inventory::Catalog};

fn overlap(a: &Quad, b: &Quad) -> bool {
    (0..2).all(|i| a.min[i] < b.min[i] + b.size[i] && b.min[i] < a.min[i] + a.size[i])
}

#[test]
fn the_name_of_what_is_held_covers_neither_the_bars_nor_the_slots() {
    for size in [(400, 240), (1280, 720), (2560, 1440)] {
        let mut ui = ui(size);
        let mut screens = ScreenStack::new();
        let mut draw = |hud: &mut Hud| {
            screens.frame(&mut ui, &mut ScreenCtx::default());
            hud.draw(&mut ui);
            ui.draw_list().quads().to_vec()
        };
        // All that there can be, with the bubbles of air and a meal under way.
        let mut hud = Hud::default();
        hud.vitals = Some(Vitals {
            health: 7,
            food: 13,
            air: 9,
            burning: false,
        });
        hud.eating = Some(0.5);
        let without = draw(&mut hud);
        hud.held_name.update(0, None, "", 0.0);
        (hud.held_name).update(1, Some(ItemId(1)), "Starstone pickaxe", 0.0);
        let with = draw(&mut hud);
        let name = &with[without.len()..];
        assert!(!name.is_empty());
        for letter in name {
            for other in &without {
                let (at, of) = ((letter.min, letter.size), (other.min, other.size));
                assert!(!overlap(letter, other), "{size:?}: {at:?} on {of:?}");
            }
        }
    }
}

#[test]
fn only_a_worn_tool_has_a_bar_and_it_tells_how_much_is_left() {
    let content = Content::load(&packs()).unwrap();
    let lang = Lang::load(&packs(), "en").unwrap();
    let catalog = Catalog::new(&content, &lang, |_| true);
    let wear = |name: &str, damage: u16| {
        let item = content.items.id(name).unwrap();
        let mut stack = ItemStack::new(item, 1).unwrap();
        stack.damage = damage;
        let slot = catalog.slot(Some(stack));
        assert_eq!(slot.wear, catalog.wear(Some(stack)));
        slot.wear
    };
    assert_eq!(wear("wood_pickaxe", 0), 0);
    // Once used it shows, and a tool that lasts long has to be used more for the same bar.
    assert!(wear("wood_pickaxe", 1) > wear("iron_pickaxe", 1));
    assert!(wear("iron_pickaxe", 1) > 0);
    assert_eq!(wear("wood_pickaxe", 32), 127);
    assert_eq!(wear("wood_pickaxe", 63), 251);
    // A pack that lowers what a tool stands does not make an old one look unused.
    assert_eq!(wear("wood_pickaxe", 1000), 254);
    assert_eq!(wear("dirt", 5), 0);
    assert_eq!(catalog.wear(None), 0);
}
