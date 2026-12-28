//! Breaking and placing blocks, ahead of the server.
//!
//! An edit is on the screen before the server knows of it. For every place with an edit that has
//! no answer yet, [`Edits`] remembers what the server last said is there, and keeps that up to
//! date while the player goes on seeing their own version. The answer to the last edit of a place
//! ends that: the server has said what is there by then, whether it agreed or not, so what it
//! said is shown. Nothing is ever undone step by step, and so nothing can be undone twice. The
//! same goes for light, which is only a guess until the server's comes, or fails to.
//!
//! Stairs next to an edit join it or let go in the same moment. That is no edit of its own: it
//! follows from what the server last said and from the edits that are open, and is worked out anew
//! whenever one of these changes. So what the server says of these stairs is seen at once.

use std::sync::Arc;

use glam::DVec3;
use outcrop_content::{BlockRegistry, Content, Property, Shape, StateProps};
use outcrop_physics::{
    Aabb, FULL, REACH, enter, is_breakable, is_in_the_way, is_target, joined_around, looks_of,
    place_at, placed_state,
};
use outcrop_protocol::ClientMsg;
use outcrop_types::{Axis, BlockPos, BlockState, Direction, ItemId, LocalPos, SectionPos};
use outcrop_world::{Column, Light, LightSection, RayHit, raycast};

use crate::{Action, ActionState, ClientWorld};

/// Seconds that a button is held before it acts again, and between any two times after that.
const FIRST_REPEAT: f64 = 0.25;
const REPEAT: f64 = 0.2;

/// What the two buttons do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Break,
    Place,
}

impl Tool {
    pub const ALL: [Self; 2] = [Self::Break, Self::Place];

    fn action(self) -> Action {
        match self {
            Self::Break => Action::Break,
            Self::Place => Action::Place,
        }
    }
}

/// Which block the player places, and when their buttons act.
///
/// Until there is an inventory, everything that some item places can be placed without end.
#[derive(Debug)]
pub struct Hand {
    /// In the order of the items.
    palette: Vec<(ItemId, BlockState)>,
    at: usize,
    /// Seconds until a button that is held acts again, by [`Tool`].
    wait: [f64; Tool::ALL.len()],
}

impl Hand {
    pub(crate) fn new(content: &Content) -> Self {
        let items = (0..content.items.len()).map(|i| ItemId(i as u16));
        let palette = items
            .filter_map(|item| Some((item, content.items.get(item)?.places?)))
            // What can neither be broken nor built over could never be taken back.
            .filter(|(_, state)| {
                let props = content.blocks.props(*state);
                is_breakable(props) || props.replaceable
            });
        Self {
            palette: palette.collect(),
            at: 0,
            wait: [0.0; Tool::ALL.len()],
        }
    }

    /// The item whose block is placed. `None` if no item places any.
    pub fn item(&self) -> Option<ItemId> {
        self.palette.get(self.at).map(|(item, _)| *item)
    }

    /// The place of [`Self::item`] in the palette, from 1, and how many there are.
    pub fn place(&self) -> (usize, usize) {
        let count = self.palette.len();
        (count.min(self.at + 1), count)
    }

    /// Takes an item in the hand. Returns false if it is not in the palette.
    pub fn take(&mut self, item: ItemId) -> bool {
        let found = self.palette.iter().position(|(other, _)| *other == item);
        self.at = found.unwrap_or(self.at);
        found.is_some()
    }

    pub(crate) fn state(&self) -> Option<BlockState> {
        self.palette.get(self.at).map(|(_, state)| *state)
    }

    pub(crate) fn choose(&mut self, actions: &ActionState) {
        let count = self.palette.len().max(1);
        if actions.pressed(Action::NextBlock) {
            self.at = (self.at + 1) % count;
        }
        if actions.pressed(Action::PreviousBlock) {
            self.at = (self.at + count - 1) % count;
        }
    }

    /// Whether the player wants this in this frame. If something comes of it, say so with
    /// [`Self::acted`]; until then a button that is held keeps trying.
    pub(crate) fn wants(&mut self, tool: Tool, actions: &ActionState, dt: f64) -> bool {
        let wait = &mut self.wait[tool as usize];
        if actions.pressed(tool.action()) {
            *wait = 0.0;
            return true;
        }
        *wait -= dt;
        actions.held(tool.action()) && *wait <= 0.0
    }

