mod common;

use common::{Voxel, base_content, camera, draw, mesh_of, renderer, state, terrain};
use glam::{DVec3, Vec3};
use outcrop_content::{BlockRegistry, Content, TextureId, Tint};
use outcrop_mesh::{Quad, QuadFields, SectionMesh};
use outcrop_render::{
    Fog, FrameInput, Image, MovingBlock, MovingBlocks, Offscreen, Renderer, Terrain,
    testing::{self, Tolerance},
};
use outcrop_types::{BlockPos, BlockState, Direction, SectionPos};
use outcrop_world::Light;

const SIZE: (u32, u32) = (480, 300);

/// A yard with all that a section can show: walls whose fronts look in every direction, a roof
/// seen from below, steps and a pit for ambient occlusion, a tree, logs along each axis, water,
/// glass, and torchlight in a dark corner. Fits in x and z from -20 to 20, y from 0 to 14.
fn yard(registry: &BlockRegistry) -> impl Fn(BlockPos) -> Voxel {
    let state = |name| state(registry, name);
    let (grass, dirt, stone) = (state("grass_block"), state("dirt"), state("stone"));
    let (bricks, planks, sand) = (state("bricks"), state("planks"), state("sand"));
    let (water, glass, leaves) = (state("water"), state("glass"), state("leaves"));
    let logs = ["log[axis=y]", "log[axis=x]", "log[axis=z]"].map(state);
    let ore = state("iron_ore");
    move |BlockPos { x, y, z }| {
        let block = match (x, y, z) {
            // Beyond the yard, pillars that vanish in the fog.
            (_, 1..=6, _)
                if x.abs().max(z.abs()) > 22 && x.rem_euclid(8) < 2 && z.rem_euclid(8) < 2 =>
            {
                stone
            }
            // The pool and the pit.
            (-12..=-8, 0, -4..=2) => water,
            (-12..=-8, -1, -4..=2) => sand,
            (4..=6, -1 | 0, -3..=-1) => BlockState::AIR,
            (_, 0, _) => grass,
            (_, -3..0, _) => dirt,
            (_, ..-3, _) => stone,
            // Walls to the west and east, one with a window.
            (-18, 1..=6, -10..=10) => bricks,
            (18, 2..=4, -3..=3) => glass,
            (18, 1..=6, -10..=10) => planks,
            // Steps that go up to the north and down to the south.
            (-6..=6, 1..=4, -14..=-10) if y <= -9 - z => stone,
            (-6..=6, 1..=4, 10..=14) if y <= z - 9 => stone,
            // A roof over the eye, of grass, so that its underside shows dirt.
            (-3..=3, 9, -8..=8) => grass,
            (-3..=3, 10, -8..=8) if (x + z) % 3 == 0 => ore,
            // A tree to each side.
            (12 | -13, 1..=4, -8 | 8) => logs[0],
            (10..=14 | -15..=-11, 5..=7, -10..=-6 | 6..=10) if (x + y + z) % 7 != 0 => leaves,
            // Logs on the ground, along x and along z.
            (7..=10, 1, -6 | 6) => logs[1],
            (-6, 1, -8..=-5 | 5..=8) => logs[2],
            _ => BlockState::AIR,
        };
        // It gets dark behind the eastern wall, and a flame burns there.
        let shadow = if x >= 12 && y >= 1 {
            (x - 11).min(9) as u8
        } else {
            0
        };
        let flame = (x - 16).abs() + (y - 2).abs() + z.abs();
        let glow = 14_u8.saturating_sub(flame.min(14) as u8);
        (block, Light::new(15 - shadow, glow))
    }
}

/// The yard's sections, moved by `offset` sections.
fn yard_meshes(content: &Content, offset: SectionPos) -> Vec<(SectionPos, SectionMesh)> {
    let yard = yard(&content.blocks);
    let mut meshes = vec![];
    for x in -2..2 {
        for y in -1..1 {
            for z in -2..2 {
                let pos = SectionPos::new(x, y, z);
                let mesh = mesh_of(&content.blocks, pos, &yard);
                let to = SectionPos::new(x + offset.x, y + offset.y, z + offset.z);
                meshes.push((to, mesh));
            }
        }
    }
    meshes
}

