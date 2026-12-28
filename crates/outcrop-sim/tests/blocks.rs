//! What blocks do by themselves, as a client sees it, in small worlds drawn as text.
//!
//! A drawing is a cut through rock, one block thick, seen from the south: up is up, right is east.
//! Several of them behind each other make a room, from north to south.

mod common;

use std::hash::{DefaultHasher, Hasher};
use std::ops::Range;
use std::sync::Arc;

use common::{BOTH, TestClient, config, content, settle};
use glam::DVec3;
use outcrop_protocol::{ClientMsg, ColumnGenerator, FallingBlock, ServerMsg};
use outcrop_sim::{Sim, TransportKind};
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, Direction, LocalPos, SECTION_VOLUME, WorldTime,
};
use outcrop_world::{Column, ColumnStage, Section};
use outcrop_worldgen::TerrainGenerator;

/// Where the lower left block of the first drawing is.
const CORNER: BlockPos = BlockPos::new(4, 40, 8);

/// What stands for what.
const SIGNS: &[(char, &str)] = &[
    ('.', "air"),
    ('#', "stone"),
    ('c', "cobble"),
    ('s', "sand"),
    ('g', "gravel"),
    ('i', "torch"),
    ('_', "cobble_slab[half=bottom]"),
    ('^', "cobble_slab[half=top]"),
    ('/', "cobble_stairs[facing=east,half=bottom]"),
    ('v', "cobble_stairs[facing=east,half=top]"),
    ('w', "grass_tuft"),
    ('~', "water[level=0]"),
    ('1', "water[level=1]"),
    ('2', "water[level=2]"),
    ('3', "water[level=3]"),
    ('4', "water[level=4]"),
    ('5', "water[level=5]"),
    ('6', "water[level=6]"),
    ('7', "water[level=7]"),
    ('L', "lava[level=0]"),
    ('A', "lava[level=1]"),
    ('B', "lava[level=2]"),
    ('C', "lava[level=3]"),
    ('D', "lava[level=4]"),
    ('E', "lava[level=5]"),
    ('F', "lava[level=6]"),
    ('G', "lava[level=7]"),
];

fn state(name: &str) -> BlockState {
    content().blocks.state(name).unwrap()
}

fn state_of(sign: char) -> BlockState {
    let (_, name) = SIGNS.iter().find(|(s, _)| *s == sign).unwrap();
    state(name)
}

fn sign_of(state: BlockState) -> char {
    let sign = SIGNS.iter().find(|(sign, _)| state_of(*sign) == state);
    sign.map_or('?', |(sign, _)| *sign)
}

/// Rock up to y = 95, with the drawings in it.
#[derive(Clone)]
struct Rock(Vec<(BlockPos, BlockState)>);

fn rows(drawing: &str) -> Vec<&str> {
    drawing.split_whitespace().collect()
}

impl Rock {
    fn new(drawings: &[&str]) -> Self {
        let mut blocks = Vec::new();
        for (z, drawing) in (0..).zip(drawings) {
            for (y, row) in (0..).zip(rows(drawing).into_iter().rev()) {
                for (x, sign) in (0..).zip(row.chars()) {
                    let pos = BlockPos::new(CORNER.x + x, CORNER.y + y, CORNER.z + z);
                    blocks.push((pos, state_of(sign)));
                }
            }
        }
        Self(blocks)
    }
}

impl ColumnGenerator for Rock {
    fn generate(&self, pos: ColumnPos) -> Column {
        let mut column = Column::empty(pos);
        column.sections[..7].fill(Arc::new(Section::uniform(state("stone"))));
        for &(at, state) in self.0.iter().filter(|(at, _)| at.column() == pos) {
            column.set(at, state);
        }
        column.recompute_heights(|state| !state.is_air());
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(CORNER.x, 96, CORNER.z)
    }

    fn version(&self) -> u32 {
        1
    }
}

struct Stage {
    sim: Sim,
    client: TestClient,
    /// Of a drawing, and how many there are.
    width: i32,
    height: i32,
    depth: i32,
    seq: u32,
    falling: Vec<FallingBlock>,
}