    pub(crate) fn acted(&mut self, tool: Tool, actions: &ActionState) {
        self.wait[tool as usize] = if actions.pressed(tool.action()) {
            FIRST_REPEAT
        } else {
            REPEAT
        };
    }
}

/// What the player looks at, if it is within reach. A look goes past what a block does not fill.
pub(crate) fn look_at(
    world: &ClientWorld,
    blocks: &BlockRegistry,
    eye: DVec3,
    forward: DVec3,
) -> Option<RayHit> {
    let dir = forward.try_normalize()?;
    let mut nearest = None;
    let hit = raycast(eye, dir, REACH, |pos| {
        let props = world.block(pos).map(|state| blocks.props(state));
        let Some(props) = props.filter(|props| is_target(props)) else {
            return false;
        };
        let parts = looks_of(props);
        // The walk itself is exact at the edges of whole blocks.
        if *parts == FULL {
            return true;
        }
        let from = eye - pos.min_corner();
        nearest = (parts.iter())
            .filter_map(|part| enter(part, from, dir))
            .filter(|(distance, _)| *distance <= REACH)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        nearest.is_some()
    })?;
    let (distance, face) = nearest.unwrap_or((hit.distance, hit.face));
    Some(RayHit {
        pos: hit.pos,
        face,
        distance,
    })
}

/// A change to one block, and how to ask for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Edit {
    pub pos: BlockPos,
    pub state: BlockState,
    ask: Ask,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Break,
    Place { against: BlockPos, face: Direction },
}

impl Edit {
    /// `None` if the server would refuse.
    pub fn breaking(world: &ClientWorld, blocks: &BlockRegistry, hit: &RayHit) -> Option<Self> {
        let there = world.block(hit.pos)?;
        (hit.pos.in_world() && is_breakable(blocks.props(there))).then_some(Self {
            pos: hit.pos,
            state: BlockState::AIR,
            ask: Ask::Break,
        })
    }

    /// `None` if the block cannot be fixed there, or if the server would refuse, as it does if the
    /// block would be inside the player, whose box is `body`.
    pub fn placing(
        world: &ClientWorld,
        blocks: &BlockRegistry,
        hit: &RayHit,
        block: BlockState,
        aim: &Aim,
        body: &Aabb,
    ) -> Option<Self> {
        let pos = place_at(blocks, |pos| world.block(pos), hit.pos, hit.face)?;
        // What gives way, such as grass, stands on the ground, and so does what takes its place.
        let face = if pos == hit.pos {
            Direction::Up
        } else {
            hit.face
        };
        let state = turned(blocks, block, face, aim)?;
        let state = placed_state(blocks, |pos| world.block(pos), pos, state);
        (!is_in_the_way(blocks.props(state), pos, body)).then_some(Self {
            pos,
            state,
            ask: Ask::Place {
                against: hit.pos,
                face: hit.face,
            },
        })
    }

    pub fn message(&self, seq: u32) -> ClientMsg {
        match self.ask {
            Ask::Break => ClientMsg::BreakBlock { seq, pos: self.pos },
            Ask::Place { against, face } => ClientMsg::PlaceBlock {
                seq,
                against,
                face,
                state: self.state,
            },
        }
    }
}

/// Where the player looks while they place a block, as far as the block turns by it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Aim {
    /// The side that is ahead of the player.
    pub ahead: Direction,
    /// Whether they look at the upper half of the block they place against.
    pub high: bool,
}

impl Aim {
    pub fn new(eye: DVec3, forward: DVec3, yaw: f32, hit: &RayHit) -> Self {
        let height = eye.y + forward.y * hit.distance - f64::from(hit.pos.y);
        // Not from `forward`, which has no such side if they look straight up or down.
        let (east, north) = yaw.sin_cos();
        let ahead = match (east.abs() > north.abs(), east > 0.0, north > 0.0) {
            (true, true, _) => Direction::East,
            (true, false, _) => Direction::West,
            (false, _, true) => Direction::North,
            (false, _, false) => Direction::South,
        };
        Self {
            ahead,
            high: height > 0.5,
        }
    }
}

