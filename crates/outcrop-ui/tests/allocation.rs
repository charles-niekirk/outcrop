//! Alone in its file, because the counting allocator serves the whole program.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::{DOWN, Full, ICON, RIGHT, UP, run, ui};
use outcrop_ui::{PointerButton, ScreenCtx, ScreenStack, Ui, UiEvent, gallery::Gallery};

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
