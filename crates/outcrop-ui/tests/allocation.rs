//! Alone in its file, because the counting allocator serves the whole program.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::{DOWN, Full, ICON, RIGHT, UP, packs, run, ui};
use outcrop_content::Content;
use outcrop_protocol::Vitals;
use outcrop_types::{ItemId, ItemStack};
use outcrop_ui::{
    Hud, PointerButton, ScreenCtx, ScreenStack, Slot, Ui, UiEvent,
    gallery::Gallery,
    screens::inventory::{Catalog, Inventory},
};

thread_local! {
    /// Per thread, so that the test harness does not count.
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

fn count() {
    ALLOCATIONS.with(|n| n.set(n.get() + 1));
}

// SAFETY: every call goes to the system allocator unchanged. The counter is a thread-local without
// a destructor or lazy setup, so touching it does not allocate.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller keeps the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller keeps the contract of `alloc_zeroed`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        // SAFETY: the caller keeps the contract of `realloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller keeps the contract of `dealloc`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// What somebody does with a screen: the focus goes around, the pointer moves, clicks and
/// scrolls.
fn use_it(stack: &mut ScreenStack, ui: &mut Ui) -> usize {
    let before = ALLOCATIONS.get();
    let mut ctx = ScreenCtx::default();
    for i in 0..200 {
        ui.push([DOWN, DOWN, RIGHT, UP, UiEvent::Next][i % 5]);
        let (x, y) = (i as f32 * 12.0, i as f32 * 7.0);
        ui.push(UiEvent::Pointer { x, y });
        ui.push(UiEvent::Scroll(if i < 100 { -0.7 } else { 0.7 }));
        stack.frame(ui, &mut ctx);
    }
    ALLOCATIONS.get() - before
}

#[test]
fn a_warm_screen_allocates_nothing() {
    for full in [true, false] {
        let mut ui = ui((2560, 1440));
        let mut stack = ScreenStack::new();
        if full {
            stack.push(Full::default());
        } else {
            stack.push(Gallery::new(vec![ICON; 14]));
        }
        // Otherwise the counter does not work.
        assert!(use_it(&mut stack, &mut ui) > 0);
        run(&mut stack, &mut ui);
        assert!(ui.draw_list().quads().len() > 500);
        assert_eq!(use_it(&mut stack, &mut ui), 0, "full: {full}");
    }
}

/// Alone on the screen, with the first slot looking like the others.
#[test]
fn the_view_of_the_world_shows_nine_slots_and_allocates_nothing() {
    let mut ui = ui((1280, 720));
    let (mut stack, mut hud) = (ScreenStack::new(), Hud::default());
    // With every bar, and a meal under way.
    hud.vitals = Some(Vitals {
        health: 7,
        food: 13,
        air: 9,
        burning: true,
    });
    hud.eating = Some(0.5);
    let mut frame = |held: usize| {
        for (i, slot) in hud.hotbar.iter_mut().enumerate() {
            *slot = Slot {
                icon: Some(ICON),
                count: 64,
                selected: i == held,
                wear: 100,
            };
        }
        stack.frame(&mut ui, &mut ScreenCtx::default());
        hud.draw(&mut ui);
        ui.draw_list().quads().len()
    };
    let shown = frame(0);
    // What an empty screen draws is gone, and nothing is added from frame to frame.
    assert!(shown > 9 * 10);
    frame(1);
    let before = ALLOCATIONS.get();
    for held in 0..9 {
        assert_eq!(frame(held), shown);
    }
    assert_eq!(ALLOCATIONS.get(), before);
}

/// The panel of letters is drawn while the text of the field is at hand.
#[test]
fn picking_letters_allocates_nothing() {
    let mut ui = ui((1280, 720));
    ui.set_keyboard(false);
    let mut stack = ScreenStack::new();
    let name = String::with_capacity(64);
    stack.push(Gallery {
        name,
        ..Gallery::new(vec![])
    });
    // From the first button to the field, which is above the last line of controls.
    (0..5).for_each(|_| ui.push(DOWN));
    ui.push(UiEvent::Confirm);
    run(&mut stack, &mut ui);
    assert!(ui.text_area().is_some());
    let round = |stack: &mut ScreenStack, ui: &mut Ui| {
        let before = ALLOCATIONS.get();
        for event in [DOWN, RIGHT, UiEvent::Confirm, UP, UiEvent::Confirm] {
            ui.push(event);
            stack.frame(ui, &mut ScreenCtx::default());
        }
        ALLOCATIONS.get() - before
    };
    round(&mut stack, &mut ui);
    round(&mut stack, &mut ui);
    assert_eq!(round(&mut stack, &mut ui), 0);
    ui.push(UiEvent::Press(PointerButton::Primary));
    run(&mut stack, &mut ui);
}

/// The inventory in both its forms, with and without a stack on the pointer while that moves over
/// the slots, and a name over the hotbar that comes and goes.
#[test]
fn the_inventory_and_the_name_over_the_hotbar_allocate_nothing() {
    let content = Content::load(&packs()).expect("the base pack");
    for creative in [false, true] {
        let mut ui = ui((1280, 720));
        let mut ctx = ScreenCtx::default();
        ctx.items.catalog = Catalog::new(&content, ui.lang(), |_| true);
        ctx.items.catalog.set_icons(3, |_| Some(ICON));
        ctx.items.creative = creative;
        ctx.items.throw_key = "Q".into();
        let stack = ItemStack::new(ItemId(0), 7);
        ctx.items.own.hotbar = [stack; 9];
        let (mut screens, mut hud) = (ScreenStack::new(), Hud::default());
        screens.push(Inventory::default());
        let mut round = || {
            let before = ALLOCATIONS.get();
            for i in 0..200_u16 {
                ctx.items.own.cursor = stack.filter(|_| i >= 100);
                ui.push([DOWN, DOWN, RIGHT, UP, UiEvent::Next][usize::from(i % 5)]);
                let (x, y) = (f32::from(i % 40) * 30.0, f32::from(i / 40) * 90.0 + 80.0);
                ui.push(UiEvent::Pointer { x, y });
                ui.push(UiEvent::Scroll(if i < 100 { -0.7 } else { 0.7 }));
                screens.frame(&mut ui, &mut ctx);
                let held = (i % 3) as u8;
                let name = ctx.items.catalog.name(ItemId(u16::from(held)));
                (hud.held_name).update(held, Some(ItemId(u16::from(held))), name, 0.02);
                hud.draw(&mut ui);
            }
            ALLOCATIONS.get() - before
        };
        round();
        round();
        assert_eq!(round(), 0, "creative: {creative}");
    }
}
