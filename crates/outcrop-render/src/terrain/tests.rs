//! Tests that need to see inside [`Terrain`]. Pictures are compared in `tests/terrain.rs`.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    path::Path,
};

use glam::DVec3;
use outcrop_mesh::QuadFields;
use outcrop_types::Direction;

use super::*;
use crate::{Camera, FrameInput, Gpu, Image, Offscreen, Renderer, testing};

thread_local! {
    /// Per thread, so that tests running side by side do not count each other's.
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

const SIZE: (u32, u32) = (128, 80);

/// `count` quads in each direction of the first two layers, side by side.
fn mesh(count: u32, seed: u32) -> SectionMesh {
    let mut mesh = SectionMesh::default();
    for face in Direction::ALL {
        for i in 0..count {
            let place = i + seed;
            let quad = Quad::new(&QuadFields {
                face,
                block: [place % 32, place / 32 % 32, (place * 7) % 32],
                width: 1,
                height: 1,
                texture: outcrop_content::TextureId((place % 20) as u16),
                tint: 0,
                ao: [3; 4],
                light: [outcrop_world::Light::FULL_SKY; 4],
            });
            mesh.opaque[face.index()].push(quad);
            mesh.cutout[face.index()].push(quad);
        }
    }
    mesh
}

fn camera() -> Camera {
    Camera {
        position: DVec3::new(16.0, 40.0, 100.0),
        yaw: 0.2,
        pitch: -0.3,
        fov_y: 1.2,
        aspect: SIZE.0 as f32 / SIZE.1 as f32,
    }
}

fn renderer(gpu: &Gpu, page_quads: u32, origins: u32) -> Renderer {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    let content = Content::load(std::slice::from_ref(&pack)).unwrap();
    let mut renderer = Renderer::new(gpu, Offscreen::FORMAT, SIZE);
    let terrain = Terrain::with_sizes(&renderer.setup(), &content, &[pack], page_quads, origins);
    let terrain = terrain.unwrap();
    let translucent = terrain.translucent(&renderer.setup());
    renderer.add(terrain);
    renderer.add(translucent);
    renderer
}

fn positions(count: i32) -> impl Iterator<Item = SectionPos> {
    (0..count).map(|i| SectionPos::new(i % 5 - 2, i / 5 % 3 - 1, -(i / 15)))
}

fn draw(gpu: &Gpu, renderer: &mut Renderer) -> Image {
    let target = Offscreen::new(gpu, SIZE.0, SIZE.1);
    renderer.render(target.view(), &FrameInput::new(camera()));
    target.read(gpu).unwrap()
}

/// With tiny buffers, so that there are many pages, the buffer of origins grows several times,
/// and one mesh is larger than a page.
#[test]
fn how_the_buffers_are_cut_up_does_not_change_the_picture() {
    let Some(gpu) = testing::gpu() else { return };
    let [usual, tiny] = [(1 << 20, ORIGINS), (500, 2)].map(|(page_quads, origins)| {
        let mut renderer = renderer(&gpu, page_quads, origins);
        for (i, pos) in positions(45).enumerate() {
            let terrain: &mut Terrain = renderer.pass_mut().unwrap();
            let size = if i == 7 { 90 } else { 10 + i as u32 % 20 };
            terrain.upload(pos, &mesh(size, i as u32));
            if i % 9 == 0 {
                // Spread over several frames, so that some of it is already there.
                draw(&gpu, &mut renderer);
            }
        }
        let image = draw(&gpu, &mut renderer);
        let terrain: &mut Terrain = renderer.pass_mut().unwrap();
        (image, terrain.pages.len(), terrain.origins.size())
    });
    assert_eq!((usual.1, usual.2), (1, u64::from(ORIGINS) * ORIGIN_BYTES));
    assert!(tiny.1 > 5 && tiny.2 >= 45 * ORIGIN_BYTES);
    assert_eq!(testing::differing_pixels(&usual.0, &tiny.0, 0), 0.0);
}

/// More quads in one direction than 16-bit indices reach.
#[test]
fn a_huge_section_takes_several_draws() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = renderer(&gpu, 1 << 20, ORIGINS);
    let quad = mesh(1, 0).opaque[Direction::Up.index()][0];
    let mut huge = SectionMesh::default();
    huge.opaque[Direction::Up.index()] = vec![quad; 2 * DRAW_QUADS as usize + 5];
    let terrain: &mut Terrain = renderer.pass_mut().unwrap();
    terrain.upload(SectionPos::default(), &huge);
    draw(&gpu, &mut renderer);
    let terrain: &mut Terrain = renderer.pass_mut().unwrap();
    let draws = &terrain.pages[0].draws[0];
    let counts: Vec<_> = draws.iter().map(|draw| draw.index_count / 6).collect();
    assert_eq!(counts, [DRAW_QUADS, DRAW_QUADS, 5]);
    let starts: Vec<_> = draws.iter().map(|draw| draw.base_vertex / 4).collect();
    assert_eq!(starts, [0, DRAW_QUADS as i32, 2 * DRAW_QUADS as i32]);
}