fn show(renderer: &mut Renderer, meshes: &[(SectionPos, SectionMesh)]) {
    for (pos, mesh) in meshes {
        terrain(renderer).upload(*pos, mesh);
    }
}

fn frame(yaw: f32, pitch: f32) -> FrameInput<'static> {
    FrameInput {
        fog: Fog {
            start: 24.0,
            end: 60.0,
            ..Fog::default()
        },
        ..FrameInput::new(camera(DVec3::new(0.5, 4.6, 0.3), yaw, pitch, SIZE))
    }
}

/// Compares the yard, seen from its middle, with a golden image. Between them the views show
/// faces in all six directions. Each is a test of its own, so that CI reports, and uploads, every
/// view that differs and not only the first.
///
/// None looks straight along an axis: edges would lie along whole rows of pixels, and the least
/// difference between drivers would move all of a row.
fn yard_matches(golden: &str, yaw: f32, pitch: f32) {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut renderer = renderer(&gpu, &content, SIZE);
    show(&mut renderer, &yard_meshes(&content, SectionPos::default()));
    let image = draw(&gpu, &mut renderer, SIZE, &frame(yaw, pitch));
    let stats = terrain(&mut renderer).stats();
    assert_eq!(stats.waiting, 0);
    assert!(stats.visible_sections < stats.sections && stats.drawn_quads < stats.quads);
    testing::assert_golden(golden, &image, Tolerance::default());
}

#[test]
fn the_yard_to_the_north_matches_golden() {
    yard_matches("terrain_north", -12.0, -6.0);
}

#[test]
fn the_yard_to_the_south_matches_golden() {
    yard_matches("terrain_south", 195.0, 0.0);
}

#[test]
fn the_yard_to_the_east_matches_golden() {
    yard_matches("terrain_east", 83.0, -11.0);
}

#[test]
fn the_yard_to_the_west_matches_golden() {
    yard_matches("terrain_west", -83.0, -11.0);
}

/// Blocks outside of the grid: over the middle of a block and between two, in the light, in the
/// shade and by a lamp, tinted, and one that is about to disappear in a block of the terrain.
#[test]
fn moving_blocks_match_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, SIZE);
    let terrain = Terrain::new(&renderer.setup(), &content, &common::packs()).unwrap();
    let moving = terrain.moving(&renderer.setup());
    renderer.add(terrain);
    renderer.add(moving);
    let ground = |BlockPos { x, y, z }| {
        let name = match (x, y, z) {
            (_, ..=0, _) => "stone",
            (1, 1, -6) => "sand",
            _ => "air",
        };
        (state(&content.blocks, name), Light::FULL_SKY)
    };
    // Far from the origin, where `f32` would not do.
    let far = SectionPos::new(90_000, 0, -90_000);
    let corner = far.origin().min_corner();
    let around = [(-1, -1), (0, -1), (-1, 0), (0, 0)];
    let meshes = around.map(|(x, z)| {
        let mesh = mesh_of(&content.blocks, SectionPos::new(x, 0, z), ground);
        (SectionPos::new(far.x + x, 0, far.z + z), mesh)
    });
    show(&mut renderer, &meshes);
    let block = |name: &str, position: [f64; 3], light| {
        let props = content.blocks.props(state(&content.blocks, name));
        MovingBlock {
            position: corner + DVec3::from(position),
            textures: props.textures,
            tint: props.tint as u8,
            light,
        }
    };
    let shown = [
        block("sand", [-1.5, 2.3, -6.5], (15, 0)),
        block("sand", [-1.5, 3.6, -6.5], (15, 0)),
        block("sand", [1.5, 1.0, -5.5], (15, 0)),
        block("gravel", [0.0, 1.7, -4.8], (6, 0)),
        block("log[axis=x]", [3.5, 1.4, -6.5], (0, 11)),
        block("grass_block", [-3.6, 1.2, -5.5], (15, 0)),
    ];
    let pass: &mut MovingBlocks = renderer.pass_mut().unwrap();
    // More first, so that there is room, and then fewer.
    pass.show([shown[0]; 200]);
    let camera = camera(corner + DVec3::new(0.7, 4.4, 0.6), -4.0, -22.0, SIZE);
    draw(&gpu, &mut renderer, SIZE, &FrameInput::new(camera));
    let pass: &mut MovingBlocks = renderer.pass_mut().unwrap();
    pass.show(shown);
    let image = draw(&gpu, &mut renderer, SIZE, &FrameInput::new(camera));
    testing::assert_golden("moving_blocks", &image, Tolerance::default());
}

