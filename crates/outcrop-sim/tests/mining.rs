//! Outside creative mode, breaking a block takes time, and the server measures it.

mod common;

use common::{BOTH, FLOOR, Flat, TestClient, config, content, settle};
use glam::{DVec3, Vec3};
use outcrop_protocol::{ClientMsg, Crack, MoveInput, ServerMsg};
use outcrop_sim::{Sim, TransportKind};
use outcrop_types::{BlockPos, BlockState, Direction, GameMode, ItemStack};

/// Where the player digs, within reach of where they join.
const SPOT: BlockPos = BlockPos::new(11, FLOOR + 1, 8);

fn state(name: &str) -> BlockState {
    content().blocks.state(name).unwrap()
}

fn stack(name: &str, count: u8) -> ItemStack {
    ItemStack::new(content().items.id(name).unwrap(), count).unwrap()
}

/// A world with one player in it, who has these, and a block of this kind at [`SPOT`].
struct Yard {
    sim: Sim,
    client: TestClient,
    seq: u32,
}

impl Yard {
    fn new(transport: TransportKind, mode: GameMode, held: &[ItemStack], block: &str) -> Self {
        let mut config = config(Flat, transport);
        config.new_world_mode = mode;
        let mut sim = Sim::new(config).unwrap();
        let mut client = TestClient::join(&mut sim, 1);
        settle(&mut sim, &mut client);
        for &stack in held {
            assert_eq!(sim.give(&client.name, stack), None);
        }
        sim.set_block(SPOT, state(block));
        sim.tick();
        client.read();
        Self {
            sim,
            client,
            seq: 0,
        }
    }

    fn ticks(&mut self, count: u32) {
        (0..count).for_each(|_| self.sim.tick());
    }

    fn dig(&mut self) {
        self.client.send(ClientMsg::Dig(Some(SPOT)));
    }

    /// Asks for the block at `pos` to be broken, and returns the number of the asking.
    fn ask(&mut self, pos: BlockPos) -> u32 {
        self.seq += 1;
        let seq = self.seq;
        self.client.send(ClientMsg::BreakBlock { seq, pos });
        seq
    }

    /// Whether what was asked under this number has been done.
    fn answer(&mut self, seq: u32) -> bool {
        self.client.read();
        let accepted = self.client.other.iter().rev().find_map(|msg| match *msg {
            ServerMsg::EditResult { seq: of, accepted } if of == seq => Some(accepted),
            _ => None,
        });
        accepted.expect("every edit is answered")
    }

    /// Asks for the block to be broken, ticks once, and says whether it is gone.
    fn break_now(&mut self) -> bool {
        let seq = self.ask(SPOT);
        self.sim.tick();
        self.answer(seq)
    }

    /// What the server thread does after it was held up: it drops `dropped` ticks and runs `run`
    /// without a wait between them.
    fn catch_up(&mut self, run: u32, dropped: u64) {
        self.sim.lose_ticks(dropped);
        self.sim.catch_up(u64::from(run - 1));
        self.ticks(run);
    }

    /// Walks to where `x` says, a step of 0.2 blocks in each tick.
    fn walk(&mut self, from: f64, to: f64) {
        let steps = ((to - from).abs() / 0.2).round() as u32;
        for step in 1..=steps {
            let x = from + (to - from) * f64::from(step) / f64::from(steps);
            self.seq += 1;
            self.client.send(ClientMsg::Move(MoveInput {
                seq: self.seq,
                position: DVec3::new(x, f64::from(FLOOR + 1), 8.5),
                velocity: Vec3::ZERO,
                yaw: 0.0,
                pitch: 0.0,
                on_ground: true,
                sneaking: false,
                flying: false,
            }));
            self.sim.tick();
        }
    }

    /// Starts to dig, and asks for the block to be broken after so many ticks.
    fn dig_for(&mut self, ticks: u32) -> bool {
        self.dig();
        self.ticks(ticks);
        self.break_now()
    }

