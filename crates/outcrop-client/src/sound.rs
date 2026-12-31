//! What the player hears: worked out from what they do and what is around them.
//!
//! Only the client's own doing is known here at once: its edits, before the server answers, so a
//! refused one may have been heard. Changes that the server makes do not say why they happened,
//! and are silent.

use std::sync::Arc;

use glam::DVec3;
use outcrop_audio::{Listener, Loop, SoundId, Speaker};
use outcrop_content::{BlockRegistry, Content, Material, Shape, StateProps};
use outcrop_physics::{TERMINAL_SPEED, boxes_of};
use outcrop_types::{BlockPos, BlockState, ItemId, TICK_SECONDS};

use crate::Client;
use crate::fluid::Blocks;

/// Edits that wait to be heard. More than a hand makes in a frame.
const MOST_NOISES: usize = 4;
/// Blocks walked from one step to the next.
const STRIDE: f64 = 1.9;
/// A landing after falling further than this, in blocks, is a step: walking off a slab, a
/// stair or a block, and the end of a jump. A jump onto a block ends only a quarter of one
/// below its peak.
const DROP: f64 = 0.15;
/// Further than this, more than a jump down from a block, it is a thump.
const REAL_FALL: f64 = 2.5;
/// Further than this from one frame to the next, beyond what can be fallen in its time, the
/// player was put there.
const LEAP: f64 = 4.0;
/// Seconds after a splash before the next, so that bobbing at the surface does not chatter.
const SETTLE: f64 = 0.4;
/// Seconds from one look around for water to the next.
const LISTEN_OUT: f64 = 0.25;
/// How far water is listened for: to the sides, below and above.
const AROUND: i32 = 6;
const BELOW: i32 = 4;
const ABOVE: i32 = 2;
/// Sky light below which the air starts to sound like a cave's.
const DUSKY: f32 = 8.0;
/// How fast the air of a cave comes and goes, per second.
const DRIFT: f32 = 0.4;

/// An edit of the player's, as it is to be heard.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Noise {
    id: SoundId,
    at: DVec3,
}

/// The edits since the last frame that was heard. When nothing listens, the first few stay, and
/// the rest are dropped.
#[derive(Debug, Default)]
pub(crate) struct Noises([Option<Noise>; MOST_NOISES]);

impl Noises {
    /// The player turns the block at `pos`, which was `before`, into `after`.
    pub fn note(
        &mut self,
        blocks: &BlockRegistry,
        pos: BlockPos,
        before: Option<BlockState>,
        after: BlockState,
    ) {
        let material = |state| blocks.props(state).material;
        let id = if after == BlockState::AIR {
            SoundId::Break(before.map_or(Material::None, material))
        } else {
            SoundId::Place(material(after))
        };
        if let Some(free) = self.0.iter_mut().find(|noise| noise.is_none()) {
            let at = pos.min_corner() + DVec3::splat(0.5);
            *free = Some(Noise { id, at });
        }
    }

    /// The player is digging at the block at `pos`, which is `state`.
    pub fn dig(&mut self, blocks: &BlockRegistry, pos: BlockPos, state: BlockState) {
        let id = SoundId::Step(blocks.props(state).material);
        if let Some(free) = self.0.iter_mut().find(|noise| noise.is_none()) {
            let at = pos.min_corner() + DVec3::splat(0.5);
            *free = Some(Noise { id, at });
        }
    }

    fn take(&mut self) -> impl Iterator<Item = Noise> {
        std::mem::take(&mut self.0).into_iter().flatten()
    }
}

/// What of the player is heard, or does the hearing.
#[derive(Clone, Copy, Debug)]
struct Ears {
    listener: Listener,
    feet: DVec3,
    velocity: DVec3,
    on_ground: bool,
    flying: bool,
    held: Option<ItemId>,
}

/// The player in the frame before.
#[derive(Clone, Copy, Debug)]
struct Before {
    ears: Ears,
    wet: bool,
}

