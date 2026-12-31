//! Alone in its file, because the counting allocator serves the whole program.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use common::{camera, content, solid, square, terrain};
use glam::DVec3;
use outcrop_audio::{Listener, Loop, SoundId, Speaker};
use outcrop_client::{
    Action, ActionState, Client, ClientWorld, Fly, MeshSink, Soundscape, ViewDistance,
};
use outcrop_jobs::JobPool;
use outcrop_mesh::{FaceLinks, SectionMesh};
use outcrop_protocol::{
    ClientMsg, ClientTransport, DroppedItem, DroppedItems, PROTOCOL_VERSION, ServerMsg,
};
use outcrop_types::{
    BlockState, EntityId, GameMode, ItemId, ItemStack, LocalPos, PlayerId, Result, SectionPos,
    WorldTime,
};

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

/// Ears that take everything and keep nothing.
struct Deaf;

impl Speaker for Deaf {
    fn listen(&mut self, _: Listener) {}

    fn play_at(&mut self, _: SoundId, _: Option<DVec3>, _: f32) {}

    fn set_loop(&mut self, _: Loop, _: f32, _: Option<DVec3>) {}
}

/// A server that says where the player is, and takes whatever is said after that.
struct Sink(Option<ServerMsg>);

impl ClientTransport for Sink {
    fn send(&mut self, _: ClientMsg) -> Result<()> {
        Ok(())
    }

    fn try_recv(&mut self) -> Result<Option<ServerMsg>> {
        Ok(self.0.take())
    }
}

#[test]
fn walking_and_telling_the_server_allocate_nothing() {
    let content = content();
    let jobs = Arc::new(JobPool::new(1).unwrap());
    let welcome = ServerMsg::Welcome {
        protocol: PROTOCOL_VERSION,
        player: PlayerId(1),
        position: DVec3::new(16.0, 100.0, 16.0),
        yaw: 0.0,
        pitch: 0.0,
        game_mode: GameMode::Creative,
        time: WorldTime(0),
    };
    let transport = Box::new(Sink(Some(welcome)));
    let view = ViewDistance::new(2);
    let mut client = Client::join(transport, Arc::clone(&content), jobs, view).unwrap();
    client.receive(&mut Counter(0), None).unwrap();
    let column = terrain(&content);
    square(2).for_each(|pos| client.world.load(column(pos)));
    client.player.set_flying(false);

    let mut actions = ActionState::default();
    actions.press(Action::MoveForward);
    actions.press(Action::Jump);
    let mut soundscape = Soundscape::new(Arc::clone(&content));
    let mut walk = |frames: u32| {
        for _ in 0..frames {
            client.steer(&actions, 1.0 / 60.0);
            soundscape.update(&mut client, 1.0 / 60.0, &mut Deaf);
            client.send_move().unwrap();
        }
        client.player.position
    };
    // Falls to the ground, and fills the history.
    let start = walk(400);
    let before = ALLOCATIONS.get();
    let end = walk(300);
    assert_eq!(ALLOCATIONS.get() - before, 0);
    assert_ne!(start, end);
}

#[test]
fn items_at_rest_allocate_nothing() {
    let content = content();
    let jobs = Arc::new(JobPool::new(1).unwrap());
    let items = (0..200_u16).map(|i| DroppedItem {
        id: EntityId(u64::from(i) + 1),
        stack: ItemStack::new(ItemId(i % 50), 3).unwrap(),
        position: DVec3::new(f64::from(i % 20), 90.0, f64::from(i / 20)),
    });
    let news = DroppedItems {
        seen: items.collect(),
        gone: Vec::new(),
    };
    let transport = Box::new(Sink(Some(ServerMsg::DroppedItems(Arc::new(news)))));
    let view = ViewDistance::new(2);
    let mut client = Client::join(transport, content, jobs, view).unwrap();
    client.receive(&mut Counter(0), None).unwrap();
    let mut frames = |count: u32| {
        for _ in 0..count {
            client.receive(&mut Counter(0), None).unwrap();
            client.advance_time(1.0 / 60.0);
            assert_eq!(client.lying().filter(|item| item.count == 3).count(), 200);
        }
    };
    frames(2);
    let before = ALLOCATIONS.get();
    frames(100);
    assert_eq!(ALLOCATIONS.get() - before, 0);
}