    /// What the server last showed to be at [`SPOT`].
    fn shown(&self) -> Option<BlockState> {
        let changes = self.client.other.iter().rev().filter_map(|msg| match msg {
            ServerMsg::BlocksChanged { section, blocks } if *section == SPOT.section() => {
                Some(blocks)
            }
            _ => None,
        });
        let mut changes = changes.flat_map(|blocks| blocks.iter().rev());
        let found = changes.find(|(local, _)| SPOT.section().block(*local) == SPOT);
        found.map(|(_, state)| *state)
    }

    fn held(&mut self) -> Option<ItemStack> {
        self.sim.inventory(&self.client.name).unwrap().held()
    }
}

#[test]
fn a_client_that_is_faster_than_the_server_is_refused_and_shown_the_block() {
    for transport in BOTH {
        // Dirt by hand takes a second, which is 20 ticks, and 2 are forgiven.
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "dirt");
        assert!(!yard.dig_for(17));
        assert_eq!(yard.shown(), Some(state("dirt")));
        assert!(yard.dig_for(18));
        assert_eq!(yard.shown(), Some(BlockState::AIR));

        // Without saying that one digs, nothing breaks, however long one waits.
        yard.sim.set_block(SPOT, state("dirt"));
        yard.ticks(100);
        assert!(!yard.break_now());
    }
}

#[test]
fn another_block_slot_or_item_begins_again() {
    for transport in BOTH {
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "dirt");
        // Another slot, although it holds the same: nothing.
        yard.dig();
        yard.ticks(10);
        yard.client.send(ClientMsg::HeldSlot(1));
        yard.ticks(10);
        assert!(!yard.break_now());
        // The block is changed by someone else.
        yard.dig();
        yard.ticks(10);
        yard.sim.set_block(SPOT, state("sand"));
        yard.ticks(10);
        assert!(!yard.break_now());
        // Another target, and back.
        yard.sim.set_block(SPOT, state("dirt"));
        yard.dig();
        yard.ticks(10);
        let beside = BlockPos::new(SPOT.x, FLOOR, SPOT.z);
        yard.client.send(ClientMsg::Dig(Some(beside)));
        yard.ticks(1);
        yard.dig();
        yard.ticks(10);
        assert!(!yard.break_now());
        // What has been let go of is forgotten.
        yard.dig();
        yard.ticks(10);
        yard.client.send(ClientMsg::Dig(None));
        yard.ticks(10);
        assert!(!yard.break_now());
    }
}

#[test]
fn what_takes_no_time_breaks_at_once() {
    for transport in BOTH {
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "dead_bush");
        assert!(yard.dig_for(0));
        assert_eq!(yard.sim.count_dropped(stack("dead_bush", 1).item), 1);
    }
}

#[test]
fn without_the_tool_that_it_takes_a_block_is_slow_and_gives_nothing() {
    let stone = stack("stone", 1).item;
    // 200 ticks by hand, 34 with a wooden pickaxe.
    for (held, ticks, drops) in [(None, 198, 0), (Some("wood_pickaxe"), 32, 1)] {
        let held: Vec<_> = held.map(|name| stack(name, 1)).into_iter().collect();
        let mut yard = Yard::new(TransportKind::Local, GameMode::Survival, &held, "stone");
        assert!(!yard.dig_for(ticks - 1));
        assert!(yard.dig_for(ticks));
        assert_eq!(yard.sim.count_dropped(stone), drops);
    }
}

#[test]
fn a_tool_wears_out_and_is_gone_once() {
    for transport in BOTH {
        let mut pickaxe = stack("wood_pickaxe", 1);
        let tool = content().tools.get(pickaxe.item).copied().unwrap();
        pickaxe.damage = tool.uses - 2;
        let mut yard = Yard::new(transport, GameMode::Survival, &[pickaxe], "stone");
        assert!(yard.dig_for(40));
        assert_eq!(yard.held().map(|held| held.damage), Some(tool.uses - 1));
        yard.sim.set_block(SPOT, state("stone"));
        assert!(yard.dig_for(40));
        // What it broke with its last use is still there to be had.
        assert_eq!(yard.held(), None);
        assert_eq!(yard.sim.count_dropped(stack("stone", 1).item), 2);
        // Asking again is asking about air.
        assert!(!yard.break_now());
        assert!(yard.sim.dropped().iter().all(|s| s.item != pickaxe.item));
    }
}