/// Follows the player from frame to frame, and says what is to be heard.
#[derive(Debug)]
pub struct Soundscape {
    content: Arc<Content>,
    before: Option<Before>,
    /// Blocks walked since the last step.
    walked: f64,
    /// The highest the feet have been since they last had something under them.
    peak: f64,
    /// Seconds until a splash is heard again.
    settling: f64,
    /// Seconds until the next look around for water.
    listen_in: f64,
    /// How loud the water nearby is, and where.
    water: (f32, Option<DVec3>),
    /// How much the air sounds like a cave's, from 0 to 1.
    cave: f32,
    /// Seconds in a cave until the next drop.
    drip_in: f64,
    random: u64,
}

impl Soundscape {
    pub fn new(content: Arc<Content>) -> Self {
        Self {
            content,
            before: None,
            walked: STRIDE / 2.0,
            peak: 0.0,
            settling: 0.0,
            listen_in: 0.0,
            water: (0.0, None),
            cave: 0.0,
            drip_in: 3.0,
            random: 0x9E37_79B9_7F4A_7C15,
        }
    }

    /// Call instead of [`Self::update`] while nothing is heard, so that what happens meanwhile
    /// is not heard later.
    pub fn rest(&mut self, client: &mut Client) {
        client.noises.take().for_each(drop);
        self.before = None;
    }

    /// Call once per frame, after [`Client::interact`]. Allocates nothing.
    pub fn update(&mut self, client: &mut Client, dt: f64, out: &mut impl Speaker) {
        if !client.has_joined() {
            return;
        }
        for noise in client.noises.take() {
            out.play_at(noise.id, Some(noise.at), 1.0);
        }
        let player = &client.player;
        let ears = Ears {
            listener: Listener {
                position: player.eye(),
                yaw: player.yaw,
            },
            feet: player.position,
            velocity: player.velocity,
            on_ground: player.on_ground(),
            flying: player.is_flying(),
            held: client.items().held().map(|held| held.item),
        };
        self.hear(&client.world, ears, dt, out);
    }

    fn hear(&mut self, world: &impl Blocks, ears: Ears, dt: f64, out: &mut impl Speaker) {
        out.listen(ears.listener);
        let eye = ears.listener.position;
        // Where nothing is known, there is nothing to hear.
        if world.block(BlockPos::containing(eye)).is_none() {
            self.before = None;
            (self.listen_in, self.water) = (0.0, (0.0, None));
            out.set_loop(Loop::Water, 0.0, None);
            self.drift(0.0, dt, out);
            return;
        }
        let wet = self.is_water(world, ears.feet + DVec3::Y * 0.1);
        // The player moves in steps of the simulation, so up to one more than the frame's time.
        let reach = LEAP + TERMINAL_SPEED * (dt.clamp(0.0, 0.25) + TICK_SECONDS);
        let before = self
            .before
            .filter(|before| before.ears.feet.distance(ears.feet) < reach);
        match before {
            Some(before) => {
                self.body(world, &before, ears, wet, dt, out);
                if before.ears.held != ears.held {
                    out.play_at(SoundId::Click, None, 1.0);
                }
            }
            None => self.peak = ears.feet.y,
        }
        self.before = Some(Before { ears, wet });
        self.water(world, eye, dt, out);
        self.cave(world, eye, dt, out);
    }

