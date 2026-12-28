//! A cube of three sections a side to mesh the middle of, and scenes to fill it. Shared by the
//! tests and the bench, neither of which uses all of it.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;

use outcrop_content::{BlockRegistry, Content, Shape};
use outcrop_mesh::Neighbourhood;
use outcrop_types::{BlockState, Direction, LocalPos, SECTION_VOLUME, SectionPos};
use outcrop_world::{Light, LightSection, Section};

/// Voxels along one side.
pub const SIDE: usize = 96;
/// Where the middle section starts.
pub const MIDDLE: i32 = 32;
/// Well inside the world.
pub const POS: SectionPos = SectionPos::new(-3, 2, 7);

pub fn base_content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

/// The blocks written in `pack`, a file of `data/blocks`.
pub fn content_of(pack: &str) -> Arc<Content> {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let blocks = dir.path().join("data/blocks");
    std::fs::create_dir_all(&blocks).expect("it can be written to");
    std::fs::write(blocks.join("test.ron"), pack).expect("it can be written to");
    Content::load(&[dir.path().to_path_buf()]).expect("the pack is valid")
}

/// Coordinates count from the corner of the lowest neighbour, 0 to 95.
#[derive(Clone)]
pub struct World {
    pub states: Vec<BlockState>,
    pub lights: Vec<Light>,
}

pub fn index([x, y, z]: [i32; 3]) -> usize {
    (y as usize * SIDE + z as usize) * SIDE + x as usize
}

pub fn inside(p: [i32; 3]) -> bool {
    p.iter().all(|&c| (0..SIDE as i32).contains(&c))
}

pub fn neighbour(p: [i32; 3], d: Direction) -> [i32; 3] {
    let (x, y, z) = d.offset();
    [p[0] + x, p[1] + y, p[2] + z]
}

/// All coordinates, in the order of the arrays.
pub fn positions() -> impl Iterator<Item = [i32; 3]> {
    let side = SIDE as i32;
    (0..side).flat_map(move |y| (0..side).flat_map(move |z| (0..side).map(move |x| [x, y, z])))
}

impl World {
    /// Air in full sky light.
    pub fn empty() -> Self {
        Self {
            states: vec![BlockState::AIR; SIDE * SIDE * SIDE],
            lights: vec![Light::FULL_SKY; SIDE * SIDE * SIDE],
        }
    }

    /// Blocks from a function of the coordinates, in full sky light.
    pub fn new(state: impl Fn([i32; 3]) -> BlockState) -> Self {
        let states = positions().map(state).collect();
        Self {
            states,
            ..Self::empty()
        }
    }

    pub fn section(&self, x: usize, y: usize, z: usize) -> (Arc<Section>, Arc<LightSection>) {
        let mut blocks = [BlockState::AIR; SECTION_VOLUME];
        let mut light = LightSection::uniform(Light::FULL_SKY);
        for (i, block) in blocks.iter_mut().enumerate() {
            let local = LocalPos::from_index(i).unwrap();
            let p = [(x, local.x()), (y, local.y()), (z, local.z())];
            let at = index(p.map(|(section, voxel)| section as i32 * 32 + voxel as i32));
            *block = self.states[at];
            light.set(local, self.lights[at]);
        }
        light.compact();
        (Arc::new(Section::from_blocks(&blocks)), Arc::new(light))
    }

    /// The middle section and those around it for which `known` holds, given their place from 0
    /// to 2 on each axis.
    pub fn around(&self, pos: SectionPos, known: impl Fn([usize; 3]) -> bool) -> Neighbourhood {
        Neighbourhood::gather(pos, |at| {
            let place = [at.x - pos.x, at.y - pos.y, at.z - pos.z].map(|d| (d + 1) as usize);
            known(place).then(|| self.section(place[0], place[1], place[2]))
        })
    }

    pub fn neighbourhood(&self) -> Neighbourhood {
        self.around(POS, |_| true)
    }