/// Pits and posts from above. Each has four corners that must look alike, which they only do if
/// the diagonal of a quad joins its brighter corners.
#[test]
fn ambient_occlusion_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let [sand, snow] = ["sand", "snow_block"].map(|name| state(&content.blocks, name));
    let ground = |BlockPos { x, y, z }| {
        let block = match (x, y, z) {
            (6..=8, 3, 6..=8) | (13, 3, 7) | (7 | 9, 3, 12) => BlockState::AIR,
            (12, 4..=5, 12) | (16..=17, 4, 11..=12) | (16, 4, 7) => snow,
            (_, ..=3, _) => sand,
            _ => BlockState::AIR,
        };
        (block, Light::FULL_SKY)
    };
    let mut renderer = renderer(&gpu, &content, SIZE);
    let pos = SectionPos::default();
    terrain(&mut renderer).upload(pos, &mesh_of(&content.blocks, pos, ground));
    let camera = camera(DVec3::new(11.9, 13.0, 12.6), 0.0, -72.0, SIZE);
    let image = draw(&gpu, &mut renderer, SIZE, &FrameInput::new(camera));
    testing::assert_golden("terrain_corners", &image, Tolerance::default());
}

/// The same draws in one call or in many, and the same place far from the origin.
#[test]
fn neither_the_kind_of_draw_nor_the_distance_from_the_origin_changes_the_picture() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut near = renderer(&gpu, &content, SIZE);
    show(&mut near, &yard_meshes(&content, SectionPos::default()));
    let mut far = renderer(&gpu, &content, SIZE);
    let away = SectionPos::new(385_802, 0, -733_024);
    show(&mut far, &yard_meshes(&content, away));
    for yaw in [-30.0, 100.0] {
        let mut frame = frame(yaw, -10.0);
        terrain(&mut near).set_multi_draw(true);
        let expected = draw(&gpu, &mut near, SIZE, &frame);
        terrain(&mut near).set_multi_draw(false);
        let single = draw(&gpu, &mut near, SIZE, &frame);
        assert_eq!(testing::differing_pixels(&expected, &single, 0), 0.0);

        // Exact in binary, so that nothing is lost in the sum.
        frame.camera.position = DVec3::new(0.5, 4.5, 0.25);
        let expected = draw(&gpu, &mut near, SIZE, &frame);
        frame.camera.position += away.origin().min_corner();
        let image = draw(&gpu, &mut far, SIZE, &frame);
        assert_eq!(testing::differing_pixels(&expected, &image, 0), 0.0);
    }
}

