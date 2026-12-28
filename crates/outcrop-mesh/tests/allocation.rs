//! Alone in its file, because the counting allocator serves the whole program.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use common::World;
use outcrop_mesh::{Scratch, SectionMesh, mesh_section};
use outcrop_types::{BiomeId, BlockState, COLUMN_AREA};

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

#[test]
fn a_warm_call_allocates_nothing() {
    let content = common::base_content();
    let registry = &content.blocks;
    let scenes = [
        common::wooded_hills(registry, 2),
        common::caves(registry, 2),
        common::sea(registry, 2),
        World::new(|_| BlockState::AIR),
        common::checkerboard(registry),
        common::harbour(registry, 2),
    ]
    .map(|world| {
        // Two biomes in stripes, so that every kind of tint is blended.
        let stripes: Arc<[_]> = (0..COLUMN_AREA)
            .map(|i| BiomeId((i / 7 % 2) as u8))
            .collect();
        let biomes = std::array::from_fn(|_| Arc::clone(&stripes));
        let tints = Arc::clone(content.biomes.tints());
        world.neighbourhood().with_biomes(biomes, tints)
    });
    let mut scratch = Scratch::default();
    let mut mesh = SectionMesh::default();
    let mut round = || {
        let before = ALLOCATIONS.get();
        let mut quads = 0;
        for around in &scenes {
            mesh_section(around, registry, &mut scratch, &mut mesh);
            quads += mesh.quad_count();
        }
        (ALLOCATIONS.get() - before, quads)
    };
    let (cold, quads) = round();
    // Otherwise the counter does not work.
    assert!(cold > 0);
    assert_eq!(round(), (0, quads));
}