/// All that is ours: taking in meshes, handing them on, culling, sorting and listing draws.
#[test]
fn a_warm_frame_allocates_nothing() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = renderer(&gpu, 1 << 20, ORIGINS);
    let terrain: &mut Terrain = renderer.pass_mut().unwrap();
    let meshes = [mesh(30, 1), mesh(60, 2), SectionMesh::default()];
    let camera = camera();
    // The pages that `transfer` would make, without their GPU calls.
    for pos in positions(300) {
        terrain.upload(pos, &meshes[0]);
    }
    renderer.render(
        Offscreen::new(&gpu, SIZE.0, SIZE.1).view(),
        &FrameInput::new(camera),
    );
    let terrain: &mut Terrain = renderer.pass_mut().unwrap();
    // Rock here and there, for the walk to go round.
    for pos in positions(300).step_by(7) {
        terrain.set_links(SectionPos::new(pos.x, pos.y + 4, pos.z), FaceLinks::NONE);
    }

    let mut frame = |i: usize| {
        let before = ALLOCATIONS.get();
        // Sections change, go and come back.
        for (k, pos) in positions(300).enumerate().skip(i % 10).step_by(10) {
            terrain.upload(pos, &meshes[(i / 10 + k) % 3]);
        }
        terrain.store.begin_frame();
        let bytes = terrain.store.transfer(u64::MAX, |_| ());
        // A walk in every frame.
        terrain.rest = Rest::default();
        terrain.list_draws(camera.position, &camera.frustum());
        assert!(bytes > 0 && terrain.stats.draws > 100);
        ALLOCATIONS.get() - before
    };
    let cold: usize = (0..200).map(&mut frame).sum();
    assert!(cold > 0, "or the counter does not work");
    let warm: usize = (200..400).map(&mut frame).sum();
    assert_eq!(warm, 0);
}