fn linear(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// One block that fills the view from each side, against the file of its texture: every texel in
/// its place, upright and not mirrored, tinted where its alpha says so, and shaded by direction.
#[test]
fn every_face_shows_its_texture_upright() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let size = (256, 256);
    let tint = [0x8E, 0xB5, 0x57].map(linear);
    let shades = [0.45, 1.0, 0.78, 0.78, 0.62, 0.62];
    // Both are lopsided, and only parts of the first take the tint.
    for (texture, tinted) in [("block/grass_block_side", true), ("block/cobble", false)] {
        let layer = content
            .textures()
            .iter()
            .position(|t| t == texture)
            .unwrap();
        let file = common::packs()[0].join(format!("textures/{texture}.png"));
        let texels = Image::load_png(file).unwrap();
        for face in Direction::ALL {
            let mut mesh = SectionMesh::default();
            mesh.opaque[face.index()].push(Quad::new(&QuadFields {
                face,
                block: [5, 6, 7],
                width: 1,
                height: 1,
                texture: TextureId(layer as u16),
                tint: if tinted { Tint::Grass as u8 } else { 0 },
                ao: [3; 4],
                light: [Light::FULL_SKY; 4],
            }));
            let mut renderer = renderer(&gpu, &content, size);
            terrain(&mut renderer).upload(SectionPos::default(), &mesh);

            // Looking straight at it, from where it just fills the picture.
            let (x, y, z) = face.offset();
            let normal = DVec3::new(f64::from(x), f64::from(y), f64::from(z));
            let (yaw, pitch) = match face {
                Direction::Down => (0.0, 90.0),
                Direction::Up => (0.0, -90.0),
                Direction::North => (180.0, 0.0),
                Direction::South => (0.0, 0.0),
                Direction::West => (90.0, 0.0),
                Direction::East => (-90.0, 0.0),
            };
            let middle = DVec3::new(5.5, 6.5, 7.5) + normal * 0.5;
            let mut camera = camera(middle + normal * 2.0, yaw, pitch, size);
            camera.fov_y = 2.0 * 0.25_f32.atan();
            let image = draw(&gpu, &mut renderer, size, &FrameInput::new(camera));

            for (row, column) in (0..16).flat_map(|row| (0..16).map(move |column| (row, column))) {
                let [r, g, b, a] = texels.pixel(column, row);
                let seen = image.pixel(column * 16 + 8, row * 16 + 8);
                for (channel, value) in [r, g, b].into_iter().enumerate() {
                    let mut expected = linear(value) * shades[face.index()];
                    if tinted {
                        expected *= 1.0 + (tint[channel] - 1.0) * f32::from(a) / 255.0;
                    }
                    let got = linear(seen[channel]);
                    assert!(
                        (got - expected).abs() < 0.01,
                        "{texture} {face:?} column {column}, row {row}: {got} for {expected}"
                    );
                }
            }
        }
    }
}

/// The opposite edge of a texture lies just beyond the edge of a quad, as textures repeat. Here
/// the top row is grass and the bottom row is dirt, and neither may colour the other's edge.
#[test]
fn the_far_side_of_a_texture_does_not_bleed_over_the_edge() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let size = (160, 160);
    let texture = "block/grass_block_side";
    let layer = content
        .textures()
        .iter()
        .position(|t| t == texture)
        .unwrap();
    let file = common::packs()[0].join(format!("textures/{texture}.png"));
    let texels = Image::load_png(file).unwrap();
    let mut mesh = SectionMesh::default();
    mesh.opaque[Direction::South.index()].push(Quad::new(&QuadFields {
        face: Direction::South,
        block: [0; 3],
        width: 1,
        height: 1,
        texture: TextureId(layer as u16),
        tint: 0,
        ao: [3; 4],
        light: [Light::FULL_SKY; 4],
    }));
    let mut renderer = renderer(&gpu, &content, size);
    terrain(&mut renderer).upload(SectionPos::default(), &mesh);

    // Steps of a tenth of a pixel, so that some pixels lie right on the edges.
    for step in 0..10 {
        let shift = f64::from(step) / 10.0 / 80.0;
        let mut camera = camera(DVec3::new(0.5, 0.5 + shift, 3.0), 0.0, 0.0, size);
        // The block is 80 pixels wide, and a texel 5.
        camera.fov_y = 2.0 * 0.5_f32.atan();
        let mut frame = FrameInput::new(camera);
        frame.fog.colour = Vec3::new(1.0, 0.0, 1.0);
        let image = draw(&gpu, &mut renderer, size, &frame);
        for column in 0..16 {
            let x = 40 + column * 5 + 2;
            let background = image.pixel(0, 0);
            let shown = |y: &u32| image.pixel(x, *y) != background;
            let edges = [(0..160).find(shown), (0..160).rev().find(shown)];
            for (y, row) in edges.into_iter().zip([0, 15]) {
                let seen = image.pixel(x, y.expect("the block is in the picture"));
                let texel = texels.pixel(column, row);
                for channel in 0..3 {
                    let expected = linear(texel[channel]) * 0.78;
                    let got = linear(seen[channel]);
                    assert!(
                        (got - expected).abs() < 0.01,
                        "step {step}, column {column}, row {row}: {got} for {expected}"
                    );
                }
            }
        }
    }
}

