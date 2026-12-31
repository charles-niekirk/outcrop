//! Alone in its file, because the counting allocator serves the whole program.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::{TestClient, config, content, settle};
use glam::DVec3;
use outcrop_protocol::{ClientMsg, ColumnGenerator, InventoryAction, Slot};
use outcrop_sim::{Sim, TransportKind};
use outcrop_types::{BlockPos, ColumnPos, ItemStack};
use outcrop_world::{Column, ColumnStage};

thread_local! {
    /// Per thread: this is about the sim thread.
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

/// One layer of stone.
struct Flat;

impl ColumnGenerator for Flat {
    fn generate(&self, pos: ColumnPos) -> Column {
        let stone = content().blocks.state("stone").unwrap();
        let mut column = Column::empty(pos);
        let origin = pos.section(0).origin();
        for i in 0..32 * 32 {
            column.set(
                BlockPos::new(origin.x + i % 32, 63, origin.z + i / 32),
                stone,
            );
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(8, 64, 8)
    }

    fn version(&self) -> u32 {
        1
    }
}

#[test]
fn ticks_with_items_at_rest_allocate_nothing() {
    let mut sim = Sim::new(config(Flat, TransportKind::Local)).unwrap();
    let mut client = TestClient::join(&mut sim, 1);
    settle(&mut sim, &mut client);
    let (to, mut seq) = (Slot::own(0), 0);
    // Too many of each to join.
    let most = ItemStack::new(content().items.id("coal").unwrap(), 64);
    for i in 0..30 {
        let x = 4.5 + f64::from(i % 6) * 3.0;
        client.move_to(DVec3::new(x, 70.0, 4.5 + f64::from(i / 6) * 3.0));
        for action in [
            InventoryAction::Create { to, stack: most },
            InventoryAction::Drop {
                from: to,
                count: 64,
            },
        ] {
            seq += 1;
            client.send(ClientMsg::InventoryAction { seq, action });
        }
        sim.tick();
    }
    // Until they lie still, and everything has its size.
    for _ in 0..200 {
        sim.tick();
        client.read();
    }
    assert_eq!(sim.dropped().len(), 30);
    let mut allocations = 0;
    // Short of the next periodic save, which may allocate, as may the test's own client.
    for _ in 0..100 {
        let before = ALLOCATIONS.get();
        sim.tick();
        allocations += ALLOCATIONS.get() - before;
        client.read();
    }
    assert_eq!(sim.dropped().len(), 30);
    assert_eq!(allocations, 0);
}