impl Stage {
    fn new(transport: TransportKind, drawings: &[&str]) -> Self {
        let first = rows(drawings[0]);
        let mut sim = Sim::new(config(Rock::new(drawings), transport)).unwrap();
        let mut client = TestClient::join(&mut sim, 2);
        settle(&mut sim, &mut client);
        Self {
            sim,
            client,
            width: first[0].len() as i32,
            height: first.len() as i32,
            depth: drawings.len() as i32,
            seq: 0,
            falling: Vec::new(),
        }
    }

    /// The block at a column and row of the first drawing, counted from the lower left.
    fn at(x: i32, y: i32) -> BlockPos {
        BlockPos::new(CORNER.x + x, CORNER.y + y, CORNER.z)
    }

    fn run(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.sim.tick();
            self.client.read();
            for msg in self.client.other.drain(..) {
                match msg {
                    ServerMsg::BlocksChanged { section, blocks } => {
                        let column = self.client.columns.get_mut(&section.column()).unwrap();
                        for (local, state) in blocks {
                            Arc::make_mut(column).set(section.block(local), state);
                        }
                    }
                    ServerMsg::LightChanged { section, light } => {
                        let column = self.client.columns.get_mut(&section.column()).unwrap();
                        let index = section.index_in_column().unwrap();
                        Arc::make_mut(column).light[index] = light;
                    }
                    ServerMsg::EditResult { accepted, .. } => assert!(accepted),
                    ServerMsg::FallingBlocks(falling) => self.falling = falling.to_vec(),
                    _ => {}
                }
            }
        }
    }

    fn go_near(&mut self, pos: BlockPos) {
        self.client
            .move_to(pos.min_corner() + DVec3::new(0.5, 1.0, 0.5));
        self.seq += 1;
    }

    /// The edit is done in the next tick.
    fn dig(&mut self, pos: BlockPos) {
        self.go_near(pos);
        let seq = self.seq;
        self.client.send(ClientMsg::BreakBlock { seq, pos });
    }

    fn put(&mut self, pos: BlockPos, sign: char) {
        self.go_near(pos);
        // Whoever puts it there must not stand in it.
        self.client
            .move_to(pos.min_corner() + DVec3::new(0.5, 2.0, 0.5));
        let solid = |side: &&Direction| {
            let there = self.client.columns[&pos.column()].get(pos.step(**side));
            content().blocks.props(there).collision
        };
        let side = *Direction::ALL
            .iter()
            .find(solid)
            .expect("a wall next to it");
        self.client.send(ClientMsg::PlaceBlock {
            seq: self.seq,
            against: pos.step(side),
            face: side.opposite(),
            state: state_of(sign),
        });
    }

    /// Drawing number `z` as it is now.
    fn draw(&self, z: i32) -> String {
        let mut lines = Vec::new();
        for y in (0..self.height).rev() {
            let line = (0..self.width).map(|x| {
                let pos = Self::at(x, y);
                let pos = BlockPos::new(pos.x, pos.y, pos.z + z);
                sign_of(self.client.columns[&pos.column()].get(pos))
            });
            lines.push(line.collect::<String>());
        }
        lines.join("\n")
    }

    /// The layer `y` seen from above, north at the top.
    fn draw_from_above(&self, y: i32) -> String {
        let row = |z| {
            self.draw(z)
                .split('\n')
                .rev()
                .nth(y as usize)
                .unwrap()
                .to_owned()
        };
        (0..self.depth).map(row).collect::<Vec<_>>().join("\n")
    }

    #[track_caller]
    fn shows(&self, drawing: &str) {
        let (is, should) = (self.draw(0), rows(drawing).join("\n"));
        assert!(is == should, "it is\n{is}\nand should be\n{should}");
    }

    #[track_caller]
    fn shows_from_above(&self, y: i32, drawing: &str) {
        let (is, should) = (self.draw_from_above(y), rows(drawing).join("\n"));
        assert!(is == should, "it is\n{is}\nand should be\n{should}");
    }

    /// Checks that the client has been told of everything: that it has what someone gets who comes
    /// only now, blocks and light.
    fn check_client(&mut self) {
        let mut other = TestClient::join(&mut self.sim, 2);
        settle(&mut self.sim, &mut other);
        self.run(0);
        self.client.read();
        for (pos, column) in &other.columns {
            assert!(
                **column == *self.client.columns[pos],
                "{pos:?} is not the same"
            );
        }
    }

    /// Runs until nothing has changed for a while.
    fn rest(&mut self) {
        let mut same = 0;
        let mut before = String::new();
        for _ in 0..200 {
            self.run(5);
            let now: Vec<_> = (0..self.depth).map(|z| self.draw(z)).collect();
            let now = now.join("\n");
            same = if now == before { same + 1 } else { 0 };
            // Longer than lava takes for a step.
            if same == 8 {
                return;
            }
            before = now;
        }
        panic!("it goes on and on:\n{before}");
    }
}

