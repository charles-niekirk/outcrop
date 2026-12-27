//! What terrain costs per frame on the CPU and the GPU.
//!
//! ```text
//! cargo bench -p outcrop-render --bench terrain -- [--scene synthetic|world|ocean|coast] [--draws multi|single]
//! ```
//!
//! `synthetic` has 5,000 visible sections with 10 million quads, and as many sections behind the
//! camera. `world` is generated terrain at a view radius of 16 sections. `ocean` is water as far as
//! one sees, with a tower of glass or ice in every fourth section, and the camera flies over it, so
//! that blended faces have to be sorted again and again. `coast` is the same over an uneven floor
//! that comes close to the surface everywhere, so that its water has a face for almost every block.

#[path = "../tests/common/mod.rs"]
mod common;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use clap::{Parser, ValueEnum};
use common::{base_content, mesh_of, state, terrain};
use glam::DVec3;
use outcrop_content::Content;
use outcrop_mesh::{Neighbourhood, Scratch, SectionMesh, mesh_section};
use outcrop_protocol::ColumnGenerator as _;
use outcrop_render::{
    Camera, Fog, FrameInput, Gpu, Offscreen, Renderer, TerrainStats, Translucent, TranslucentStats,
    wgpu,
};
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, LocalPos, MIN_SECTION_Y, SECTIONS_PER_COLUMN, SectionPos,
};
use outcrop_world::{Column, Light, LightSection};
use outcrop_worldgen::TerrainGenerator;

const VISIBLE_SECTIONS: usize = 5000;
const QUADS: usize = 10_000_000;
const RADIUS: i32 = 16;

#[derive(Debug, Parser)]
struct Args {
    /// All unless given.
    #[arg(long)]
    scene: Option<Scene>,
    /// Both unless given.
    #[arg(long)]
    draws: Option<Draws>,
    #[arg(long, default_value_t = 200)]
    frames: usize,
    /// Writes a picture of each scene to this folder. Cargo runs benchmarks in the crate's own
    /// folder, so give a full path.
    #[arg(long)]
    screenshots: Option<PathBuf>,
    /// Passed by `cargo bench`.
    #[arg(long, hide = true)]
    bench: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, ValueEnum)]
enum Scene {
    Synthetic,
    World,
    Ocean,
    Coast,
}

#[derive(Clone, Copy, Debug, PartialEq, ValueEnum)]
enum Draws {
    Multi,
    Single,
}

const SIZE: (u32, u32) = (2560, 1440);

fn main() {
    let args = Args::parse();
    let gpu = Gpu::headless().expect("a graphics adapter");
    println!("{}, {}×{}", gpu.describe(), SIZE.0, SIZE.1);
    let content = base_content();
    for scene in [Scene::Synthetic, Scene::World, Scene::Ocean, Scene::Coast] {
        if args.scene.is_some_and(|only| only != scene) {
            continue;
        }
        let (camera, meshes) = match scene {
            Scene::Synthetic => synthetic(&content),
            Scene::World => world(&content),
            Scene::Ocean => ocean(&content, false),
            Scene::Coast => ocean(&content, true),
        };
        println!("\n{scene:?}");
        let mut renderer = common::renderer(&gpu, &content, SIZE);
        let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
        let frame = FrameInput {
            fog: Fog {
                start: (RADIUS * 32) as f32 * 0.6,
                end: (RADIUS * 32) as f32,
                ..Fog::default()
            },
            ..FrameInput::new(camera)
        };
        load(&gpu, &mut renderer, &target, &frame, &meshes);
        drop(meshes);
        for draws in [Draws::Multi, Draws::Single] {
            if args.draws.is_some_and(|only| only != draws) {
                continue;
            }
            terrain(&mut renderer).set_multi_draw(draws == Draws::Multi);
            // 40 blocks a second at 60 frames a second.
            let step = if matches!(scene, Scene::Ocean | Scene::Coast) {
                0.67
            } else {
                0.0
            };
            measure(
                &gpu,
                &mut renderer,
                &target,
                &frame,
                draws,
                args.frames,
                step,
            );
        }
        if let Some(folder) = &args.screenshots {
            let image = target.read(&gpu).expect("read back");
            let path = folder.join(format!("{scene:?}.png").to_lowercase());
            image.save_png(path).expect("write the picture");
        }
    }
}