/// The state that a block is placed in, against the side `face` of another: each of its
/// properties takes the value that follows from how it was placed, and the others stay as they
/// are in `block`. `None` if it cannot be fixed to that side. What follows from the blocks around
/// it comes after this, see [`placed_state`].
fn turned(
    blocks: &BlockRegistry,
    block: BlockState,
    face: Direction,
    aim: &Aim,
) -> Option<BlockState> {
    let name = blocks.name(block);
    let Some((name, list)) = (name.strip_suffix(']')).and_then(|name| name.split_once('[')) else {
        return Some(block);
    };
    let mut values = Vec::new();
    for pair in list.split(',') {
        let (key, before) = pair.split_once('=')?;
        let is = |property: Property| key == property.name();
        let value = if is(Property::Axis) {
            // It lies along the way it was put there.
            match face.axis() {
                Axis::X => "x",
                Axis::Y => "y",
                Axis::Z => "z",
            }
        } else if is(Property::Facing) {
            // Stairs rise away from the player, who can walk up them. The front of a cube looks
            // back at them.
            side_name(if blocks.props(block).shape == Shape::Cube {
                aim.ahead.opposite()
            } else {
                aim.ahead
            })?
        } else if is(Property::Half) {
            // The half next to what was clicked, or the one that was pointed at.
            let upper = match face {
                Direction::Up => false,
                Direction::Down => true,
                _ => aim.high,
            };
            if upper { "top" } else { "bottom" }
        } else if is(Property::Mount) {
            match face {
                Direction::Up => "floor",
                // Nothing hangs from a ceiling: there is no name for that side.
                _ => side_name(face.opposite())?,
            }
        } else {
            before
        };
        values.push(format!("{key}={value}"));
    }
    let state = blocks.state(&format!("{name}[{}]", values.join(",")));
    Some(state.unwrap_or(block))
}

/// What a side is called in a state string. `None` for up and down.
fn side_name(side: Direction) -> Option<&'static str> {
    match side {
        Direction::North => Some("north"),
        Direction::South => Some("south"),
        Direction::West => Some("west"),
        Direction::East => Some("east"),
        Direction::Up | Direction::Down => None,
    }
}

/// A place where the player sees something that the server has not agreed to yet.
#[derive(Clone, Copy, Debug)]
struct Place {
    pos: BlockPos,
    /// Number of the last edit there.
    seq: u32,
    /// What was there when the first of them began.
    before: BlockState,
    /// What the player sees.
    shown: BlockState,
    /// What the server last said is there, and the light that goes with it.
    truth: BlockState,
    light: Light,
}

/// A place that is as the server says, but whose light is still a guess. The light comes right
/// after the answer, if there is any: where the server found the same as before, it says nothing.
#[derive(Clone, Copy, Debug)]
struct Guess {
    pos: BlockPos,
    /// What the server last said.
    light: Light,
    /// Seconds until that counts, if nothing else is heard.
    wait: f64,
}

/// Stairs next to an open edit that join otherwise by it than the server has said so far. Only the
/// corner is another one, which makes no difference to their light.
#[derive(Clone, Copy, Debug)]
struct Bent {
    pos: BlockPos,
    /// What the server last said is there.
    truth: BlockState,
}

/// How long a guess stays. Long enough for light that comes with the answer, also if it takes a
/// few frames to read. Light that comes even later is still taken in then.
const PATIENCE: f64 = 0.25;

/// The edits that the server has not answered.
#[derive(Debug, Default)]
pub(crate) struct Edits {
    /// Of the last edit.
    seq: u32,
    /// Few, so they are searched one by one.
    places: Vec<Place>,
    /// Never at one of the `places`.
    guesses: Vec<Guess>,
    /// Each next to one of the `places`, and never at one.
    bent: Vec<Bent>,
    refused: u32,
}

impl Edits {
    /// The number that the next edit gets.
    pub fn next(&self) -> u32 {
        self.seq + 1
    }

    /// How many places the server has not agreed to yet.
    pub fn len(&self) -> usize {
        self.places.len()
    }

    /// How many edits the server has refused.
    pub fn refused(&self) -> u32 {
        self.refused
    }

    /// Shows an edit that is on its way to the server under the number [`Self::next`].
    pub fn predict(&mut self, world: &mut ClientWorld, blocks: &BlockRegistry, edit: &Edit) {
        self.seq += 1;
        let (Some(there), Some(light)) = (world.block(edit.pos), world.light(edit.pos)) else {
            return;
        };
        // What is seen there may still be a guess, which must not pass for the server's word.
        let bent = self.bent.iter().position(|bent| bent.pos == edit.pos);
        let truth = bent.map_or(there, |i| self.bent.swap_remove(i).truth);
        let guess = self.guesses.iter().position(|guess| guess.pos == edit.pos);
        let light = guess.map_or(light, |i| self.guesses.swap_remove(i).light);
        let i = (self.places.iter())
            .position(|place| place.pos == edit.pos)
            .unwrap_or_else(|| {
                self.places.push(Place {
                    pos: edit.pos,
                    seq: self.seq,
                    before: truth,
                    shown: truth,
                    truth,
                    light,
                });
                self.places.len() - 1
            });
        let place = &mut self.places[i];
        (place.seq, place.shown) = (self.seq, edit.state);
        show(world, blocks, place);
        self.join(world, blocks);
    }