    /// Splashes, landings and steps.
    fn body(
        &mut self,
        world: &impl Blocks,
        before: &Before,
        ears: Ears,
        wet: bool,
        dt: f64,
        out: &mut impl Speaker,
    ) {
        let feet = Some(ears.feet);
        self.settling -= dt;
        if wet && !before.wet && self.settling <= 0.0 {
            // The water may have slowed the fall already.
            let speed = ears.velocity.length().max(before.ears.velocity.length());
            let level = (speed / 10.0).clamp(0.25, 1.0) as f32;
            out.play_at(SoundId::Splash, feet, level);
            self.settling = SETTLE;
        }
        // How far down a landing has come is the same at any frame rate, which the speed seen
        // in the frame before it is not. Flying and water break a fall.
        let fallen = self.peak - ears.feet.y;
        self.peak = if ears.flying || wet || ears.on_ground {
            ears.feet.y
        } else {
            self.peak.max(ears.feet.y)
        };
        if ears.flying {
            return;
        }
        if ears.on_ground && !before.ears.on_ground && fallen > DROP && !wet {
            let ground = self.ground(world, ears.feet);
            if fallen > REAL_FALL {
                let level = (fallen / 8.0).clamp(0.5, 1.0) as f32;
                out.play_at(SoundId::Place(ground), feet, level);
            } else {
                let level = (fallen / 1.25).clamp(0.5, 1.0) as f32;
                out.play_at(SoundId::Step(ground), feet, level);
            }
            self.walked = 0.0;
        }
        let speed = ears.velocity.with_y(0.0).length();
        if speed < 0.2 {
            // The first step comes soon after setting off.
            self.walked = STRIDE / 2.0;
        }
        // Swimming makes no steps.
        if !ears.on_ground || self.is_water(world, ears.listener.position) {
            return;
        }
        self.walked += (ears.feet - before.ears.feet).with_y(0.0).length();
        if self.walked >= STRIDE {
            self.walked %= STRIDE;
            let material = if wet {
                Material::Water
            } else {
                self.ground(world, ears.feet)
            };
            // Who creeps is not heard as far.
            let level = (speed / 4.3).clamp(0.35, 1.0) as f32;
            out.play_at(SoundId::Step(material), feet, level);
        }
    }

    fn props(&self, world: &impl Blocks, pos: BlockPos) -> Option<&StateProps> {
        world
            .block(pos)
            .map(|state| self.content.blocks.props(state))
    }

    fn is_water(&self, world: &impl Blocks, at: DVec3) -> bool {
        let props = self.props(world, BlockPos::containing(at));
        props.is_some_and(is_water)
    }

    /// What the feet stand on: under the middle of the body, or under one of its corners at an
    /// edge. Only what reaches up to the feet holds them: a slab beside a block does not.
    fn ground(&self, world: &impl Blocks, feet: DVec3) -> Material {
        const EDGE: f64 = 0.29;
        let under = [
            (0.0, 0.0),
            (-1.0, -1.0),
            (1.0, -1.0),
            (-1.0, 1.0),
            (1.0, 1.0),
        ];
        under
            .into_iter()
            .find_map(|(x, z)| {
                let at = feet + DVec3::new(x * EDGE, -0.05, z * EDGE);
                let pos = BlockPos::containing(at);
                let props = self.props(world, pos)?;
                let within = at - pos.min_corner();
                let holds = boxes_of(props).iter().any(|part| {
                    (part.min.x..=part.max.x).contains(&within.x)
                        && (part.min.z..=part.max.z).contains(&within.z)
                        && (f64::from(pos.y) + part.max.y - feet.y).abs() < 0.1
                });
                (holds && props.material != Material::None).then_some(props.material)
            })
            .unwrap_or(Material::None)
    }

    /// The loop of the water nearby: flowing water is loud, a still surface soft.
    fn water(&mut self, world: &impl Blocks, eye: DVec3, dt: f64, out: &mut impl Speaker) {
        self.listen_in -= dt;
        if self.listen_in <= 0.0 {
            self.listen_in = LISTEN_OUT;
            self.water = if self.is_water(world, eye) {
                (0.6, None)
            } else {
                self.nearest_water(world, BlockPos::containing(eye))
            };
        }
        let (level, at) = self.water;
        out.set_loop(Loop::Water, level, at);
    }

