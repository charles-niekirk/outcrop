//! Alone in its file, because the counting allocator serves the whole program.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use common::{camera, content, solid, square, terrain};
use glam::DVec3;
use outcrop_client::{Action, ActionState, ClientWorld, Fly, MeshSink};
use outcrop_jobs::JobPool;
use outcrop_mesh::{FaceLinks, SectionMesh};
use outcrop_types::{BlockState, LocalPos, SectionPos};

thread_local! {
    /// Per thread: this is about the main thread.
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

/// Counts uploads and keeps nothing.
struct Counter(usize);

impl MeshSink for Counter {
    fn upload(&mut self, _: SectionPos, _: &SectionMesh) {
        self.0 += 1;
    }

    fn set_links(&mut self, _: SectionPos, _: FaceLinks) {}

    fn remove(&mut self, _: SectionPos) {}
}

#[test]
fn frames_without_news_allocate_nothing_and_a_mesh_only_its_job() {
    let content = content();
    let jobs = Arc::new(JobPool::new(2).unwrap());
    let mut world = ClientWorld::new(Arc::clone(&content), jobs);
    let mut sink = Counter(0);
    let column = terrain(&content);
    square(2).for_each(|pos| world.load(column(pos)));
    let camera = camera(DVec3::new(16.0, 90.0, 16.0));
    let mut settle = |world: &mut ClientWorld| {
        sink.0 = 0;
        while !world.is_meshed() {
            world.start_meshes(&camera);
            world.wait_for_meshes(&mut sink);
        }
        sink.0
    };
    settle(&mut world);

    let mut fly = Fly::default();
    let mut actions = ActionState::default();
    actions.press(Action::MoveForward);
    let before = ALLOCATIONS.get();
    for _ in 0..100 {
        fly.update(&actions, 0.01);
        world.start_meshes(&camera);
        world.wait_for_meshes(&mut Counter(0));
        world.finish_meshes(&mut Counter(0));
    }
    assert_eq!(ALLOCATIONS.get() - before, 0);

    // Changes on a corner, which eight sections see.
    let blocks = [solid(&content), BlockState::AIR].map(|state| [(LocalPos::new(0, 0, 0), state)]);
    let mut change = |i: usize| {
        let before = ALLOCATIONS.get();
        world.set_blocks(SectionPos::new(0, 3, 0), &blocks[i % 2]);
        let meshes = settle(&mut world);
        (ALLOCATIONS.get() - before, meshes)
    };
    (0..8).for_each(|i| _ = change(i));
    let (allocations, meshes) = change(0);
    // The job pool boxes each job and its token.
    assert!(meshes > 1);
    assert!(allocations <= 2 * 8, "{allocations} for {meshes} meshes");
}