#[test]
fn what_takes_no_time_does_not_wear_a_tool() {
    let pickaxe = stack("wood_pickaxe", 1);
    let mut yard = Yard::new(TransportKind::Local, GameMode::Survival, &[pickaxe], "fern");
    assert!(yard.dig_for(0));
    assert_eq!(yard.held(), Some(pickaxe));
}

#[test]
fn creative_still_breaks_at_once_and_costs_nothing() {
    for transport in BOTH {
        let pickaxe = stack("wood_pickaxe", 1);
        let mut yard = Yard::new(transport, GameMode::Creative, &[pickaxe], "basalt_glass");
        assert!(yard.break_now());
        assert_eq!(yard.held(), Some(pickaxe));
        assert!(yard.sim.dropped().is_empty());
    }
}

#[test]
fn others_see_the_cracks_and_the_digger_is_not_told() {
    for transport in BOTH {
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "dirt");
        let mut other = TestClient::join(&mut yard.sim, 1);
        settle(&mut yard.sim, &mut other);
        let cracks = |client: &mut TestClient| -> Vec<Vec<Crack>> {
            client.read();
            let told = client.other.drain(..).filter_map(|msg| match msg {
                ServerMsg::Cracks(cracks) => Some(cracks),
                _ => None,
            });
            told.collect()
        };
        cracks(&mut other);
        yard.dig();
        yard.ticks(12);
        let seen = cracks(&mut other);
        let stages: Vec<_> = seen.iter().map(|all| all[0].stage).collect();
        // A little over half of it, and each stage told once.
        assert_eq!(stages, [0, 1, 2, 3, 4, 5]);
        assert!(seen.iter().all(|all| all.len() == 1 && all[0].pos == SPOT));
        // Gone when they let go.
        yard.client.send(ClientMsg::Dig(None));
        yard.ticks(1);
        assert_eq!(cracks(&mut other), [Vec::new()]);
        assert!(cracks(&mut yard.client).is_empty());
    }
}

#[test]
fn the_ticks_that_are_forgiven_are_not_forgiven_anew_for_every_block() {
    for transport in BOTH {
        // Two ticks each with this shovel, which is all that is forgiven.
        let shovel = [stack("starstone_shovel", 1)];
        // Claims to be done at once, or a tick early, or digs as long as it takes.
        for wait in [0, 1, 2] {
            let mut yard = Yard::new(transport, GameMode::Survival, &shovel, "dirt");
            let (mut broken, mut ticks) = (0, 0);
            while ticks < 200 {
                yard.sim.set_block(SPOT, state("dirt"));
                yard.dig();
                yard.ticks(wait);
                broken += u32::from(yard.break_now());
                ticks += wait + 1;
            }
            // What the blocks take in all is the time there was, a tenth of it, and the reserve.
            let claimed = broken * 2;
            assert!(
                claimed <= ticks + ticks / 10 + 2,
                "{wait}: {broken} in {ticks}"
            );
            // Who takes the time loses nothing.
            if wait == 2 {
                assert_eq!(broken, ticks.div_ceil(3));
            }
        }
    }
}