    /// Floods sky light down from the top and block light out from what emits it.
    pub fn light(&mut self, registry: &BlockRegistry) {
        let filter = |state| registry.props(state).light_filter;
        let mut channels = [vec![0_u8; self.states.len()], vec![0; self.states.len()]];
        let mut queues = [VecDeque::new(), VecDeque::new()];
        for p in positions() {
            let emission = registry.props(self.states[index(p)]).light_emission;
            if emission > 0 {
                channels[1][index(p)] = emission;
                queues[1].push_back(p);
            }
        }
        for x in 0..SIDE as i32 {
            for z in 0..SIDE as i32 {
                for y in (0..SIDE as i32).rev() {
                    if filter(self.states[index([x, y, z])]) > 0 {
                        break;
                    }
                    channels[0][index([x, y, z])] = 15;
                    queues[0].push_back([x, y, z]);
                }
            }
        }
        for (light, queue) in channels.iter_mut().zip(&mut queues) {
            while let Some(p) = queue.pop_front() {
                for d in Direction::ALL {
                    let next = neighbour(p, d);
                    if !inside(next) {
                        continue;
                    }
                    let loss = filter(self.states[index(next)]).max(1);
                    let arrives = light[index(p)].saturating_sub(loss);
                    if arrives > light[index(next)] {
                        light[index(next)] = arrives;
                        queue.push_back(next);
                    }
                }
            }
        }
        let [sky, block] = channels;
        self.lights = sky
            .into_iter()
            .zip(block)
            .map(|(sky, block)| Light::new(sky, block))
            .collect();
    }
}

fn hash(p: [i32; 3], seed: u32) -> u32 {
    let mut h = seed.wrapping_mul(0x9E37_79B9) ^ 0x5BD1_E995;
    for c in p {
        h = (h ^ c as u32).wrapping_mul(0x0100_0193).rotate_left(13);
        h = (h ^ h >> 15).wrapping_mul(0x85EB_CA6B);
    }
    h ^ h >> 16
}

/// Smooth noise from -1 to 1 that changes over `scale` voxels.
fn noise(p: [i32; 3], scale: i32, seed: u32) -> f32 {
    let cell = p.map(|c| c.div_euclid(scale));
    let t = p.map(|c| {
        let t = c.rem_euclid(scale) as f32 / scale as f32;
        t * t * (3.0 - 2.0 * t)
    });
    let mut sum = 0.0;
    for corner in 0..8 {
        let bit = [corner & 1, corner >> 1 & 1, corner >> 2 & 1];
        let weight: f32 = (0..3)
            .map(|i| if bit[i] == 1 { t[i] } else { 1.0 - t[i] })
            .product();
        let value = hash(std::array::from_fn(|i| cell[i] + bit[i]), seed) % 2001;
        sum += weight * (value as f32 / 1000.0 - 1.0);
    }
    sum
}

/// The ground level of the hills, whose surface runs through the middle section.
fn ground([x, z]: [i32; 2], seed: u32) -> i32 {
    let at = |scale, salt| noise([x, 0, z], scale, seed + salt);
    (47.0 + 11.0 * at(40, 0) + 4.0 * at(16, 1) + 1.5 * at(6, 2)) as i32
}

/// Grass over dirt over stone with some ore.
pub fn hills(registry: &BlockRegistry, seed: u32) -> World {
    let state = |name| registry.state(name).expect("in the base pack");
    let (stone, ore) = (state("stone"), state("coal_ore"));
    let (dirt, grass) = (state("dirt"), state("grass_block"));
    let mut world = World::new(|p| match ground([p[0], p[2]], seed) - p[1] {
        ..0 => BlockState::AIR,
        0 => grass,
        1..4 => dirt,
        _ if noise(p, 5, seed + 9) > 0.7 => ore,
        _ => stone,
    });
    world.light(registry);
    world
}