    /// The water around `eye` that is heard best, and how loud it is.
    fn nearest_water(&self, world: &impl Blocks, eye: BlockPos) -> (f32, Option<DVec3>) {
        let mut best = (0.0, (0.0, None));
        for y in -BELOW..=ABOVE {
            for z in -AROUND..=AROUND {
                for x in -AROUND..=AROUND {
                    let pos = BlockPos::new(eye.x + x, eye.y + y, eye.z + z);
                    let Some(props) = self.props(world, pos).filter(|props| is_water(props)) else {
                        continue;
                    };
                    let level = if props.level > 0 {
                        1.0
                    } else {
                        let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
                        let open = world.block(above) == Some(BlockState::AIR);
                        if open { 0.35 } else { continue }
                    };
                    let away = f64::from(x * x + y * y + z * z).sqrt();
                    let heard = f64::from(level) / (2.0 + away);
                    if heard > best.0 {
                        let middle = pos.min_corner() + DVec3::splat(0.5);
                        best = (heard, (level, Some(middle)));
                    }
                }
            }
        }
        best.1
    }

    /// The air of a cave, where little light comes from the sky, and drops falling in it.
    fn cave(&mut self, world: &impl Blocks, eye: DVec3, dt: f64, out: &mut impl Speaker) {
        let pos = BlockPos::containing(eye);
        let sky = f32::from(world.sky_light(pos));
        let dark = if self.is_water(world, eye) {
            0.0
        } else {
            ((DUSKY - sky) / DUSKY).clamp(0.0, 1.0)
        };
        self.drift(dark, dt, out);
        if self.cave < 0.7 {
            return;
        }
        self.drip_in -= dt;
        if self.drip_in <= 0.0 {
            self.drip_in = 2.0 + 7.0 * self.unit();
            let off = DVec3::new(
                16.0 * self.unit() - 8.0,
                5.0 * self.unit() - 2.0,
                16.0 * self.unit() - 8.0,
            );
            out.play_at(SoundId::Drip, Some(eye + off), 1.0);
        }
    }

    /// Takes the air of a cave towards `dark`, a little per frame.
    fn drift(&mut self, dark: f32, dt: f64, out: &mut impl Speaker) {
        let step = DRIFT * dt as f32;
        self.cave += (dark - self.cave).clamp(-step, step);
        out.set_loop(Loop::Cave, self.cave, None);
    }