fn wait(gpu: &Gpu) {
    let done = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    done.expect("the GPU finishes");
}

/// Uploads with the default budget, and says what the frames cost that used it up.
fn load(
    gpu: &Gpu,
    renderer: &mut Renderer,
    target: &Offscreen,
    frame: &FrameInput<'_>,
    meshes: &[(SectionPos, SectionMesh)],
) {
    for (pos, mesh) in meshes {
        terrain(renderer).upload(*pos, mesh);
    }
    let mut full = vec![];
    loop {
        let stats = renderer.render(target.view(), frame);
        wait(gpu);
        let terrain = terrain(renderer).stats();
        if terrain.waiting == 0 {
            break;
        }
        full.push(stats.cpu);
    }
    if !full.is_empty() {
        println!("  uploading 8 MB a frame   render CPU {}", spread(full));
    }
}

fn measure(
    gpu: &Gpu,
    renderer: &mut Renderer,
    target: &Offscreen,
    frame: &FrameInput<'_>,
    draws: Draws,
    frames: usize,
    step: f64,
) {
    renderer.set_gpu_timing(true);
    let [mut prepare, mut blended, mut render, mut on_gpu] = [vec![], vec![], vec![], vec![]];
    let mut frame = *frame;
    let (mut sorted, mut waiting) = (0, 0);
    // The first order of everything, which takes a while.
    for _ in 0..500 {
        renderer.render(target.view(), &frame);
        wait(gpu);
        let pass: &mut Translucent = renderer.pass_mut().expect("was added");
        if pass.stats().sorted == 0 {
            break;
        }
    }
    for i in 0..frames + 20 {
        frame.camera.position += DVec3::new(0.3, 0.02, -1.0) * step;
        let stats = renderer.render(target.view(), &frame);
        // One frame at a time, so that the CPU's time holds no waiting.
        wait(gpu);
        if i >= 20 {
            prepare.push(stats.passes.iter().map(|pass| pass.cpu).sum());
            let translucent = stats
                .passes
                .iter()
                .filter(|pass| pass.name == "translucent");
            blended.extend(translucent.map(|pass| pass.cpu));
            let pass: &mut Translucent = renderer.pass_mut().expect("was added");
            sorted += pass.stats().sorted;
            waiting = waiting.max(pass.stats().waiting);
            render.push(stats.cpu);
            on_gpu.extend(stats.gpu);
        }
    }
    let TerrainStats {
        sections,
        quads,
        visible_sections,
        draws: draw_count,
        drawn_quads,
        buffer_bytes,
        ..
    } = terrain(renderer).stats();
    println!(
        "  {draws:?}: {visible_sections} of {sections} sections visible, {draw_count} draws, \
         {drawn_quads} of {quads} quads drawn, {} MB of buffers",
        buffer_bytes >> 20
    );
    println!("    CPU, cull and call wgpu    {}", spread(prepare));
    println!("    CPU, sorted and drew blended {}", spread(blended));
    println!("    CPU, whole render call     {}", spread(render));
    println!("    GPU                        {}", spread(on_gpu));
    let pass: &mut Translucent = renderer.pass_mut().expect("was added");
    let TranslucentStats {
        sections, faces, ..
    } = pass.stats();
    println!(
        "    {faces} blended faces in {sections} sections, {:.1} sections sorted a frame, at most \
         {waiting} left waiting",
        sorted as f64 / frames as f64
    );
}

