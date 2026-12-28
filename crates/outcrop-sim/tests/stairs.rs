//! Stairs that join in corners, as a client sees it, in plans seen from above.
//!
//! In a plan each sign is a block: `^`, `v`, `<` and `>` are stairs that rise that way, north
//! being up, and `n`, `s`, `w` and `e` the same in the other half of the block. A picture shows
//! four quarters of each block: `#` where stairs are raised, `.` where they are low, and `,` where
//! there are none.

mod common;

use std::sync::Arc;

use common::{BOTH, TestClient, config, content, settle};
use glam::DVec3;
use outcrop_content::{Corner, Shape};
use outcrop_protocol::{ClientMsg, ColumnGenerator, ServerMsg};
use outcrop_sim::{Sim, TransportKind};
use outcrop_types::{BlockPos, BlockState, ColumnPos, Direction};
use outcrop_world::{Column, ColumnStage, Section};

/// The place of the upper left sign of a plan. Four columns meet right behind it.
const CORNER: BlockPos = BlockPos::new(31, 64, 31);

/// Rock with some blocks on it that nobody has put there.
struct Flat(Vec<(BlockPos, BlockState)>);

impl ColumnGenerator for Flat {
    fn generate(&self, pos: ColumnPos) -> Column {
        let mut column = Column::empty(pos);
        let stone = content().blocks.state("stone").unwrap();
        column.sections[..6].fill(Arc::new(Section::uniform(stone)));
        for &(at, state) in self.0.iter().filter(|(at, _)| at.column() == pos) {
            column.set(at, state);
        }
        column.recompute_heights(|state| !state.is_air());
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        // Above the plans, out of their way and near enough.
        BlockPos::new(CORNER.x + 1, CORNER.y + 3, CORNER.z + 1)
    }

    fn version(&self) -> u32 {
        1
    }
}

struct Yard {
    sim: Sim,
    client: TestClient,
    seq: u32,
    /// How many more edits the server takes at once.
    left: u32,
    half: &'static str,
    /// Whether all stairs are supposed to be right after every tick.
    strict: bool,
}

const HALVES: [&str; 2] = ["bottom", "top"];

fn each(mut test: impl FnMut(Yard)) {
    for transport in BOTH {
        for half in HALVES {
            test(Yard::new(transport, half, Vec::new()));
        }
    }
}

fn at(x: i32, z: i32) -> BlockPos {
    BlockPos::new(CORNER.x + x, CORNER.y, CORNER.z + z)
}

fn signs(plan: &str) -> impl Iterator<Item = (i32, i32, char)> {
    let rows = (0..).zip(plan.split_whitespace());
    rows.flat_map(|(z, row)| (0..).zip(row.chars()).map(move |(x, sign)| (x, z, sign)))
}

impl Yard {
    fn new(
        transport: TransportKind,
        half: &'static str,
        there: Vec<(BlockPos, BlockState)>,
    ) -> Self {
        let mut sim = Sim::new(config(Flat(there), transport)).unwrap();
        let mut client = TestClient::join(&mut sim, 2);
        settle(&mut sim, &mut client);
        client.move_to(at(1, 1).min_corner() + DVec3::new(0.5, 2.0, 0.5));
        let mut yard = Self {
            sim,
            client,
            seq: 0,
            left: 0,
            half,
            strict: true,
        };
        yard.strict = yard.is_right();
        yard.wait(40);
        yard
    }

    fn wait(&mut self, ticks: u32) {
        (0..ticks).for_each(|_| self.tick());
    }

    /// Takes in what the server says. In the end of every tick, stairs are as their neighbours
    /// make them, so nobody ever gets to see a wrong one.
    fn tick(&mut self) {
        self.sim.tick();
        self.left = (self.left + 1).min(40);
        self.client.read();
        for msg in self.client.other.drain(..) {
            match msg {
                ServerMsg::BlocksChanged { section, blocks } => {
                    let column = self.client.columns.get_mut(&section.column()).unwrap();
                    for (local, state) in blocks {
                        Arc::make_mut(column).set(section.block(local), state);
                    }
                }
                ServerMsg::EditResult { accepted, .. } => assert!(accepted),
                _ => {}
            }
        }
        assert!(self.is_right() || !self.strict);
    }