#[test]
fn a_server_that_was_held_up_refuses_nobody_who_took_the_time() {
    for transport in BOTH {
        // From 150 to 250 ms, in which the client goes on.
        for held_up in 3..=5 {
            // Done while the server stands still.
            let mut yard = Yard::new(transport, GameMode::Survival, &[], "dirt");
            yard.dig();
            yard.ticks(21 - held_up);
            let seq = yard.ask(SPOT);
            yard.catch_up(held_up, 0);
            assert!(yard.answer(seq), "{held_up}");

            // Begun and done while it stands still: a berry bush takes 5 ticks.
            yard.sim.set_block(SPOT, state("berry_bush"));
            yard.ticks(1);
            yard.dig();
            let seq = yard.ask(SPOT);
            yard.catch_up(5, 0);
            assert!(yard.answer(seq), "{held_up}");
        }

        // Held up for so long that ticks are dropped.
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "dirt");
        yard.dig();
        yard.ticks(2);
        let seq = yard.ask(SPOT);
        yard.catch_up(5, 95);
        assert!(yard.answer(seq));

        // Done with one block and on to the next while it stands still.
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "dirt");
        let beside = SPOT.step(Direction::South);
        yard.sim.set_block(beside, state("dirt"));
        yard.dig();
        yard.ticks(19);
        let first = yard.ask(SPOT);
        yard.client.send(ClientMsg::Dig(Some(beside)));
        yard.catch_up(4, 0);
        assert!(yard.answer(first));
        // What the first did not take of that time counts for the second.
        yard.ticks(15);
        let second = yard.ask(beside);
        yard.ticks(1);
        assert!(yard.answer(second));
    }
}

#[test]
fn time_that_the_server_lost_is_counted_once() {
    for transport in BOTH {
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "berry_bush");
        let beside = SPOT.step(Direction::South);
        yard.sim.set_block(beside, state("berry_bush"));
        // Five ticks are lost, which is one berry bush and not two.
        yard.sim.lose_ticks(5);
        yard.dig();
        let first = yard.ask(SPOT);
        yard.client.send(ClientMsg::Dig(Some(beside)));
        let second = yard.ask(beside);
        yard.sim.tick();
        assert!(yard.answer(first));
        assert!(!yard.answer(second));

        // And nothing of it is left for later.
        yard.sim.lose_ticks(5);
        yard.ticks(1);
        yard.client.send(ClientMsg::Dig(Some(beside)));
        let later = yard.ask(beside);
        yard.ticks(1);
        assert!(!yard.answer(later));
    }
}

#[test]
fn who_goes_out_of_reach_has_let_go() {
    for transport in BOTH {
        // Dirt by hand, a second.
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "dirt");
        yard.dig();
        yard.ticks(2);
        yard.walk(8.5, 2.5);
        yard.walk(2.5, 8.5);
        // Long enough had they stayed.
        assert!(!yard.break_now());

        // Who stays within reach goes on.
        yard.dig();
        yard.walk(8.5, 7.5);
        yard.walk(7.5, 8.5);
        yard.ticks(10);
        assert!(yard.break_now());
    }
}

#[test]
fn under_water_and_in_the_air_it_takes_longer() {
    let feet = BlockPos::new(8, FLOOR + 1, 8);
    let under = [
        feet.step(Direction::Down),
        feet.step(Direction::Down).step(Direction::Down),
    ];
    for transport in BOTH {
        // Three times a second under water.
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "dirt");
        yard.sim.set_block(feet.step(Direction::Up), state("water"));
        assert!(!yard.dig_for(55));
        assert!(yard.dig_for(58));

        // And as much with nothing under the feet.
        let mut yard = Yard::new(transport, GameMode::Survival, &[], "dirt");
        under.iter().for_each(|&pos| {
            yard.sim.set_block(pos, BlockState::AIR);
        });
        assert!(!yard.dig_for(55));
        assert!(yard.dig_for(58));

        // Who lands keeps what they have done: half of it in the air, half on the ground.
        for (on_ground, done) in [(5, false), (8, true)] {
            yard.sim.set_block(SPOT, state("dirt"));
            under.iter().for_each(|&pos| {
                yard.sim.set_block(pos, BlockState::AIR);
            });
            yard.dig();
            yard.ticks(31);
            under.iter().for_each(|&pos| {
                yard.sim.set_block(pos, state("stone"));
            });
            yard.ticks(on_ground);
            assert_eq!(yard.break_now(), done, "{on_ground}");
        }
    }
}