/// The same hills with a tree for about every 60 blocks of ground.
pub fn wooded_hills(registry: &BlockRegistry, seed: u32) -> World {
    let state = |name| registry.state(name).expect("in the base pack");
    let (log, leaves) = (state("log"), state("leaves"));
    let mut world = hills(registry, seed);
    for x in 0..SIDE as i32 {
        for z in 0..SIDE as i32 {
            if !hash([x, 1, z], seed).is_multiple_of(60) {
                continue;
            }
            let ground = ground([x, z], seed);
            for dy in 1..=7_i32 {
                let radius: i32 = match dy {
                    4 | 5 => 2,
                    6 | 7 => 1,
                    _ => 0,
                };
                for dx in -radius..=radius {
                    for dz in -radius..=radius {
                        let p = [x + dx, ground + dy, z + dz];
                        let trunk = dx == 0 && dz == 0 && dy < 7;
                        let crown = dy >= 4 && dx * dx + dz * dz < 2 * radius * radius;
                        if !inside(p) || !(trunk || crown) {
                            continue;
                        }
                        let state = if trunk { log } else { leaves };
                        world.states[index(p)] = state;
                    }
                }
            }
        }
    }
    world.light(registry);
    world
}

/// Stone with winding hollows, lit by `lamp`s here and there and by openings at the top.
pub fn caves(registry: &BlockRegistry, seed: u32) -> World {
    let stone = registry.state("stone").expect("in the base pack");
    let mut world = World::new(|p| {
        let open = noise(p, 14, seed) + 0.5 * noise(p, 6, seed + 1);
        if open > 0.25 { BlockState::AIR } else { stone }
    });
    world.light(registry);
    // The base pack has no block that emits light yet, so torches are only their glow.
    let mut glow = vec![0_u8; world.states.len()];
    let mut queue = VecDeque::new();
    for p in positions() {
        if world.states[index(p)].is_air() && hash(p, seed).is_multiple_of(1500) {
            glow[index(p)] = 14;
            queue.push_back(p);
        }
    }
    while let Some(p) = queue.pop_front() {
        for d in Direction::ALL {
            let next = neighbour(p, d);
            if inside(next)
                && world.states[index(next)].is_air()
                && glow[index(next)] + 1 < glow[index(p)]
            {
                glow[index(next)] = glow[index(p)] - 1;
                queue.push_back(next);
            }
        }
    }
    for (light, glow) in world.lights.iter_mut().zip(glow) {
        *light = Light::new(light.sky(), glow);
    }
    world
}

/// The sea with steps, fences of plants and torches at the shore: every shape at once.
pub fn harbour(registry: &BlockRegistry, seed: u32) -> World {
    let mut world = sea(registry, seed);
    let shapes: Vec<BlockState> = (0..registry.len())
        .map(|i| BlockState(i as u16))
        .filter(|&s| !matches!(registry.props(s).shape, Shape::Cube | Shape::None))
        .collect();
    for p in positions() {
        let hash = hash(p, seed + 5);
        if (56..64).contains(&p[1]) && hash.is_multiple_of(4) {
            world.states[index(p)] = shapes[(hash >> 8) as usize % shapes.len()];
        }
    }
    world.light(registry);
    world
}

/// Every other voxel, so that no face is hidden and none can merge.
pub fn checkerboard(registry: &BlockRegistry) -> World {
    let stone = registry.state("stone").expect("in the base pack");
    let mut world = World::new(|[x, y, z]| {
        if (x + y + z) % 2 == 0 {
            stone
        } else {
            BlockState::AIR
        }
    });
    world.light(registry);
    world
}

/// Water over an uneven floor.
pub fn sea(registry: &BlockRegistry, seed: u32) -> World {
    let state = |name| registry.state(name).expect("in the base pack");
    let (sand, water) = (state("sand"), state("water"));
    let mut world = World::new(|p| {
        if p[1] <= ground([p[0], p[2]], seed) - 8 {
            sand
        } else if p[1] < 60 {
            water
        } else {
            BlockState::AIR
        }
    });
    world.light(registry);
    world
}