/// How far a quad reaches beyond its edge must not depend on how long it is.
/// Two strips of 32 blocks lie side by side, and the eye is over the line between them, which is
/// then the middle of the picture. In the slanted views one end of the strips is behind the eye.
#[test]
fn long_quads_end_where_they_should_up_close() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    // A small part of the middle of a picture 1440 pixels high.
    let size = (64, 64);
    let fov_y = 2.0 * (32.0 / 720.0 * 32.5_f32.to_radians().tan()).atan();
    for textures in [["snow_block", "bedrock"], ["bedrock", "snow_block"]] {
        let mut mesh = SectionMesh::default();
        for (z, texture) in [15, 16].into_iter().zip(textures) {
            let [strip] =
                slab(&content, &format!("block/{texture}")).opaque[Direction::Up.index()][..]
            else {
                panic!("a slab is one quad");
            };
            let fields = strip.fields().unwrap();
            mesh.opaque[Direction::Up.index()].push(Quad::new(&QuadFields {
                block: [0, 0, z],
                // An upward face has its width along z.
                width: 1,
                ..fields
            }));
        }
        let mut renderer = renderer(&gpu, &content, size);
        terrain(&mut renderer).upload(SectionPos::default(), &mesh);
        for (height, pitch) in [0.3, 0.6, 1.62, 5.0]
            .into_iter()
            .flat_map(|height| [-90.0, -60.0, -40.0].map(|pitch| (height, pitch)))
        {
            // To the east, along the strips: north is on the left.
            let eye = DVec3::new(16.0, 1.0 + height, 16.0);
            let mut camera = camera(eye, 90.0, pitch, size);
            camera.fov_y = fov_y;
            let image = draw(&gpu, &mut renderer, size, &FrameInput::new(camera));
            for (y, x) in (0..size.1).flat_map(|y| (0..size.0).map(move |x| (y, x))) {
                let snow = image.pixel(x, y)[0] > 150;
                assert_eq!(
                    snow,
                    textures[usize::from(x >= 32)] == "snow_block",
                    "{textures:?} from {height} at {pitch} degrees: pixel {x}, {y}"
                );
            }
        }
    }
}

/// The same from further away, where a pixel covers several texels and smaller levels are used.
#[test]
fn the_far_side_of_a_texture_does_not_bleed_over_the_edge_at_a_distance() {
    let Some(gpu) = testing::gpu() else { return };
    // White above and black below, which all levels but the last can tell apart.
    let pack = tempfile::tempdir().unwrap();
    let blocks = pack.path().join("data/blocks");
    let textures = pack.path().join("textures/block");
    std::fs::create_dir_all(&blocks).unwrap();
    std::fs::create_dir_all(&textures).unwrap();
    std::fs::write(blocks.join("half.ron"), "{\"half\": ()}").unwrap();
    let half = Image {
        width: 16,
        height: 16,
        rgba: [[255; 4].repeat(128), [0, 0, 0, 255].repeat(128)].concat(),
    };
    half.save_png(textures.join("half.png")).unwrap();
    let packs = [pack.path().to_owned()];
    let content = Content::load(&packs).unwrap();

    let size = (64, 64);
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, size);
    renderer.add(Terrain::new(&renderer.setup(), &content, &packs).unwrap());
    let up = slab(&content, "block/half").opaque[Direction::Up.index()][0];
    let mut wall = SectionMesh::default();
    wall.opaque[Direction::South.index()].push(Quad::new(&QuadFields {
        face: Direction::South,
        height: 1,
        ..up.fields().unwrap()
    }));
    terrain(&mut renderer).upload(SectionPos::default(), &wall);

    for texels_per_pixel in [1.0, 1.4, 2.0, 2.8, 4.0, 5.6, 8.0_f64] {
        // How far the middle of the outermost pixel is inside the wall, in pixels.
        for inside in [0.05, 0.2, 0.35, 0.5] {
            let shift = (0.5 - inside) * texels_per_pixel / 16.0;
            // With the eye at the height of an edge, that edge is the middle of the picture.
            for (eye, row, expected) in [(1.0 + shift, 32, 0.78), (-shift, 31, 0.0)] {
                let mut camera = camera(DVec3::new(16.0, eye, 11.0), 0.0, 0.0, size);
                // The wall is 10 blocks away.
                let height = 64.0 * texels_per_pixel / 16.0;
                camera.fov_y = 2.0 * (height / 2.0 / 10.0).atan() as f32;
                let mut frame = FrameInput::new(camera);
                frame.fog.colour = Vec3::new(1.0, 0.0, 1.0);
                let image = draw(&gpu, &mut renderer, size, &frame);
                let got = linear(image.pixel(32, row)[1]);
                assert!(
                    (got - expected).abs() < 0.1,
                    "{texels_per_pixel} texels per pixel, {inside} inside, row {row}: {got} for \
                     {expected}"
                );
            }
        }
    }
}