#[test]
fn a_column_of_sand_falls_from_the_bottom_up() {
    for transport in BOTH {
        let mut stage = Stage::new(
            transport,
            &["
            #.#
            #g#
            #s#
            #s#
            #c#
            #.#
            #.#
            ###"],
        );
        // What the terrain comes with hangs in the air for as long as nobody touches it.
        stage.run(20);
        stage.dig(Stage::at(1, 3));
        stage.run(1);
        stage.shows("#.# #g# #s# #s# #.# #.# #.# ###");
        assert_eq!(stage.falling, []);
        // The lowest one lets go first, and is seen where it was.
        stage.run(2);
        stage.shows("#.# #g# #s# #.# #.# #.# #.# ###");
        assert_eq!(stage.falling.len(), 1);
        assert_eq!(stage.falling[0].state, state("sand"));
        assert_eq!(
            stage.falling[0].position,
            Stage::at(1, 4).min_corner() + DVec3::new(0.5, 0.0, 0.5)
        );
        stage.run(2);
        stage.shows("#.# #g# #.# #.# #.# #.# #.# ###");
        assert_eq!(stage.falling.len(), 2);
        assert!(stage.falling.iter().any(|falling| falling.moved.y < 0.0));
        stage.run(40);
        stage.shows("#.# #.# #.# #.# #g# #s# #s# ###");
        // And the client was told that they are gone.
        assert_eq!(stage.falling, []);
        stage.check_client();
    }
}

#[test]
fn sand_sinks_in_water_and_takes_its_place() {
    for transport in BOTH {
        let mut stage = Stage::new(
            transport,
            &["
            #s#
            #s#
            #c#
            #~#
            #~#
            #~#
            ###"],
        );
        stage.dig(Stage::at(1, 4));
        stage.run(100);
        stage.shows("#.# #.# #.# #~# #s# #s# ###");
        stage.check_client();
    }
}

#[test]
fn sand_breaks_on_a_torch_and_stays_on_a_ledge() {
    for transport in BOTH {
        let mut stage = Stage::new(
            transport,
            &["
            #s.s#
            #c.c#
            #...#
            #.#i#
            #####"],
        );
        stage.dig(Stage::at(1, 3));
        stage.dig(Stage::at(3, 3));
        stage.run(60);
        stage.shows("#...# #...# #...# #s#i# #####");
        stage.check_client();
    }
}

/// Whatever is lower than a block holds it up as well, and it stands in the block above.
#[test]
fn sand_lands_on_slabs_and_stairs() {
    for transport in BOTH {
        let mut stage = Stage::new(
            transport,
            &["
            #s#s#s#s#
            #s#s#s#s#
            #c#c#c#c#
            #.#.#.#.#
            #.#.#.#.#
            #.#.#.#.#
            #_#^#/#v#
            #########"],
        );
        for x in [1, 3, 5, 7] {
            stage.dig(Stage::at(x, 5));
            stage.run(1);
        }
        stage.run(60);
        stage.shows(
            "
            #.#.#.#.#
            #.#.#.#.#
            #.#.#.#.#
            #.#.#.#.#
            #s#s#s#s#
            #s#s#s#s#
            #_#^#/#v#
            #########",
        );
        assert_eq!(stage.falling, []);
        stage.check_client();
    }
}

/// Grass gives way to what flows and falls. A torch does not.
#[test]
fn plants_are_washed_away_and_buried() {
    for transport in BOTH {
        let mut stage = Stage::new(
            transport,
            &["
            #..........s#
            #..........c#
            #...w.w.i.w.#
            #############"],
        );
        stage.put(Stage::at(1, 1), '~');
        stage.run(1 + 5 * 2);
        stage.shows("#..........s# #..........c# #~12w.w.i.w.# #############");
        stage.run(5);
        stage.shows("#..........s# #..........c# #~123.w.i.w.# #############");
        stage.rest();
        stage.shows("#..........s# #..........c# #~123456i.w.# #############");
        stage.put(Stage::at(11, 1), 'w');
        stage.run(1);
        stage.dig(Stage::at(11, 2));
        stage.run(40);
        stage.shows("#...........# #...........# #~123456i.ws# #############");
        stage.check_client();
    }
}

#[test]
fn a_block_placed_under_falling_sand_does_not_swallow_it() {
    for transport in BOTH {
        let mut stage = Stage::new(
            transport,
            &["
            #s#
            #c#
            #.#
            #.#
            #.#
            #.#
            ###"],
        );
        stage.dig(Stage::at(1, 5));
        stage.run(3);
        // It has begun to fall, and there is a block where it is and one where it goes.
        assert_eq!(stage.falling.len(), 1);
        stage.put(Stage::at(1, 6), 'c');
        stage.put(Stage::at(1, 1), 'c');
        stage.run(60);
        stage.shows("#c# #.# #.# #.# #s# #c# ###");
        stage.check_client();
    }
}

#[test]
fn water_fills_a_pool() {
    for transport in BOTH {
        let wall = "####### ####### #######";
        let room = "#.....# #.....# #######";
        let mut stage = Stage::new(transport, &[wall, room, room, room, room, wall]);
        let source = BlockPos::new(CORNER.x + 1, CORNER.y + 1, CORNER.z + 1);
        stage.put(source, '~');
        stage.run(1);
        stage.shows_from_above(1, "####### #~....# #.....# #.....# #.....# #######");
        // One block further every five ticks.
        stage.run(5);
        stage.shows_from_above(1, "####### #~1...# #1....# #.....# #.....# #######");
        stage.run(5);
        stage.shows_from_above(1, "####### #~12..# #12...# #2....# #.....# #######");
        stage.rest();
        stage.shows_from_above(1, "####### #~1234# #12345# #23456# #34567# #######");
        // It lies on the ground, and is no higher.
        stage.shows_from_above(2, "####### #.....# #.....# #.....# #.....# #######");
        stage.check_client();
    }
}

#[test]
fn a_waterfall_runs_down_and_on() {
    for transport in BOTH {
        let mut stage = Stage::new(
            transport,
            &["
            #............#
            ####.........#
            ####.........#
            ####.........#
            ##############"],
        );
        stage.put(Stage::at(1, 4), '~');
        stage.run(1 + 5 * 3);
        stage.shows(
            "
            #~123........#
            ####.........#
            ####.........#
            ####.........#
            ##############",
        );
        // Down, and not on through the air.
        stage.run(10);
        stage.shows(
            "
            #~123........#
            ####1........#
            ####1........#
            ####.........#
            ##############",
        );
        stage.rest();
        stage.shows(
            "
            #~123........#
            ####1........#
            ####1........#
            ####11234567.#
            ##############",
        );
        stage.check_client();
    }
}

#[test]
fn water_runs_to_the_nearest_drop() {
    for transport in BOTH {
        // Four blocks to the right it goes down, five to the left it does too.
        let mut stage = Stage::new(
            transport,
            &["
            #..........#
            #.########.#
            #.########.#
            ############"],
        );
        stage.put(Stage::at(6, 3), '~');
        stage.run(1 + 5 * 6);
        stage.shows(
            "
            #.....~1234#
            #.########1#
            #.########1#
            ############",
        );
        // With one more on the way it is too far to know of, and it goes both ways.
        let mut stage = Stage::new(
            transport,
            &["
            #...........#
            #.#########.#
            #.#########.#
            #############"],
        );
        stage.put(Stage::at(6, 3), '~');
        stage.run(1 + 5 * 2);
        stage.shows(
            "
            #...21~12...#
            #.#########.#
            #.#########.#
            #############",
        );
        stage.check_client();
    }
}

#[test]
fn water_without_a_source_runs_dry() {
    for transport in BOTH {
        let mut stage = Stage::new(
            transport,
            &["
            #~........#
            ####......#
            ####......#
            ###########"],
        );
        // A source of the terrain lies still until something next to it changes.
        stage.run(20);
        stage.shows("#~........# ####......# ####......# ###########");
        stage.put(Stage::at(9, 1), 'c');
        stage.put(Stage::at(2, 3), 'c');
        stage.run(1);
        stage.dig(Stage::at(2, 3));
        stage.rest();
        stage.shows("#~123.....# ####1.....# ####11234c# ###########");
        // The source is gone, and all that came from it goes, in no more than some steps.
        stage.put(Stage::at(1, 3), 'c');
        stage.rest();
        stage.shows("#c........# ####......# ####.....c# ###########");
        stage.check_client();
    }
}

#[test]
fn two_sources_of_water_make_a_third_and_lava_does_not() {
    for transport in BOTH {
        let drawing = "#~c~#L#L# #########";
        let mut stage = Stage::new(transport, &[drawing]);
        stage.dig(Stage::at(2, 1));
        stage.dig(Stage::at(6, 1));
        stage.rest();
        stage.shows("#~~~#LAL# #########");
        // It can be taken from for ever.
        stage.put(Stage::at(2, 1), 'c');
        stage.run(1);
        stage.dig(Stage::at(2, 1));
        stage.rest();
        stage.shows("#~~~#LAL# #########");
        stage.check_client();

        // In the air it runs down instead.
        let mut stage = Stage::new(transport, &["#~c~# ##.## ##.## #####"]);
        stage.dig(Stage::at(2, 3));
        stage.rest();
        // The shaft fills from the top, and what is full holds no source up.
        stage.shows("#~1~# ##1## ##1## #####");
        stage.check_client();
    }
}

#[test]
fn lava_is_slow_and_does_not_care_for_two_sources() {
    for transport in BOTH {
        let mut stage = Stage::new(transport, &["#.........# ###########"]);
        stage.put(Stage::at(1, 1), 'L');
        stage.run(1 + 29);
        stage.shows("#L........# ###########");
        stage.run(1);
        stage.shows("#LA.......# ###########");
        stage.run(30);
        stage.shows("#LAB......# ###########");
        stage.rest();
        stage.shows("#LABCDEFG.# ###########");
        stage.check_client();
    }
}

#[test]
fn water_makes_stone_of_a_source_of_lava_and_cobble_of_the_rest() {
    // What is there, where to dig, and what comes of it.
    let cases = [
        // From the side, to a source.
        ("#~c...L# ########", (2, 1), "#~1234## ########"),
        // From above, to a source.
        ("#~# #c# #L# ###", (1, 2), "#~# #1# ### ###"),
        // Lava that runs down onto water.
        ("#L# #c# #~# ###", (1, 2), "#L# #c# #~# ###"),
        // Lava that runs towards water, which is there first.
        ("#Lc...~# ########", (2, 1), "#LABCc~# ########"),
    ];
    for transport in BOTH {
        for (before, (x, y), after) in cases {
            let mut stage = Stage::new(transport, &[before]);
            stage.dig(Stage::at(x, y));
            stage.rest();
            stage.shows(after);
            stage.check_client();
        }
        // To lava that has run there.
        let mut stage = Stage::new(transport, &["#......c~# ##########"]);
        stage.put(Stage::at(1, 1), 'L');
        stage.rest();
        stage.shows("#LABCDEc~# ##########");
        stage.dig(Stage::at(7, 1));
        stage.rest();
        stage.shows("#LABCDc1~# ##########");
        stage.check_client();
    }
}

/// Dirt under the open sky, with a meadow in one half and a roof over a part of that.
struct Meadow;

const MEADOW: i32 = 64;

impl ColumnGenerator for Meadow {
    fn generate(&self, pos: ColumnPos) -> Column {
        let mut column = Column::empty(pos);
        column.sections[..6].fill(Arc::new(Section::uniform(state("dirt"))));
        let origin = pos.section(0).origin();
        for (x, z) in (0..32).flat_map(|x| (0..32).map(move |z| (x, z))) {
            let at = |y| BlockPos::new(origin.x + x, y, origin.z + z);
            let grass = x < 16;
            column.set(
                at(MEADOW),
                state(if grass { "grass_block" } else { "dirt" }),
            );
            // On half of the grass, and further on over the dirt, where it is dark.
            if z < 8 {
                column.set(at(MEADOW + 1), state(if grass { "stone" } else { "air" }));
                column.set(at(MEADOW + 2), state("stone"));
            }
        }
        column.recompute_heights(|state| !state.is_air());
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(8, MEADOW + 3, 16)
    }

    fn version(&self) -> u32 {
        1
    }
}

#[test]
fn grass_spreads_in_the_light_and_dies_where_it_is_covered() {
    // How much grass there is in the column of the origin: covered, on ground that was dirt and
    // is in the light, and on that which was dirt and is deep under the roof.
    let count = |client: &TestClient| {
        let column = &client.columns[&ColumnPos::new(0, 0)];
        let is_grass = |x, z| column.get(BlockPos::new(x, MEADOW, z)) == state("grass_block");
        let count = |x: Range<i32>, z: Range<i32>| {
            x.flat_map(|x| z.clone().map(move |z| (x, z)))
                .filter(|&(x, z)| is_grass(x, z))
                .count()
        };
        (
            count(0..16, 0..8),
            count(16..32, 8..32),
            count(20..28, 0..2),
        )
    };
    let run = |start: u64| {
        let mut config = config(Meadow, TransportKind::Local);
        config.new_world_time = WorldTime(start);
        let mut sim = Sim::new(config).unwrap();
        let mut client = TestClient::join(&mut sim, 2);
        settle(&mut sim, &mut client);
        for _ in 0..4000 {
            sim.tick();
            client.read();
        }
        let mut other = TestClient::join(&mut sim, 2);
        settle(&mut sim, &mut other);
        count(&other)
    };
    let (day, night) = std::thread::scope(|scope| {
        let (day, night) = (scope.spawn(|| run(6000)), scope.spawn(|| run(17_000)));
        (day.join().unwrap(), night.join().unwrap())
    });
    // About two thirds of it has had its turn.
    assert!((20..100).contains(&day.0), "{day:?}");
    assert!(day.1 > 5, "{day:?}");
    assert!((20..100).contains(&night.0), "{night:?}");
    assert_eq!((night.1, day.2), (0, 0), "in the dark");
}

/// Everything that a world does by itself, for the same edits in the same ticks.
fn history(transport: TransportKind) -> u64 {
    let generator = TerrainGenerator::new(7, content()).unwrap();
    let mut sim = Sim::new(config(generator, transport)).unwrap();
    // The jobs of a tick are done before the next one, so that columns come in the same ticks
    // whatever the machine is doing.
    let tick = |sim: &mut Sim| {
        sim.tick();
        while sim.is_working() {
            std::thread::yield_now();
        }
    };
    let mut client = TestClient::join(&mut sim, 3);
    for _ in 0..60 {
        tick(&mut sim);
        client.read();
    }
    let spawn = client.other.iter().find_map(|msg| match msg {
        ServerMsg::Welcome { position, .. } => Some(*position),
        _ => None,
    });
    let feet = BlockPos::containing(spawn.unwrap());
    // A tower of sand, water on a slope and lava next to it.
    let blocks = ["sand", "water", "gravel", "lava", "water"];
    client.move_to(feet.min_corner() + DVec3::new(0.5, 2.0, 0.5));
    let mut accepted = 0;
    for i in 0..60 {
        let (x, z) = (i % 7 - 3, i / 7 % 5 - 2);
        let column = &client.columns[&BlockPos::new(feet.x + x, 0, feet.z + z).column()];
        let top = column.height(feet.x + x, feet.z + z);
        let against = BlockPos::new(feet.x + x, top - 1, feet.z + z);
        client.send(if i % 4 == 0 {
            ClientMsg::BreakBlock {
                seq: i as u32,
                pos: against,
            }
        } else {
            ClientMsg::PlaceBlock {
                seq: i as u32,
                against,
                face: Direction::Up,
                state: state(blocks[i as usize % blocks.len()]),
            }
        });
        tick(&mut sim);
        client.read();
        for msg in client.other.drain(..) {
            accepted += u32::from(matches!(msg, ServerMsg::EditResult { accepted: true, .. }));
        }
    }
    assert!(accepted > 20, "{accepted}");
    for _ in 0..300 {
        tick(&mut sim);
        client.read();
    }
    // All of the world, as someone sees it who comes now.
    let mut other = TestClient::join(&mut sim, 3);
    for _ in 0..20 {
        tick(&mut sim);
        client.read();
        other.read();
    }
    let mut hasher = DefaultHasher::new();
    for pos in common::sorted(other.columns.keys().copied()) {
        let column = &other.columns[&pos];
        for section in &column.sections {
            for local in (0..SECTION_VOLUME).filter_map(LocalPos::from_index) {
                hasher.write_u16(section.get(local).0);
            }
        }
    }
    hasher.finish()
}

#[test]
fn the_same_edits_in_the_same_ticks_make_the_same_world() {
    let (first, again, serialized) = std::thread::scope(|scope| {
        let run = |transport| scope.spawn(move || history(transport));
        let runs = [
            run(TransportKind::Local),
            run(TransportKind::Local),
            run(TransportKind::Serialized),
        ];
        runs.map(|run| run.join().unwrap()).into()
    });
    assert_eq!(first, again);
    assert_eq!(first, serialized);
}

/// Whatever hangs or stands where the generator put it stays there. Only grass grows and dies.
#[test]
fn new_land_lies_still() {
    std::thread::scope(|scope| {
        for seed in [1, 2, 3, 4] {
            scope.spawn(move || {
                let generator = TerrainGenerator::new(seed, content()).unwrap();
                let mut sim = Sim::new(config(generator, TransportKind::Local)).unwrap();
                let mut client = TestClient::join(&mut sim, 6);
                settle(&mut sim, &mut client);
                assert!(client.columns.len() > 100, "{}", client.columns.len());
                for _ in 0..400 {
                    sim.tick();
                    client.read();
                    for msg in client.other.drain(..) {
                        match msg {
                            ServerMsg::BlocksChanged { blocks, .. } => {
                                for (_, now) in blocks {
                                    let name = content().blocks.name(now);
                                    assert!(["dirt", "grass_block"].contains(&&name[..]), "{name}");
                                }
                            }
                            ServerMsg::FallingBlocks(falling) => panic!("{falling:?}"),
                            _ => {}
                        }
                    }
                }
            });
        }
    });
}

#[test]
fn everything_reaches_a_client_that_does_not_read() {
    let mut stage = Stage::new(
        TransportKind::Serialized,
        &["#s........# #c........# ###########"],
    );
    stage.dig(Stage::at(1, 1));
    stage.run(1);
    stage.put(Stage::at(9, 2), '~');
    // It hears that something falls, and then nothing for a long time.
    stage.run(3);
    assert_eq!(stage.falling.len(), 1);
    for _ in 0..3000 {
        stage.sim.tick();
    }
    stage.run(200);
    assert_eq!(stage.falling, []);
    stage.shows("#.......1~# #s65432111# ###########");
}