    /// Whether all stairs are as those next to them make them.
    fn is_right(&self) -> bool {
        let mut places = (-1..6).flat_map(|x| (-1..6).map(move |z| at(x, z)));
        places.all(|pos| {
            let state = self.get(pos);
            let get = |pos| Some(self.get(pos));
            content().blocks.joined(state, pos, get) == Some(state)
        })
    }

    fn get(&self, pos: BlockPos) -> BlockState {
        self.client.columns[&pos.column()].get(pos)
    }

    /// Does an edit, all of which happens in one tick.
    fn edit(&mut self, edit: impl FnOnce(u32) -> ClientMsg) {
        if self.left == 0 {
            self.wait(40);
        }
        self.left -= 1;
        self.seq += 1;
        self.client.send(edit(self.seq));
        self.tick();
    }

    fn state(&self, x: i32, z: i32, sign: char) -> BlockState {
        let other = if self.half == "top" { "bottom" } else { "top" };
        let (facing, half) = match sign {
            '^' => ("north", self.half),
            'v' => ("south", self.half),
            '<' => ("west", self.half),
            '>' => ("east", self.half),
            'n' => ("north", other),
            's' => ("south", other),
            'w' => ("west", other),
            'e' => ("east", other),
            '_' => return content().blocks.state("planks_slab").unwrap(),
            'o' => return content().blocks.state("stone").unwrap(),
            _ => panic!("{sign}"),
        };
        // What they are made of makes no difference.
        let block = ["planks", "cobble"][(x + z) as usize % 2];
        // And a client may say anything about the corner.
        let corner = Corner::ALL[(3 * x + z) as usize % 5].name();
        let name = format!("{block}_stairs[facing={facing},half={half},corner={corner}]");
        content().blocks.state(&name).unwrap()
    }

    fn put(&mut self, x: i32, z: i32, sign: char) {
        let state = self.state(x, z, sign);
        self.edit(|seq| ClientMsg::PlaceBlock {
            seq,
            against: at(x, z).step(Direction::Down),
            face: Direction::Up,
            state,
        });
    }

    fn dig(&mut self, x: i32, z: i32) {
        self.edit(|seq| ClientMsg::BreakBlock { seq, pos: at(x, z) });
    }

    /// Both halves of every row of blocks, from north to south.
    fn picture(&self, plan: &str) -> String {
        let width = plan.split_whitespace().next().unwrap().len() as i32;
        let depth = plan.split_whitespace().count() as i32;
        let quarter = |x: i32, z: i32| {
            let content = content();
            let props = content.blocks.props(self.get(at(x / 2, z / 2)));
            let above = if props.upper { 0 } else { 4 };
            match props.shape {
                Shape::Stairs if props.octants() >> (x % 2 + 2 * (z % 2) + above) & 1 == 1 => '#',
                Shape::Stairs => '.',
                _ => ',',
            }
        };
        let row = |z| (0..2 * width).map(|x| quarter(x, z)).collect::<String>();
        (0..2 * depth).map(row).collect::<Vec<_>>().join("\n")
    }

    #[track_caller]
    fn shows(&self, plan: &str, picture: &str) {
        let should = picture.split_whitespace().collect::<Vec<_>>().join("\n");
        let is = self.picture(plan);
        assert!(
            is == should,
            "{plan}: {} half\nis\n{is}\nand should be\n{should}",
            self.half
        );
    }

    /// Checks that the client has been told of everything: that it has what someone gets who comes
    /// only now, blocks and light.
    fn check_client(&mut self) {
        let mut other = TestClient::join(&mut self.sim, 2);
        settle(&mut self.sim, &mut other);
        self.tick();
        for (pos, column) in &other.columns {
            assert!(column.sections == self.client.columns[pos].sections);
        }
    }
}