    /// From 0 up to 1. Xorshift: only for variety.
    fn unit(&mut self) -> f64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn is_water(props: &StateProps) -> bool {
    props.shape == Shape::Fluid && props.material == Material::Water
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use outcrop_physics::{Body, BodyState, MoveIntent, Voxels, step};

    use super::*;

    fn content() -> Arc<Content> {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Content::load(&[pack]).unwrap()
    }

    /// Air, but for what is put into it.
    struct Room {
        content: Arc<Content>,
        blocks: HashMap<BlockPos, BlockState>,
        sky: u8,
        /// Whether the columns are there.
        loaded: bool,
    }

    impl Room {
        /// With a floor of `name` whose top is at zero.
        fn floored(name: &str) -> Self {
            let mut room = Self {
                content: content(),
                blocks: HashMap::new(),
                sky: 15,
                loaded: true,
            };
            for x in -20..20 {
                for z in -20..20 {
                    room.put(BlockPos::new(x, -1, z), name);
                }
            }
            room
        }

        fn put(&mut self, pos: BlockPos, name: &str) {
            let state = self.content.blocks.state(name).unwrap();
            self.blocks.insert(pos, state);
        }
    }

    impl Blocks for Room {
        fn block(&self, pos: BlockPos) -> Option<BlockState> {
            (self.loaded).then(|| self.blocks.get(&pos).copied().unwrap_or(BlockState::AIR))
        }

        fn sky_light(&self, _: BlockPos) -> u8 {
            self.sky
        }
    }

    #[derive(Default)]
    struct Heard {
        played: Vec<(SoundId, Option<DVec3>, f32)>,
        loops: HashMap<&'static str, (f32, Option<DVec3>)>,
    }

    impl Heard {
        fn ids(&self) -> Vec<SoundId> {
            self.played.iter().map(|(id, _, _)| *id).collect()
        }

        fn cave(&self) -> f32 {
            self.loops["cave"].0
        }

        fn water(&self) -> (f32, Option<DVec3>) {
            self.loops["water"]
        }
    }

    impl Speaker for Heard {
        fn listen(&mut self, _: Listener) {}

        fn play_at(&mut self, id: SoundId, at: Option<DVec3>, level: f32) {
            self.played.push((id, at, level));
        }

        fn set_loop(&mut self, which: Loop, level: f32, at: Option<DVec3>) {
            let name = match which {
                Loop::Water => "water",
                Loop::Cave => "cave",
            };
            self.loops.insert(name, (level, at));
        }
    }

    const FRAME: f64 = 1.0 / 60.0;

    fn ears(feet: DVec3, velocity: DVec3, on_ground: bool) -> Ears {
        Ears {
            listener: Listener {
                position: feet + DVec3::Y * 1.6,
                yaw: 0.0,
            },
            feet,
            velocity,
            on_ground,
            flying: false,
            held: None,
        }
    }

    /// Frames of walking to the east from the middle of the block at zero.
    fn walk(room: &Room, speed: f64, seconds: f64, adjust: impl Fn(&mut Ears)) -> Heard {
        let mut scape = Soundscape::new(Arc::clone(&room.content));
        let mut heard = Heard::default();
        let frames = (seconds / FRAME) as u32;
        for i in 0..=frames {
            let feet = DVec3::new(0.5 + speed * FRAME * f64::from(i), 0.0, 0.5);
            let mut now = ears(feet, DVec3::X * speed, true);
            adjust(&mut now);
            scape.hear(room, now, FRAME, &mut heard);
        }
        heard
    }

    #[test]
    fn steps_sound_of_what_is_underfoot_and_come_with_the_way_walked() {
        for (block, material) in [("stone", Material::Stone), ("sand", Material::Sand)] {
            let room = Room::floored(block);
            let heard = walk(&room, 4.3, 3.0, |_| {});
            // 12.9 blocks, the first step after half a stride.
            assert_eq!(heard.ids(), [SoundId::Step(material); 7], "{block}");
            assert!(heard.played.iter().all(|&(_, _, level)| level == 1.0));
        }
        let room = Room::floored("planks");
        let creeping = walk(&room, 1.3, 3.0, |_| {});
        assert!(!creeping.played.is_empty() && creeping.played[0].2 < 0.5);
        for silent in [
            walk(&room, 0.0, 3.0, |_| {}),
            walk(&room, 4.3, 3.0, |ears| ears.on_ground = false),
            walk(&room, 40.0, 1.0, |ears| ears.flying = true),
        ] {
            assert_eq!(silent.ids(), []);
        }
    }

    #[test]
    fn who_stands_on_an_edge_steps_on_what_holds_them() {
        let mut room = Room::floored("stone");
        for z in -2..3 {
            room.blocks.remove(&BlockPos::new(0, -1, z));
        }
        room.put(BlockPos::new(1, -1, 0), "gravel");
        let scape = Soundscape::new(Arc::clone(&room.content));
        let ground = scape.ground(&room, DVec3::new(0.8, 0.0, 0.5));
        assert_eq!(ground, Material::Gravel);
        // Nothing that holds them: a torch or a plant does not.
        room.put(BlockPos::new(0, -1, 0), "grass_tuft");
        let ground = scape.ground(&room, DVec3::new(0.5, 0.0, 0.5));
        assert_eq!(ground, Material::None);
    }

    /// Plays a walker on the blocks of `room` as the client does, in steps of the simulation,
    /// and listens once per frame. Returns what was heard and where the walker ended.
    fn simulate(
        room: &Room,
        from: DVec3,
        intent: MoveIntent,
        seconds: f64,
        fps: f64,
    ) -> (Heard, DVec3) {
        let world = Voxels::new(&room.content.blocks, |pos| room.block(pos));
        let mut walker = BodyState {
            body: Body::PLAYER,
            position: from,
            velocity: DVec3::ZERO,
            on_ground: false,
        };
        let mut scape = Soundscape::new(Arc::clone(&room.content));
        let mut heard = Heard::default();
        let mut clock = 0.0;
        let now = ears(from, DVec3::ZERO, false);
        scape.hear(room, now, 1.0 / fps, &mut heard);
        for _ in 0..(seconds * fps) as u32 {
            clock += 1.0 / fps;
            while clock > TICK_SECONDS - 1.0e-6 {
                clock -= TICK_SECONDS;
                step(&mut walker, &intent, &world, TICK_SECONDS);
            }
            let now = ears(walker.position, walker.velocity, walker.on_ground);
            scape.hear(room, now, 1.0 / fps, &mut heard);
        }
        (heard, walker.position)
    }

    /// East, which is what yaw a quarter turn walks towards.
    fn eastwards() -> MoveIntent {
        MoveIntent {
            forward: 1.0,
            yaw: std::f32::consts::FRAC_PI_2,
            ..MoveIntent::default()
        }
    }

    fn count(heard: &Heard, wanted: SoundId) -> usize {
        heard.ids().iter().filter(|id| **id == wanted).count()
    }

    #[test]
    fn walking_downhill_and_jumping_along_sound_like_steps() {
        // A terrace that goes down one block every second block.
        let mut room = Room::floored("stone");
        room.blocks.clear();
        for x in -2..40 {
            for z in -1..2 {
                let top = -(x.max(0) / 2);
                room.put(BlockPos::new(x, top - 1, z), "dirt");
            }
        }
        for fps in [144.0, 60.0, 24.0] {
            let (heard, end) = simulate(&room, DVec3::new(0.5, 0.0, 0.5), eastwards(), 4.0, fps);
            assert!(end.y < -6.0, "walked down to {end}");
            assert_eq!(count(&heard, SoundId::Place(Material::Dirt)), 0, "at {fps}");
            let steps = count(&heard, SoundId::Step(Material::Dirt));
            assert!(steps >= 6, "{steps} steps at {fps}");
        }
        let room = Room::floored("dirt");
        let jumping = MoveIntent {
            jump: true,
            ..eastwards()
        };
        let (heard, _) = simulate(&room, DVec3::new(-18.5, 0.0, 0.5), jumping, 4.0, 60.0);
        assert_eq!(count(&heard, SoundId::Place(Material::Dirt)), 0);
        assert!(count(&heard, SoundId::Step(Material::Dirt)) >= 4);
    }

    #[test]
    fn jumping_uphill_sounds_like_steps() {
        // Stairs of whole blocks, one up every second block, taken by jumping.
        let mut room = Room::floored("stone");
        room.blocks.clear();
        for x in -2..40 {
            for z in -1..2 {
                let top = x.max(0) / 2;
                room.put(BlockPos::new(x, top - 1, z), "dirt");
            }
        }
        let jumping = MoveIntent {
            jump: true,
            ..eastwards()
        };
        for fps in [144.0, 60.0, 24.0] {
            let (heard, end) = simulate(&room, DVec3::new(0.5, 0.0, 0.5), jumping, 5.0, fps);
            assert!(end.y >= 6.0, "climbed up to {end}");
            assert_eq!(count(&heard, SoundId::Place(Material::Dirt)), 0, "at {fps}");
            let steps = count(&heard, SoundId::Step(Material::Dirt));
            assert!(steps >= 6, "{steps} steps up to {end} at {fps}");
        }
    }

    #[test]
    fn a_real_fall_thumps_at_any_frame_rate() {
        let room = Room::floored("dirt");
        let thump = SoundId::Place(Material::Dirt);
        // From 40 blocks up, more than 2 blocks go by in a step of the simulation at the end.
        for fps in [144.0, 60.0, 30.0, 10.0, 5.0] {
            for (height, thumps) in [(1.0, 0), (2.25, 0), (3.0, 1), (40.0, 1), (200.0, 1)] {
                let from = DVec3::new(0.5, height, 0.5);
                let (heard, end) = simulate(&room, from, MoveIntent::default(), 5.0, fps);
                assert_eq!(end.y, 0.0);
                assert_eq!(count(&heard, thump), thumps, "{height} blocks at {fps}");
            }
        }
        // Water breaks a fall.
        let mut room = Room::floored("dirt");
        room.put(BlockPos::new(0, 0, 0), "water");
        room.put(BlockPos::new(0, 1, 0), "water");
        let from = DVec3::new(0.5, 20.0, 0.5);
        let (heard, _) = simulate(&room, from, MoveIntent::default(), 5.0, 30.0);
        assert_eq!(heard.ids(), [SoundId::Splash]);
    }

    #[test]
    fn a_slab_beside_the_block_underfoot_is_not_what_is_stepped_on() {
        let mut room = Room::floored("stone");
        // The middle of the body is over the slab, a corner still on the stone.
        room.put(BlockPos::new(1, -1, 0), "planks_slab");
        let scape = Soundscape::new(Arc::clone(&room.content));
        let ground = scape.ground(&room, DVec3::new(1.1, 0.0, 0.5));
        assert_eq!(ground, Material::Stone);
        // Down on the slab itself, it is the slab.
        let ground = scape.ground(&room, DVec3::new(1.5, -0.5, 0.5));
        assert_eq!(ground, Material::Wood);
    }

    #[test]
    fn the_loops_fade_where_nothing_is_loaded() {
        let mut room = Room::floored("stone");
        room.sky = 0;
        room.put(BlockPos::new(3, 0, 0), "water");
        let mut scape = Soundscape::new(Arc::clone(&room.content));
        let mut heard = Heard::default();
        let stand = ears(DVec3::new(0.5, 0.0, 0.5), DVec3::ZERO, true);
        for _ in 0..600 {
            scape.hear(&room, stand, FRAME, &mut heard);
        }
        assert_eq!((heard.cave(), heard.water().0), (1.0, 0.35));
        room.loaded = false;
        let played = heard.played.len();
        for _ in 0..600 {
            scape.hear(&room, stand, FRAME, &mut heard);
        }
        assert_eq!((heard.cave(), heard.water()), (0.0, (0.0, None)));
        assert_eq!(heard.played.len(), played, "nor do drops fall");
    }

    #[test]
    fn the_way_into_water_splashes_once_and_wading_sounds_wet() {
        let mut room = Room::floored("stone");
        for x in 2..12 {
            room.put(BlockPos::new(x, 0, 0), "water");
        }
        let heard = walk(&room, 4.3, 2.0, |_| {});
        let ids = heard.ids();
        assert_eq!(ids.iter().filter(|id| **id == SoundId::Splash).count(), 1);
        assert!(ids.contains(&SoundId::Step(Material::Water)), "{ids:?}");
        // Bobbing at the surface does not chatter.
        let mut scape = Soundscape::new(Arc::clone(&room.content));
        let mut heard = Heard::default();
        for i in 0..12 {
            let y = if i % 2 == 0 { 1.2 } else { 0.5 };
            let feet = DVec3::new(5.5, y, 0.5);
            scape.hear(&room, ears(feet, DVec3::ZERO, false), FRAME, &mut heard);
        }
        assert_eq!(heard.ids(), [SoundId::Splash]);
        assert_eq!(heard.played[0].2, 0.25);
        // Put there at once, as by a teleport, is no way in.
        let mut heard = Heard::default();
        let mut scape = Soundscape::new(Arc::clone(&room.content));
        for x in [-9.5, 8.5] {
            let feet = DVec3::new(x, 0.0, 0.5);
            scape.hear(&room, ears(feet, DVec3::ZERO, true), FRAME, &mut heard);
        }
        assert_eq!(heard.ids(), []);
    }

    #[test]
    fn flowing_water_is_heard_louder_than_a_still_pool() {
        let mut room = Room::floored("stone");
        let listen = |room: &Room| {
            let mut scape = Soundscape::new(Arc::clone(&room.content));
            let mut heard = Heard::default();
            let at = ears(DVec3::new(0.5, 0.0, 0.5), DVec3::ZERO, true);
            scape.hear(room, at, FRAME, &mut heard);
            heard.water()
        };
        assert_eq!(listen(&room), (0.0, None));
        room.put(BlockPos::new(3, 0, 0), "water");
        let middle = DVec3::new(3.5, 0.5, 0.5);
        assert_eq!(listen(&room), (0.35, Some(middle)));
        room.put(BlockPos::new(-5, 0, 0), "water[level=3]");
        let middle = DVec3::new(-4.5, 0.5, 0.5);
        assert_eq!(listen(&room), (1.0, Some(middle)));
        // Under water it is all around.
        room.put(BlockPos::new(0, 1, 0), "water");
        assert_eq!(listen(&room), (0.6, None));
    }

    #[test]
    fn caves_sound_where_the_sky_gives_no_light_and_drip() {
        let mut room = Room::floored("stone");
        let mut scape = Soundscape::new(Arc::clone(&room.content));
        let mut heard = Heard::default();
        let stand = ears(DVec3::new(0.5, 0.0, 0.5), DVec3::ZERO, true);
        let mut wait = |room: &Room, heard: &mut Heard, seconds: u32| {
            for _ in 0..seconds * 60 {
                scape.hear(room, stand, FRAME, heard);
            }
        };
        wait(&room, &mut heard, 20);
        assert_eq!((heard.cave(), heard.ids().len()), (0.0, 0));
        room.sky = 0;
        wait(&room, &mut heard, 1);
        let early = heard.cave();
        assert!((0.3..0.5).contains(&early), "{early}");
        wait(&room, &mut heard, 30);
        assert_eq!(heard.cave(), 1.0);
        let drips = heard.ids();
        assert!(drips.len() >= 3 && drips.iter().all(|id| *id == SoundId::Drip));
        room.sky = 4;
        wait(&room, &mut heard, 5);
        assert_eq!(heard.cave(), 0.5);
    }

    #[test]
    fn taking_another_block_in_the_hand_clicks() {
        let room = Room::floored("stone");
        let mut scape = Soundscape::new(Arc::clone(&room.content));
        let mut heard = Heard::default();
        for item in [1, 1, 2, 2, 1] {
            let mut now = ears(DVec3::new(0.5, 0.0, 0.5), DVec3::ZERO, true);
            now.held = Some(ItemId(item));
            scape.hear(&room, now, FRAME, &mut heard);
        }
        assert_eq!(heard.ids(), [SoundId::Click; 2]);
    }

    #[test]
    fn edits_sound_of_their_block_and_in_the_middle_of_it() {
        let content = content();
        let blocks = &content.blocks;
        let state = |name| blocks.state(name).unwrap();
        let pos = BlockPos::new(2, -3, 4);
        let mut noises = Noises::default();
        noises.note(blocks, pos, Some(state("sand")), BlockState::AIR);
        noises.note(blocks, pos, Some(BlockState::AIR), state("glass"));
        let at = DVec3::new(2.5, -2.5, 4.5);
        let expected = [
            SoundId::Break(Material::Sand),
            SoundId::Place(Material::Glass),
        ]
        .map(|id| Noise { id, at });
        assert_eq!(noises.take().collect::<Vec<_>>(), expected);
        // No more than a few wait for someone to listen.
        for _ in 0..2 * MOST_NOISES {
            noises.note(blocks, pos, None, state("stone"));
        }
        assert_eq!(noises.take().count(), MOST_NOISES);
        assert_eq!(noises.take().count(), 0);
    }
}