/// A walk that finds little is not repeated for a while, unless the eye moves on.
#[test]
fn the_walk_rests_while_it_finds_little() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = renderer(&gpu, 1 << 20, ORIGINS);
    let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
    let frame = |renderer: &mut Renderer, camera: Camera| {
        renderer.render(target.view(), &FrameInput::new(camera));
        renderer.pass_mut::<Terrain>().unwrap().stats()
    };
    let eye = Camera {
        position: DVec3::new(16.0, 16.0, 100.0),
        yaw: 0.0,
        pitch: 0.0,
        ..camera()
    };
    // Two walls of sections across the view, with room for rock between them and the eye.
    let terrain: &mut Terrain = renderer.pass_mut().unwrap();
    for x in -3..=3 {
        for z in [-2, -1] {
            terrain.upload(SectionPos::new(x, 0, z), &mesh(5, 1));
        }
    }
    // One behind the eye, so that the walk has the whole way from the eye to the walls.
    terrain.upload(SectionPos::new(0, 0, 5), &mesh(5, 1));

    let open = frame(&mut renderer, eye);
    assert!(open.walked && open.visible_sections > 4);
    assert_eq!((open.culled_sections, open.resting), (0, Some(0)));
    for _ in 0..cull::REST {
        let stats = frame(&mut renderer, eye);
        assert!(!stats.walked && stats.resting == Some(0));
        assert_eq!(stats.draws, open.draws);
    }
    assert!(frame(&mut renderer, eye).walked);
    assert!(!frame(&mut renderer, eye).walked);

    // So does asking for it.
    renderer.pass_mut::<Terrain>().unwrap().end_rest();
    assert!(frame(&mut renderer, eye).walked);
    assert!(!frame(&mut renderer, eye).walked);

    // Another section ends the rest.
    let moved = Camera {
        position: eye.position + DVec3::new(0.0, 0.0, 32.0),
        ..eye
    };
    assert!(frame(&mut renderer, moved).walked);
    assert!(!frame(&mut renderer, moved).walked);

    // Rock in front of everything. The rest runs out first, then every frame walks.
    let terrain: &mut Terrain = renderer.pass_mut().unwrap();
    for x in -8..=8 {
        for y in -8..=8 {
            terrain.set_links(SectionPos::new(x, y, 1), FaceLinks::NONE);
        }
    }
    for _ in 0..cull::REST - 1 {
        assert!(!frame(&mut renderer, moved).walked);
    }
    for _ in 0..3 {
        let stats = frame(&mut renderer, moved);
        assert!(stats.walked && stats.resting.is_none());
        assert!(stats.culled_sections > 4 && stats.visible_sections == 0);
    }

    // The debug view walks in every frame, and the usual one walks at once after it.
    let terrain: &mut Terrain = renderer.pass_mut().unwrap();
    for x in -8..=8 {
        for y in -8..=8 {
            terrain.set_links(SectionPos::new(x, y, 1), FaceLinks::ALL);
        }
    }
    assert!(frame(&mut renderer, moved).walked);
    assert!(!frame(&mut renderer, moved).walked);
    for (view, walks) in [(CullingView::ShowCulled, true), (CullingView::Off, false)] {
        let terrain: &mut Terrain = renderer.pass_mut().unwrap();
        terrain.set_culling_view(view);
        for _ in 0..3 {
            let stats = frame(&mut renderer, moved);
            assert_eq!((stats.walked, stats.resting), (walks, None));
        }
    }
    let terrain: &mut Terrain = renderer.pass_mut().unwrap();
    terrain.set_culling_view(CullingView::On);
    assert!(frame(&mut renderer, moved).walked);
}

/// Whatever the size of the meshes: a section can have far more quads than most do.
#[test]
fn large_meshes_reuse_their_buffers() {
    let mut store = Store::new(1 << 20);
    let meshes = [mesh(5, 1), mesh(2000, 2), mesh(40, 3), mesh(900, 4)];
    let mut frame = |i: usize| {
        let before = ALLOCATIONS.get();
        for (k, pos) in positions(20).enumerate() {
            store.upload(pos, &meshes[(i + k) % meshes.len()]);
        }
        store.begin_frame();
        assert!(store.transfer(u64::MAX, |_| ()) > 0);
        ALLOCATIONS.get() - before
    };
    let cold: usize = (0..50).map(&mut frame).sum();
    assert!(cold > 0, "or the counter does not work");
    let warm: usize = (50..100).map(&mut frame).sum();
    assert_eq!(warm, 0);
}

/// What `wgpu` allocates for a frame is its own affair, but it must not grow with the world.
#[test]
fn a_frame_costs_the_same_allocations_for_few_and_many_sections() {
    let Some(gpu) = testing::gpu() else { return };
    let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
    let [few, many] = [30, 300].map(|sections| {
        let mut renderer = renderer(&gpu, 1 << 20, ORIGINS);
        let terrain: &mut Terrain = renderer.pass_mut().unwrap();
        for pos in positions(sections) {
            terrain.upload(pos, &mesh(30, 1));
        }
        let mut frame = || {
            let before = ALLOCATIONS.get();
            renderer.render(target.view(), &FrameInput::new(camera()));
            let allocations = ALLOCATIONS.get() - before;
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
            allocations
        };
        for _ in 0..20 {
            frame();
        }
        (0..20).map(|_| frame()).max().unwrap()
    });
    eprintln!("allocations in a frame: {few} for 30 sections, {many} for 300");
    assert!(many <= few + 20, "{few} for 30 sections, {many} for 300");
}