/// Each plan and what comes of it.
const CASES: &[(&str, &str)] = &[
    // An outer corner, where the stairs ahead are turned to the left, and to the right.
    (
        "<
         ^",
        "#.
         #.
         #.
         ..",
    ),
    (
        ">
         ^",
        ".#
         .#
         .#
         ..",
    ),
    // An inner corner, with those behind.
    (
        "^
         <",
        "##
         #.
         #.
         #.",
    ),
    (
        "^
         >",
        "##
         .#
         .#
         .#",
    ),
    // The same at the end of a flight that comes from the side.
    (
        "_<
         ^^",
        ",,#.
         ,,#.
         ###.
         ....",
    ),
    (
        ">_
         ^^",
        ".#,,
         .#,,
         .###
         ....",
    ),
    (
        "^^
         <_",
        "####
         #...
         #.,,
         #.,,",
    ),
    (
        "^^
         _>",
        "####
         ...#
         ,,.#
         ,,.#",
    ),
    // But a flight that goes on there is not bent by one that runs into it.
    (
        "<_
         ^^",
        "#.,,
         #.,,
         ####
         ....",
    ),
    (
        "_>
         ^^",
        ",,.#
         ,,.#
         ####
         ....",
    ),
    (
        "^^
         _<",
        "####
         ....
         ,,#.
         ,,#.",
    ),
    (
        "^^
         >_",
        "####
         ....
         .#,,
         .#,,",
    ),
    // Nor one that goes on to both sides.
    (
        "_<_
         ^^^
         _>_",
        ",,#.,,
         ,,#.,,
         ######
         ......
         ,,.#,,
         ,,.#,,",
    ),
    // One that is turned round does not go on: the flight ends there.
    (
        "<_
         ^v",
        "#.,,
         #.,,
         #...
         ..##",
    ),
    // Between two that are turned, the one ahead counts, whichever way the other rises,
    (
        "<
         ^
         <",
        "#.
         #.
         #.
         ..
         #.
         #.",
    ),
    (
        "<
         ^
         >",
        "#.
         #.
         #.
         ..
         .#
         .#",
    ),
    // unless a flight goes on where that corner would be low.
    (
        "<_
         ^^
         <_",
        "#.,,
         #.,,
         ####
         #...
         #.,,
         #.,,",
    ),
    // Without a right angle there is no corner.
    (
        "^
         ^",
        "##
         ..
         ##
         ..",
    ),
    (
        "v
         ^",
        "..
         ##
         ##
         ..",
    ),
    (
        "^
         v",
        "##
         ..
         ..
         ##",
    ),
    // The other half of a block has nothing to do with it, ahead, behind or beside.
    (
        "w
         ^
         e",
        "#.
         #.
         ##
         ..
         .#
         .#",
    ),
    (
        "<_
         ^n",
        "#.,,
         #.,,
         #.##
         ....",
    ),
    // Neither has what is no stairs.
    (
        "o
         ^
         _",
        ",,
         ,,
         ##
         ..
         ,,
         ,,",
    ),
    // Up from all sides, and up from the middle.
    (
        "vvv
         >_<
         ^^^",
        "......
         .####.
         .#,,#.
         .#,,#.
         .####.
         ......",
    ),
    (
        "^^^
         <_>
         vvv",
        "######
         #....#
         #.,,.#
         #.,,.#
         #....#
         ######",
    ),
    // The other way round in the corners: it is the same whose turn they are.
    (
        ">v<
         >_<
         >^<",
        "......
         .####.
         .#,,#.
         .#,,#.
         .####.
         ......",
    ),
    // Along a wall with a bay in it.
    (
        "^_^
         <^>",
        "##,,##
         #.,,.#
         ######
         #....#",
    ),
];