/// Uneven ground with quads of many sizes, whose corners lie on the edges of others.
fn rough_ground(registry: &BlockRegistry) -> impl Fn(BlockPos) -> Voxel {
    let states = ["stone", "dirt", "sand", "gravel"].map(|name| state(registry, name));
    move |BlockPos { x, y, z }| {
        let height = 1 + (x * x / 7 + z * 3 / 5 + x * z / 11).rem_euclid(5);
        let kind = (x / 3 + z / 5).rem_euclid(4) as usize;
        let block = if y < height {
            states[kind]
        } else {
            BlockState::AIR
        };
        (block, Light::FULL_SKY)
    }
}

#[test]
fn the_background_never_shines_through_the_ground() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let size = (960, 600);
    let mut renderer = renderer(&gpu, &content, size);
    let ground = rough_ground(&content.blocks);
    for (x, z) in (-2..2).flat_map(|x| (-2..2).map(move |z| (x, z))) {
        let pos = SectionPos::new(x, 0, z);
        terrain(&mut renderer).upload(pos, &mesh_of(&content.blocks, pos, &ground));
    }
    let mut leaks = 0;
    for i in 0..12 {
        // Steep enough that nothing but ground is in the picture.
        let position = DVec3::new(0.37 * f64::from(i), 9.0 + f64::from(i), 0.71);
        let mut frame = FrameInput::new(camera(position, 31.0 * i as f32, -62.0, size));
        // A colour that nothing else has.
        frame.fog.colour = Vec3::new(1.0, 0.0, 1.0);
        let image = draw(&gpu, &mut renderer, size, &frame);
        let pixels = image.rgba.as_chunks::<4>().0.iter();
        leaks += pixels
            .filter(|p| p[0] > 200 && p[1] < 60 && p[2] > 200)
            .count();
    }
    assert_eq!(leaks, 0);
}

/// A flat square of one texture that fills section `x`.
fn slab(content: &Content, texture: &str) -> SectionMesh {
    let layer = content
        .textures()
        .iter()
        .position(|t| t == texture)
        .unwrap();
    let mut mesh = SectionMesh::default();
    mesh.opaque[Direction::Up.index()].push(Quad::new(&QuadFields {
        face: Direction::Up,
        block: [0; 3],
        width: 32,
        height: 32,
        texture: TextureId(layer as u16),
        tint: 0,
        ao: [3; 4],
        light: [Light::FULL_SKY; 4],
    }));
    mesh
}

/// The mean colour of a picture that one texture fills.
fn mean(image: &Image) -> [u32; 3] {
    let pixels = image.rgba.as_chunks::<4>().0;
    [0, 1, 2].map(|c| pixels.iter().map(|p| u32::from(p[c])).sum::<u32>() / pixels.len() as u32)
}

#[test]
fn sections_come_change_and_go() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let size = (64, 64);
    let mut renderer = renderer(&gpu, &content, size);
    let frame = FrameInput::new(camera(DVec3::new(16.0, 6.0, 16.0), 0.0, -90.0, size));
    let look = |renderer: &mut Renderer| mean(&draw(&gpu, renderer, size, &frame));
    let pos = SectionPos::new(0, 0, 0);

    let nothing = look(&mut renderer);
    terrain(&mut renderer).upload(pos, &slab(&content, "block/snow_block"));
    let snow = look(&mut renderer);
    assert!(snow.iter().all(|c| *c > 200), "{snow:?}");

    // With no budget to speak of, one section goes each frame: first the one on the screen.
    terrain(&mut renderer).set_upload_budget(1);
    for x in 1..4 {
        terrain(&mut renderer).upload(SectionPos::new(x, 0, 0), &slab(&content, "block/sand"));
    }
    terrain(&mut renderer).upload(pos, &slab(&content, "block/bedrock"));
    let bedrock = look(&mut renderer);
    assert!(bedrock.iter().all(|c| *c < 100), "{bedrock:?}");
    let stats = terrain(&mut renderer).stats();
    assert_eq!((stats.sections, stats.waiting, stats.uploaded), (1, 3, 12));
    assert_eq!((stats.quads, stats.drawn_quads, stats.draws), (1, 1, 1));

    // Gone at once, and what waits for the same place is forgotten.
    terrain(&mut renderer).upload(pos, &slab(&content, "block/snow_block"));
    terrain(&mut renderer).remove(pos);
    assert_eq!(look(&mut renderer), nothing);
    terrain(&mut renderer).upload(pos, &slab(&content, "block/snow_block"));
    terrain(&mut renderer).upload(pos, &SectionMesh::default());
    for _ in 0..4 {
        assert_eq!(look(&mut renderer), nothing);
    }
    let stats = terrain(&mut renderer).stats();
    assert_eq!((stats.sections, stats.waiting, stats.uploaded), (3, 0, 0));
}