    /// Lets stairs at and next to open edits join what is around them now, as the server will when
    /// it gets to these edits, and all others be as it says.
    fn join(&mut self, world: &mut ClientWorld, blocks: &BlockRegistry) {
        for place in &mut self.places {
            let joined = blocks.joined(place.shown, place.pos, |pos| world.block(pos));
            if let Some(joined) = joined.filter(|joined| *joined != place.shown) {
                place.shown = joined;
                show(world, blocks, place);
            }
        }
        // One corner does not depend on another, so the order makes no difference.
        for place in &self.places {
            let around = joined_around(blocks, |pos| world.block(pos), place.pos);
            for (pos, joined) in around.into_iter().flatten() {
                let Some(there) = world.block(pos).filter(|there| *there != joined) else {
                    continue;
                };
                if self.places.iter().any(|place| place.pos == pos) {
                    continue;
                }
                if !self.bent.iter().any(|bent| bent.pos == pos) {
                    self.bent.push(Bent { pos, truth: there });
                }
                set_corner(world, pos, joined);
            }
        }
        let places = &self.places;
        self.bent.retain(|bent| {
            let mut sides = Direction::ALL.into_iter().map(|side| bent.pos.step(side));
            let follows = sides.any(|pos| places.iter().any(|place| place.pos == pos));
            if !follows {
                set_corner(world, bent.pos, bent.truth);
            }
            follows
        });
    }

    /// Blocks are not what they were, says the server.
    pub fn change_blocks(
        &mut self,
        world: &mut ClientWorld,
        registry: &BlockRegistry,
        section: SectionPos,
        mut blocks: Vec<(LocalPos, BlockState)>,
    ) {
        if self
            .places
            .iter()
            .any(|place| place.pos.section() == section)
        {
            blocks.retain(|&(local, state)| {
                let pos = section.block(local);
                let place = self.places.iter_mut().find(|place| place.pos == pos);
                place.map(|place| place.truth = state).is_none()
            });
        }
        let is_told = |pos: BlockPos| {
            let mut told = blocks.iter().map(|&(local, _)| section.block(local));
            pos.section() == section && told.any(|told| told == pos)
        };
        self.bent.retain(|bent| !is_told(bent.pos));
        world.set_blocks(section, &blocks);
        self.join(world, registry);
    }

    pub fn change_light(
        &mut self,
        world: &mut ClientWorld,
        blocks: &BlockRegistry,
        section: SectionPos,
        light: Arc<LightSection>,
    ) {
        world.set_light(section, light);
        self.guesses.retain(|guess| guess.pos.section() != section);
        for place in &mut self.places {
            if place.pos.section() == section
                && let Some(light) = world.light(place.pos)
            {
                place.light = light;
                show(world, blocks, place);
            }
        }
    }

    /// A column has come, perhaps in place of an older one. It holds only what the server knows.
    pub fn load(&mut self, world: &mut ClientWorld, blocks: &BlockRegistry, column: Arc<Column>) {
        let pos = column.pos;
        world.load(column);
        self.guesses.retain(|guess| guess.pos.column() != pos);
        self.bent.retain(|bent| bent.pos.column() != pos);
        for place in &mut self.places {
            if place.pos.column() == pos
                && let (Some(truth), Some(light)) = (world.block(place.pos), world.light(place.pos))
            {
                (place.truth, place.light) = (truth, light);
                show(world, blocks, place);
            }
        }
        self.join(world, blocks);
    }

    /// The server has dealt with all edits up to number `seq`, and has said before this what is
    /// there now.
    pub fn answer(
        &mut self,
        world: &mut ClientWorld,
        blocks: &BlockRegistry,
        seq: u32,
        accepted: bool,
    ) {
        self.refused += u32::from(!accepted);
        self.places.retain(|place| {
            if place.seq > seq {
                return true;
            }
            // Light that belongs to an accepted edit comes after the answer. Until then what was
            // guessed is better than what was there before. Stairs may join otherwise by an edit that
            // is still open, which makes no difference to their light.
            let is_as_shown = blocks.alone(place.truth) == blocks.alone(place.shown);
            if is_as_shown && place.truth != place.before {
                set_corner(world, place.pos, place.truth);
                self.guesses.push(Guess {
                    pos: place.pos,
                    light: place.light,
                    wait: PATIENCE,
                });
            } else {
                world.set_voxel(place.pos, place.truth, place.light, false);
            }
            false
        });
        self.join(world, blocks);
    }

