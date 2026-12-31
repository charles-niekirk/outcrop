//! Outside creative mode, breaking a block takes time, and the server measures it.

mod common;

use common::{BOTH, FLOOR, Flat, TestClient, config, content, settle};
use outcrop_protocol::{ClientMsg, Crack, ServerMsg};
use outcrop_sim::{Sim, TransportKind};
use outcrop_types::{BlockPos, BlockState, GameMode, ItemStack};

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

    /// Asks for the block to be broken, ticks once, and says whether it is gone.
    fn break_now(&mut self) -> bool {
        self.seq += 1;
        let (seq, pos) = (self.seq, SPOT);
        self.client.send(ClientMsg::BreakBlock { seq, pos });
        self.sim.tick();
        self.client.read();
        let accepted = self.client.other.iter().rev().find_map(|msg| match *msg {
            ServerMsg::EditResult { seq: of, accepted } if of == seq => Some(accepted),
            _ => None,
        });
        accepted.expect("every edit is answered")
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
