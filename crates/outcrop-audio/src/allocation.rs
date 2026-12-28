//! Two threads must not allocate: the game's, in every frame, and the device's. The counting
//! allocator serves the whole program of these tests, but counts for each thread apart.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use glam::DVec3;
use kira::{AudioManager, AudioManagerSettings};
use outcrop_content::Material;

use crate::device::Pace;
use crate::probe::{Probe, mixer};
use crate::{AudioEngine, Command, Group, Listener, Loop, SoundId, Speaker};

thread_local! {
    static COUNTED: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

fn count() {
    COUNTED.with(|n| n.set(n.get() + 1));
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
        // Freeing can lock as much as allocating.
        count();
        // SAFETY: the caller keeps the contract of `dealloc`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn counted(work: impl FnOnce()) -> usize {
    let before = COUNTED.get();
    work();
    COUNTED.get() - before
}

#[test]
fn the_game_allocates_nothing_once_warm() {
    // With an audio thread that takes the messages in as they come, to a device that is none.
    let mut engine = AudioEngine::start(Vec::new(), Pace::default(), || {
        AudioManager::<Probe>::new(AudioManagerSettings::default())
    });
    let frame = |engine: &mut AudioEngine| {
        engine.listen(Listener::default());
        engine.play(SoundId::Step(Material::Grass), Some(DVec3::ONE));
        engine.set_loop(Loop::Water, 0.5, Some(DVec3::ONE));
        engine.set_volume(Group::Blocks, 0.5);
    };
    frame(&mut engine);
    let allocated = counted(|| (0..2000).for_each(|_| frame(&mut engine)));
    assert_eq!(allocated, 0);
}

#[test]
fn the_callback_of_the_device_neither_allocates_nor_frees() {
    let mut mixer = mixer();
    let mut samples = vec![0.0f32; 512];
    let mut callbacks = 0;
    // Sounds start, make room for others, follow the listener, loop and end.
    for i in 0..400 {
        let at = Some(DVec3::new(f64::from(i % 17) - 8.0, 0.0, -3.0));
        if i < 200 {
            let id = SoundId::Break(Material::Wood);
            mixer.handle(Command::Play { id, at, level: 1.0 });
        }
        let level = f32::from(u8::from(i % 100 < 60));
        let which = Loop::Cave;
        mixer.handle(Command::Loop { which, level, at });
        let position = DVec3::X * f64::from(i) * 0.05;
        mixer.handle(Command::Listen(Listener { position, yaw: 0.0 }));
        let card = Arc::clone(&mixer.backend().expect("it is open").card);
        card.with_renderer(|renderer| {
            callbacks += counted(|| {
                renderer.on_start_processing();
                renderer.process(&mut samples, 2);
            });
        });
    }
    assert_eq!(callbacks, 0);
}