#[test]
fn stairs_join_as_drawn_in_whatever_order_they_are_placed() {
    each(|mut yard| {
        for (plan, picture) in CASES {
            let mut placed: Vec<_> = signs(plan).collect();
            for _ in 0..2 {
                for &(x, z, sign) in &placed {
                    yard.put(x, z, sign);
                }
                yard.shows(plan, picture);
                // Nothing goes on by itself.
                yard.wait(3);
                yard.shows(plan, picture);
                for &(x, z, _) in &placed {
                    yard.dig(x, z);
                }
                placed.reverse();
            }
        }
        yard.check_client();
    });
}

/// Every one of them in turn is taken away and put back.
#[test]
fn a_corner_turns_straight_when_its_neighbour_goes_and_back_when_it_comes() {
    each(|mut yard| {
        for (plan, picture) in CASES {
            for (x, z, sign) in signs(plan) {
                yard.put(x, z, sign);
            }
            for (x, z, sign) in signs(plan) {
                yard.dig(x, z);
                yard.put(x, z, sign);
                yard.shows(plan, picture);
            }
            signs(plan).for_each(|(x, z, _)| yard.dig(x, z));
        }

        // As a picture, too.
        let plan = "_<_ ^^_ <__";
        signs("_<_ ^^_").for_each(|(x, z, sign)| yard.put(x, z, sign));
        let corner = ",,#.,, ,,#.,, ###.,, ....,, ,,,,,, ,,,,,,";
        yard.shows(plan, corner);
        yard.dig(1, 0);
        yard.shows(plan, ",,,,,, ,,,,,, ####,, ....,, ,,,,,, ,,,,,,");
        yard.put(1, 0, '>');
        yard.shows(plan, ",,.#,, ,,.#,, ####,, ....,, ,,,,,, ,,,,,,");
        yard.dig(1, 0);
        yard.put(0, 2, '<');
        yard.shows(plan, ",,,,,, ,,,,,, ####,, #...,, #.,,,, #.,,,,");
        yard.put(1, 0, '<');
        yard.shows(plan, ",,#.,, ,,#.,, ###.,, #...,, #.,,,, #.,,,,");
        yard.dig(0, 2);
        yard.shows(plan, corner);
        yard.check_client();
    });
}

/// Terrain, or a world from before there were corners: nobody has looked at these stairs yet.
#[test]
fn old_stairs_stay_straight_until_something_next_to_them_changes() {
    let plan = "_<_ ^^_";
    let [straight, joined] = [",,#.,, ,,#.,, ####,, ....,,", ",,#.,, ,,#.,, ###.,, ....,,"];
    let named = |name: &str| content().blocks.state(name).unwrap();
    for (transport, half) in BOTH.into_iter().flat_map(|t| HALVES.map(|half| (t, half))) {
        let old = |facing: &str| named(&format!("cobble_stairs[facing={facing},half={half}]"));
        let there = vec![
            (at(1, 0), old("west")),
            (at(0, 1), old("north")),
            (at(1, 1), old("north")),
        ];
        // Next to the one in the corner, above it, and below it, by a player and by the world.
        let near = [
            at(2, 1),
            at(1, 2),
            at(1, 1).step(Direction::Up),
            at(1, 1).step(Direction::Down),
        ];
        for (pos, player) in near.into_iter().flat_map(|pos| [(pos, true), (pos, false)]) {
            let mut yard = Yard::new(transport, half, there.clone());
            assert!(!yard.strict);
            yard.shows(plan, straight);
            // Not next to it.
            yard.put(3, 1, 'o');
            yard.wait(5);
            yard.shows(plan, straight);
            if !player {
                yard.sim.set_block(pos, named("glass")).unwrap();
                yard.wait(3);
            } else if pos.y < CORNER.y {
                yard.edit(|seq| ClientMsg::BreakBlock { seq, pos });
            } else {
                let state = named("glass");
                yard.edit(|seq| ClientMsg::PlaceBlock {
                    seq,
                    against: pos.step(Direction::Down),
                    face: Direction::Up,
                    state,
                });
            }
            yard.shows(plan, joined);
            yard.strict = true;
            yard.wait(5);
            yard.check_client();
        }
    }
}