fn spread(mut times: Vec<Duration>) -> String {
    times.sort_unstable();
    let at = |share: f64| {
        let index = (times.len() as f64 * share) as usize;
        let time = times.get(index).copied().unwrap_or_default();
        time.as_secs_f64() * 1000.0
    };
    format!("p50 {:.3} ms, p99 {:.3} ms", at(0.5), at(0.99))
}

type Loaded = (Camera, Vec<(SectionPos, SectionMesh)>);

/// Copies of a few sections of very rough ground with some bushes, wherever the camera looks.
fn synthetic(content: &Content) -> Loaded {
    let registry = &content.blocks;
    let [grass, dirt, leaves] = ["grass_block", "dirt", "leaves"].map(|name| state(registry, name));
    let variants: Vec<SectionMesh> = (0..8_u32)
        .map(|seed| {
            let hash = |x: i32, z: i32| {
                let h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77);
                let h = h.wrapping_add(seed.wrapping_mul(0x3C6E_F372));
                ((h ^ h >> 15).wrapping_mul(0x2C1B_3C6D) >> 12) as i32
            };
            mesh_of(registry, SectionPos::default(), |BlockPos { x, y, z }| {
                let height =
                    12 + (x + z).rem_euclid(9) / 3 + i32::from(hash(x, z).rem_euclid(14) == 0);
                let bush = hash(x / 2, z / 2).rem_euclid(40) == 0;
                let block = match y - height {
                    ..0 => dirt,
                    0 => grass,
                    1..=2 if bush => leaves,
                    _ => BlockState::AIR,
                };
                (block, Light::FULL_SKY)
            })
        })
        .collect();

    let camera = common::camera(DVec3::new(16.0, 16.0, 16.0), 30.0, -8.0, SIZE);
    let frustum = camera.frustum();
    let mut around: Vec<SectionPos> = (-40..=40)
        .flat_map(|x| (-6..6).flat_map(move |y| (-40..=40).map(move |z| (x, y, z))))
        .map(|(x, y, z)| SectionPos::new(x, y, z))
        .collect();
    around.sort_by_key(|s| s.x * s.x + s.y * s.y + s.z * s.z);
    let (seen, hidden): (Vec<SectionPos>, Vec<_>) =
        around.into_iter().partition(|s| frustum.sees_section(*s));
    assert!(seen.len() >= VISIBLE_SECTIONS);

    let average = variants.iter().map(SectionMesh::quad_count).sum::<usize>() / variants.len();
    println!("a synthetic section has {average} quads");
    let mut quads = 0;
    let mut meshes = vec![];
    for (i, pos) in seen.into_iter().take(VISIBLE_SECTIONS).enumerate() {
        let mesh = &variants[i % variants.len()];
        quads += mesh.quad_count();
        meshes.push((pos, mesh.clone()));
    }
    assert!(quads >= QUADS, "only {quads} quads");
    // Only for culling to go through, so they need not fill memory.
    let mut small = SectionMesh::default();
    small.opaque[1].extend(variants[0].opaque[1].iter().take(50));
    let hidden = hidden.into_iter().take(VISIBLE_SECTIONS);
    meshes.extend(hidden.map(|pos| (pos, small.clone())));
    (camera, meshes)
}

/// Open water, 20 deep or `shallow`, with towers of panes.
fn ocean(content: &Content, shallow: bool) -> Loaded {
    let registry = &content.blocks;
    let [water, sand, glass, ice] =
        ["water", "sand", "glass", "ice"].map(|name| state(registry, name));
    let voxel = |at: BlockPos| {
        let (x, z) = (at.x.rem_euclid(64), at.z.rem_euclid(64));
        let pane = if at.x.div_euclid(64) % 2 == 0 {
            glass
        } else {
            ice
        };
        let tower = (4..12).contains(&x) && (4..12).contains(&z) && (x % 4 == 0 || z % 3 == 0);
        let wave = |c: i32, length: f64| (f64::from(c) / length).sin();
        let floor = if shallow {
            (-5.0 + 3.0 * wave(at.x, 9.0) + 3.0 * wave(at.z, 7.0)) as i32
        } else {
            -20
        };
        let block = match at.y {
            y if y < floor => sand,
            -6..14 if tower => pane,
            ..0 => water,
            _ => BlockState::AIR,
        };
        (block, Light::FULL_SKY)
    };
    let reach = RADIUS + 4;
    let positions: Vec<_> = (-reach..=reach)
        .flat_map(|x| (-reach..=reach).flat_map(move |z| [(x, -1, z), (x, 0, z)]))
        .map(|(x, y, z)| SectionPos::new(x, y, z))
        .collect();
    let meshes = parallel(&positions, |&pos| (pos, mesh_of(registry, pos, voxel)));
    let meshes = meshes.into_iter().filter(|(_, mesh)| !mesh.is_empty());
    let camera = common::camera(DVec3::new(9.3, 7.4, 70.0), 17.0, -8.0, SIZE);
    (camera, meshes.collect())
}