    /// Gives up guesses that the server has not replaced. A guess can be wrong where the server
    /// has nothing to say: it may have come through a hole that was refused.
    pub fn settle(&mut self, world: &mut ClientWorld, dt: f64) {
        self.guesses.retain_mut(|guess| {
            guess.wait -= dt;
            let over = guess.wait <= 0.0;
            if over && let Some(there) = world.block(guess.pos) {
                world.set_voxel(guess.pos, there, guess.light, false);
            }
            !over
        });
    }
}

/// Shows other stairs of the same kind, which does nothing to their light.
fn set_corner(world: &mut ClientWorld, pos: BlockPos, state: BlockState) {
    if let Some(light) = world.light(pos) {
        world.set_voxel(pos, state, light, true);
    }
}

/// Shows the player's version of a place, with the light that the server will probably find.
fn show(world: &mut ClientWorld, blocks: &BlockRegistry, place: &Place) {
    let light = guess_light(world, blocks, place);
    world.set_voxel(place.pos, place.shown, light, true);
}

/// By the rule of the light engine, but only for this one voxel: as bright as the brightest
/// neighbour, less what entering costs.
fn guess_light(world: &ClientWorld, blocks: &BlockRegistry, place: &Place) -> Light {
    let props = blocks.props(place.shown);
    let was = blocks.props(place.truth);
    let of = |props: &StateProps| (props.light_filter, props.light_emission);
    if of(props) == of(was) {
        return place.light;
    }
    let cost = props.light_filter.max(1);
    let (mut sky, mut block) = (0, props.light_emission);
    for side in Direction::ALL {
        let Some(light) = world.light(place.pos.step(side)) else {
            continue;
        };
        // Sky light falls through what is clear without a loss.
        let falls = side == Direction::Up && props.light_filter == 0;
        sky = sky.max(light.sky().saturating_sub(if falls { 0 } else { cost }));
        block = block.max(light.block().saturating_sub(cost));
    }
    Light::new(sky, block)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn content() -> Arc<Content> {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Content::load(&[pack]).unwrap()
    }

    const SIDES: [(Direction, &str); 4] = [
        (Direction::North, "north"),
        (Direction::South, "south"),
        (Direction::West, "west"),
        (Direction::East, "east"),
    ];

    /// The name of the state that `name` is placed in.
    fn placed(content: &Content, name: &str, face: Direction, aim: Aim) -> Option<String> {
        let blocks = &content.blocks;
        let state = turned(blocks, blocks.state(name).unwrap(), face, &aim)?;
        Some(blocks.name(state).to_owned())
    }

    fn aims() -> impl Iterator<Item = Aim> {
        SIDES
            .into_iter()
            .flat_map(|(ahead, _)| [false, true].map(|high| Aim { ahead, high }))
    }

    #[test]
    fn what_has_an_axis_lies_along_the_way_it_was_placed() {
        let content = content();
        for face in Direction::ALL {
            let axis = ["x", "y", "z"][face.axis() as usize];
            for aim in aims() {
                for before in ["log[axis=x]", "log[axis=y]", "log[axis=z]"] {
                    let log = placed(&content, before, face, aim).unwrap();
                    assert_eq!(log, format!("log[axis={axis}]"));
                }
                assert_eq!(placed(&content, "stone", face, aim).unwrap(), "stone");
            }
        }
    }

    #[test]
    fn slabs_and_stairs_fill_the_half_that_was_clicked_and_stairs_rise_ahead() {
        let content = content();
        for face in Direction::ALL {
            for aim in aims() {
                let half = match (face, aim.high) {
                    (Direction::Up, _) => "bottom",
                    (Direction::Down, _) => "top",
                    (_, true) => "top",
                    (_, false) => "bottom",
                };
                let slab = placed(&content, "cobble_slab", face, aim).unwrap();
                assert_eq!(slab, format!("cobble_slab[half={half}]"));
                let state = content.blocks.state("cobble_stairs").unwrap();
                let stairs = turned(&content.blocks, state, face, &aim).unwrap();
                let props = content.blocks.props(stairs);
                assert_eq!((props.facing, props.upper), (aim.ahead, half == "top"));
            }
        }
    }

    #[test]
    fn a_cube_with_a_front_faces_the_player() {
        let content = content();
        for face in Direction::ALL {
            for aim in aims() {
                let chest = placed(&content, "chest", face, aim).unwrap();
                let front = format!("{:?}", aim.ahead.opposite()).to_lowercase();
                assert_eq!(chest, format!("chest[facing={front}]"));
                // It is not lit by being placed.
                let furnace = placed(&content, "furnace", face, aim).unwrap();
                assert_eq!(furnace, format!("furnace[facing={front},lit=false]"));
            }
        }
    }

    #[test]
    fn a_torch_is_fixed_to_what_was_clicked_but_never_to_a_ceiling() {
        let content = content();
        for aim in aims() {
            let torch = |face| placed(&content, "torch", face, aim);
            assert_eq!(torch(Direction::Up).unwrap(), "torch[mount=floor]");
            assert_eq!(torch(Direction::Down), None);
            for (side, name) in SIDES {
                // The block that it is fixed to is on the other side of the face from the torch.
                let expected = format!("torch[mount={name}]");
                assert_eq!(torch(side.opposite()).unwrap(), expected);
            }
        }
    }

    #[test]
    fn what_is_ahead_goes_by_the_yaw_alone() {
        let hit = RayHit {
            pos: BlockPos::new(0, 64, 0),
            face: Direction::Up,
            distance: 2.0,
        };
        // Clockwise from the north, as seen from above.
        let clockwise = [0, 3, 1, 2].map(|i| SIDES[i].0);
        for (turns, side) in clockwise.into_iter().enumerate() {
            for off in [-0.7, 0.0, 0.7] {
                let yaw = turns as f32 * std::f32::consts::FRAC_PI_2 + off;
                let eye = DVec3::new(0.5, 67.0, 0.5);
                let aim = Aim::new(eye, DVec3::NEG_Y, yaw, &hit);
                assert_eq!(aim.ahead, side, "yaw {yaw}");
            }
        }
        for (height, high) in [(64.2, false), (64.8, true)] {
            let eye = DVec3::new(0.5, height, 2.5);
            let aim = Aim::new(eye, DVec3::NEG_Z, 0.0, &hit);
            assert_eq!(aim.high, high);
        }
    }

    fn press(action: Action) -> ActionState {
        let mut actions = ActionState::default();
        actions.press(action);
        actions
    }

    #[test]
    fn the_hand_goes_round_all_that_can_be_placed_and_taken_back() {
        let content = content();
        let mut hand = Hand::new(&content);
        let (_, count) = hand.place();
        assert!(count > 5);
        let first = hand.item();
        let mut seen = Vec::new();
        for _ in 0..count {
            // The next block takes the place of what cannot be broken, such as water.
            let props = content.blocks.props(hand.state().unwrap());
            assert!(is_breakable(props) || props.replaceable);
            seen.push(hand.item().unwrap());
            hand.choose(&press(Action::NextBlock));
        }
        assert_eq!(hand.item(), first);
        seen.sort_unstable_by_key(|item| item.0);
        seen.dedup();
        assert_eq!(seen.len(), count);
        hand.choose(&press(Action::PreviousBlock));
        assert_eq!(hand.place(), (count, count));

        let planks = content.items.id("planks").unwrap();
        assert!(hand.take(planks) && hand.item() == Some(planks));
        // It stays as it was if there is no such thing.
        assert!(!hand.take(content.items.id("bedrock").unwrap()));
        assert_eq!(hand.item(), Some(planks));
    }

    /// The times at which a button that is held for a second acts, if each time something comes
    /// of it.
    #[test]
    fn a_button_that_is_held_acts_again_and_again() {
        let content = content();
        let mut hand = Hand::new(&content);
        let mut actions = press(Action::Break);
        let mut acts = Vec::new();
        for frame in 0..64 {
            if hand.wants(Tool::Break, &actions, 1.0 / 64.0) {
                hand.acted(Tool::Break, &actions);
                acts.push(frame);
            }
            assert!(!hand.wants(Tool::Place, &actions, 1.0 / 64.0));
            actions.end_frame();
        }
        assert_eq!(acts, [0, 16, 29, 42, 55]);
        actions.release(Action::Break);
        assert!(!hand.wants(Tool::Break, &actions, 9.0));
    }
}