#[test]
fn light_follows_the_time_of_day_but_not_at_a_torch() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let size = (64, 64);
    let look = |light: Light, time_of_day| {
        let mut mesh = slab(&content, "block/snow_block");
        let quad = &mut mesh.opaque[Direction::Up.index()][0];
        let fields = quad.fields().unwrap();
        *quad = Quad::new(&QuadFields {
            light: [light; 4],
            ..fields
        });
        let mut renderer = renderer(&gpu, &content, size);
        terrain(&mut renderer).upload(SectionPos::default(), &mesh);
        let camera = camera(DVec3::new(16.0, 6.0, 16.0), 0.0, -90.0, size);
        let frame = FrameInput {
            time_of_day,
            ..FrameInput::new(camera)
        };
        mean(&draw(&gpu, &mut renderer, size, &frame))[0]
    };
    let (noon, midnight) = (0.25, 0.75);
    assert!(look(Light::FULL_SKY, noon) > 2 * look(Light::FULL_SKY, midnight));
    assert_eq!(
        look(Light::new(0, 14), noon),
        look(Light::new(0, 14), midnight)
    );
    assert_eq!(look(Light::new(15, 9), noon), look(Light::FULL_SKY, noon));
    assert_eq!(
        look(Light::new(15, 9), midnight),
        look(Light::new(0, 9), noon)
    );
    let dark = look(Light::DARK, noon);
    assert!(dark > 5 && dark < look(Light::new(0, 4), noon));
}

/// WebGPU promises only 256 layers in a texture array.
#[test]
fn packs_may_name_more_than_256_textures() {
    let Some(gpu) = testing::gpu() else { return };
    let pack = tempfile::tempdir().unwrap();
    let blocks = pack.path().join("data/blocks");
    let textures = pack.path().join("textures/block");
    std::fs::create_dir_all(&blocks).unwrap();
    std::fs::create_dir_all(&textures).unwrap();
    let white = Image {
        width: 16,
        height: 16,
        rgba: vec![255; 16 * 16 * 4],
    };
    let black = Image {
        rgba: [0, 0, 0, 255].repeat(16 * 16),
        ..white.clone()
    };
    let mut entries = String::new();
    for i in 0..300 {
        entries += &format!("\"b{i:03}\": (),");
        let image = if i == 299 { &white } else { &black };
        image
            .save_png(textures.join(format!("b{i:03}.png")))
            .unwrap();
    }
    std::fs::write(blocks.join("many.ron"), format!("{{{entries}}}")).unwrap();
    let packs = [pack.path().to_owned()];
    let content = Content::load(&packs).unwrap();

    let size = (32, 32);
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, size);
    let terrain = Terrain::new(&renderer.setup(), &content, &packs).unwrap();
    renderer.add(terrain);
    let slab = slab(&content, "block/b299");
    common::terrain(&mut renderer).upload(SectionPos::default(), &slab);
    let camera = camera(DVec3::new(16.0, 6.0, 16.0), 0.0, -90.0, size);
    let image = draw(&gpu, &mut renderer, size, &FrameInput::new(camera));
    assert_eq!(mean(&image), [255; 3]);

    std::fs::remove_file(textures.join("b123.png")).unwrap();
    let error = Terrain::new(&renderer.setup(), &content, &packs).unwrap_err();
    assert!(error.to_string().contains("block/b123.png"), "{error}");
}