/// Runs `make` for all of `items` on several threads.
fn parallel<T: Sync, R: Send>(items: &[T], make: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let work = || {
        std::iter::from_fn(|| items.get(next.fetch_add(1, Ordering::Relaxed)))
            .map(&make)
            .collect::<Vec<_>>()
    };
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
        let done = threads.into_iter();
        done.flat_map(|t| t.join().expect("no panic")).collect()
    })
}

/// Terrain around the spawn point. The light falls straight down, as PR-201 is still to come.
fn world(content: &Arc<Content>) -> Loaded {
    let generator = TerrainGenerator::new(1, Arc::clone(content)).expect("a complete pack");
    let spawn = generator.spawn_point();
    let middle = spawn.column();
    let reach = RADIUS + 1;
    let positions: Vec<_> = (-reach..=reach)
        .flat_map(|z| (-reach..=reach).map(move |x| (x, z)))
        .map(|(x, z)| ColumnPos::new(middle.x + x, middle.z + z))
        .collect();
    let columns = parallel(&positions, |pos| lit(generator.generate(*pos)));
    let columns: std::collections::HashMap<_, _> = columns
        .into_iter()
        .map(|column| (column.pos, column))
        .collect();

    let sections: Vec<_> = positions
        .iter()
        .filter(|pos| (pos.x - middle.x).abs() <= RADIUS && (pos.z - middle.z).abs() <= RADIUS)
        .flat_map(|pos| (0..SECTIONS_PER_COLUMN).map(|i| pos.section(i)))
        .collect();
    let meshes = parallel(&sections, |&pos| {
        let around = Neighbourhood::gather(pos, |at| {
            let index = usize::try_from(at.y - MIN_SECTION_Y).ok()?;
            let column = columns.get(&ColumnPos::new(at.x, at.z))?;
            let section = column.sections.get(index)?;
            Some((Arc::clone(section), Arc::clone(&column.light[index])))
        });
        let mut mesh = SectionMesh::default();
        mesh_section(&around, &content.blocks, &mut Scratch::default(), &mut mesh);
        (pos, mesh)
    });
    let meshes = meshes.into_iter().filter(|(_, mesh)| !mesh.is_empty());
    let eye = spawn.min_corner() + DVec3::new(0.5, 24.0, 0.5);
    let camera = common::camera(eye, 40.0, -12.0, SIZE);
    (camera, meshes.collect())
}

fn lit(mut column: Column) -> Column {
    for i in 0..SECTIONS_PER_COLUMN {
        let origin = column.pos.section(i).origin();
        let mut light = LightSection::uniform(Light::FULL_SKY);
        for local in (0..outcrop_types::SECTION_VOLUME).filter_map(LocalPos::from_index) {
            let (x, z) = (origin.x + local.x() as i32, origin.z + local.z() as i32);
            let depth = column.height(x, z) - (origin.y + local.y() as i32);
            if depth >= 0 {
                light.set(local, Light::new((13 - 2 * depth).max(0) as u8, 0));
            }
        }
        light.compact();
        column.light[i] = Arc::new(light);
    }
    column
}
