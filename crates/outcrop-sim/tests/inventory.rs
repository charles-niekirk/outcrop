//! Items exist in one place at a time, whatever players do and whatever they pretend to do.

mod common;

use std::collections::BTreeMap;

use common::{BOTH, FLOOR, Flat, Gated, LONG, TestClient, config, content, settle};
use glam::{DVec3, Vec3};
use outcrop_content::{Footing, ItemRegistry, ToolKind, break_seconds};
use outcrop_protocol::{
    ClientMsg, ContainerId, HOTBAR_SLOTS, InventoryAction, InventorySlots, MoveInput, PlayerItems,
    ServerMsg, Slot, SlotRule,
};
use outcrop_save::RedbStore;
use outcrop_sim::inventory::{Container, Inventory, Reach, SLOTS, Slots, transact};
use outcrop_sim::{DamageSource, Sim, TransportKind};
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, Direction, GameMode, ItemId, ItemStack, TICKS_PER_SECOND,
};
use proptest::prelude::*;

fn world(transport: TransportKind, mode: GameMode) -> Sim {
    let mut config = config(Flat, transport);
    config.new_world_mode = mode;
    Sim::new(config).unwrap()
}

/// A world that is kept in this folder.
fn kept(folder: &std::path::Path, mode: GameMode) -> Sim {
    let mut config = config(Flat, TransportKind::Local);
    config.new_world_mode = mode;
    config.store = Some(Box::new(RedbStore::open(folder, &content()).unwrap()));
    Sim::new(config).unwrap()
}

fn stack(name: &str, count: u8) -> ItemStack {
    ItemStack::new(content().items.id(name).unwrap(), count).unwrap()
}

fn act(client: &mut TestClient, seq: u32, action: InventoryAction) {
    client.send(ClientMsg::InventoryAction { seq, action });
}

/// What the client was told last.
fn told(client: &TestClient) -> &InventorySlots {
    let slots = client.items.iter().rev().find_map(|msg| match msg {
        ServerMsg::InventorySlots(slots) => Some(&**slots),
        _ => None,
    });
    slots.expect("it was told")
}

fn ticks(sim: &mut Sim, count: u32) {
    (0..count).for_each(|_| sim.tick());
}

/// Items by kind and wear.
type Sum = BTreeMap<(u16, u16), u64>;

fn add_up(stacks: impl IntoIterator<Item = Option<ItemStack>>, sum: &mut Sum) {
    for stack in stacks.into_iter().flatten() {
        *sum.entry((stack.item.0, stack.damage)).or_default() += u64::from(stack.count.get());
    }
}

fn all_of(container: &dyn Container) -> impl Iterator<Item = Option<ItemStack>> + '_ {
    (0..container.len()).map(|slot| container.get(slot))
}

// Random actions.

/// Any slot, most of them real, from few enough to meet again.
fn slot() -> impl Strategy<Value = Slot> {
    prop_oneof![
        6 => (0_u8..4).prop_map(Slot::own),
        2 => (0_u8..SLOTS as u8).prop_map(Slot::own),
        3 => Just(Slot::CURSOR),
        // The numbers of the containers that are opened first.
        8 => (1_u8..4, 0_u8..6).prop_map(|(id, index)| Slot::new(ContainerId(id), index)),
        1 => any::<(u8, u8)>().prop_map(|(id, index)| Slot::new(ContainerId(id), index)),
    ]
}

fn count() -> impl Strategy<Value = u8> {
    prop_oneof![4 => 1_u8..8, 1 => any::<u8>()]
}

fn action() -> impl Strategy<Value = InventoryAction> {
    use InventoryAction as A;
    let forged = prop_oneof![
        Just(None),
        (any::<u16>(), any::<u8>()).prop_map(|(item, count)| ItemStack::new(ItemId(item), count)),
        (0_u16..40, 1_u8..=64).prop_map(|(item, count)| ItemStack::new(ItemId(item), count)),
    ];
    prop_oneof![
        4 => (slot(), slot(), count()).prop_map(|(from, to, count)| A::Move { from, to, count }),
        2 => (slot(), slot()).prop_map(|(from, to)| A::Split { from, to }),
        2 => (slot(), slot()).prop_map(|(a, b)| A::Swap { a, b }),
        3 => slot().prop_map(|from| A::QuickMove { from }),
        1 => (slot(), count()).prop_map(|(from, count)| A::Drop { from, count }),
        2 => slot().prop_map(|to| A::Collect { to }),
        3 => (slot(), prop::collection::vec(slot(), 0..8), any::<bool>())
            .prop_map(|(from, to, one_each)| A::Spread { from, to, one_each }),
        1 => (slot(), forged).prop_map(|(to, stack)| A::Create { to, stack }),
        1 => Just(A::Close),
    ]
}

/// Stacks of few kinds: some alike, some that burn, some that wear out, and one that nothing is
/// known about.
fn stacks(count: usize) -> impl Strategy<Value = Vec<Option<ItemStack>>> {
    let content = content();
    let one = prop_oneof![
        2 => Just(None),
        3 => (0_usize..5, 1_u8..=64).prop_map(move |(kind, count)| {
            let kind = ["stone", "planks", "coal", "iron_axe", "stone_pickaxe"][kind];
            let item = content.items.id(kind).unwrap();
            let most = content.items.get(item).unwrap().max_stack.get();
            let mut stack = ItemStack::new(item, count.min(most)).unwrap();
            // Also where it means nothing yet: what differs never becomes one stack.
            stack.damage = u16::from(count % 3);
            // A pickaxe that is nearly worn out.
            if let Some(tool) = content.tools.get(item)
                && kind == "stone_pickaxe"
            {
                stack.damage = tool.uses - 1 - u16::from(count % 3);
            }
            Some(stack)
        }),
    ];
    let unknown = prop::bool::weighted(0.05);
    (prop::collection::vec(one, count), unknown).prop_map(|(mut stacks, unknown)| {
        if unknown {
            stacks[0] = ItemStack::new(ItemId(60_000), 3);
        }
        stacks
    })
}

/// A place to put things, one that only burns, and one that gives and takes nothing.
fn rules() -> Vec<SlotRule> {
    let any = SlotRule::Any;
    vec![any, any, any, any, SlotRule::Fuel, SlotRule::Output]
}

fn filled(stacks: &[Option<ItemStack>]) -> Slots {
    let mut slots = Slots::new(rules());
    slots.assign(stacks);
    // Nobody could have put these there.
    if let Some(wrong) = slots.get(4)
        && content()
            .items
            .get(wrong.item)
            .is_none_or(|item| item.burns == 0)
    {
        slots.set(4, None);
    }
    slots
}

fn assert_orderly(container: &dyn Container, items: &ItemRegistry) {
    for slot in 0..container.len() {
        let Some(stack) = container.get(slot) else {
            continue;
        };
        if let Some(props) = items.get(stack.item) {
            assert!(stack.count <= props.max_stack, "{stack:?} in slot {slot}");
            assert!(container.rule(slot) != SlotRule::Fuel || props.burns > 0);
        }
        assert!(container.rule(slot) != SlotRule::Armour, "{stack:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// The rules by themselves: what is refused changes nothing, and what is not only moves
    /// things about.
    #[test]
    fn an_action_moves_items_or_does_nothing(
        own in stacks(12),
        there in stacks(6),
        actions in prop::collection::vec(action(), 1..40),
    ) {
        let content = content();
        let items = &content.items;
        let mut inventory = Inventory::default();
        for (slot, stack) in own.iter().enumerate() {
            inventory.set(slot, *stack);
        }
        let mut open = filled(&there);
        let sum = |inventory: &Inventory, open: &Slots, thrown: &[Option<ItemStack>]| {
            let mut sum = Sum::new();
            add_up(all_of(inventory), &mut sum);
            add_up(all_of(open), &mut sum);
            add_up([inventory.cursor()], &mut sum);
            add_up(thrown.iter().copied(), &mut sum);
            sum
        };
        let expected = sum(&inventory, &open, &[]);
        let mut thrown = Vec::new();
        for action in &actions {
            let before = (inventory, open.clone());
            let mut reach = Reach {
                own: &mut inventory,
                open: Some((ContainerId(1), &mut open)),
            };
            match transact(&mut reach, action, items, false) {
                Ok(stack) => thrown.push(stack),
                Err(_) => prop_assert_eq!(&before, &(inventory, open.clone()), "{:?}", action),
            }
            prop_assert_eq!(&sum(&inventory, &open, &thrown), &expected, "{:?}", action);
            assert_orderly(&inventory, items);
            assert_orderly(&open, items);
            // Nothing is ever put where things only come out.
            if let Some(stack) = open.get(5) {
                let had = before.1.get(5).expect("not out of nowhere");
                prop_assert!(had.item == stack.item && had.count >= stack.count);
            }
        }
    }
}

/// Something that happens to two players and what they share.
#[derive(Clone, Debug)]
enum Event {
    /// By which of them.
    Act(usize, InventoryAction),
    Hold(usize, u8),
    /// One of the two chests.
    Open(usize, usize),
    /// One of the two digs a block of one of the [`DUG`] kinds, and gives up after so many ticks.
    Mine(usize, usize, u32),
    Die(usize),
    Respawn(usize),
    Tick,
}

fn event() -> impl Strategy<Value = Event> {
    let who = 0_usize..2;
    prop_oneof![
        16 => (who.clone(), action()).prop_map(|(who, action)| Event::Act(who, action)),
        1 => (who.clone(), any::<u8>()).prop_map(|(who, slot)| Event::Hold(who, slot)),
        2 => (who.clone(), 0_usize..2).prop_map(|(who, chest)| Event::Open(who, chest)),
        2 => (who.clone(), 0..DUG.len(), 0_u32..60).prop_map(|(who, kind, ticks)| {
            Event::Mine(who, kind, ticks)
        }),
        1 => who.clone().prop_map(Event::Die),
        2 => who.prop_map(Event::Respawn),
        8 => Just(Event::Tick),
    ]
}

/// What is dug in [`play`].
const DUG: [&str; 5] = ["dirt", "stone", "planks", "grass_tuft", "copper_ore"];

/// Changes `expected` by what digging this block with `held` in the hand gives and takes.
/// `got` says how much of what comes in a number that varies.
fn mined(expected: &mut Sum, got: &Sum, state: BlockState, held: Option<ItemStack>) {
    let content = content();
    let name = content.blocks.name(state);
    let tool = content.tools.of(held);
    let pickaxe = tool.filter(|tool| tool.kind == ToolKind::Pickaxe);
    let mut add = |item: &str, count: u64| {
        let item = content.items.id(item).unwrap();
        *expected.entry((item.0, 0)).or_default() += count;
    };
    match name.as_str() {
        "dirt" | "planks" => add(&name, 1),
        "stone" if pickaxe.is_some() => add("stone", 1),
        "copper_ore" if pickaxe.is_some_and(|tool| tool.tier >= 2) => {
            let raw = content.items.id("raw_copper").unwrap();
            let count = |sum: &Sum| sum.get(&(raw.0, 0)).copied().unwrap_or(0);
            let came = count(got) - count(expected);
            assert!((2..=3).contains(&came), "{came}");
            *expected.entry((raw.0, 0)).or_default() += came;
        }
        _ => {}
    }
    if let Some((held, tool)) = held.zip(tool)
        && content.blocks.props(state).hardness > 0.0
    {
        let worn = (held.item.0, held.damage);
        *expected.get_mut(&worn).unwrap() -= 1;
        if held.damage + 1 < tool.uses {
            *expected.entry((worn.0, worn.1 + 1)).or_default() += 1;
        }
    }
    expected.retain(|_, count| *count > 0);
}

/// Plays all of it with a real server and compares sums, and what clients believe at the end.
fn play(
    transport: TransportKind,
    own: &[Vec<Option<ItemStack>>; 2],
    chests: &[Vec<Option<ItemStack>>; 2],
    events: &[Event],
) {
    let content = content();
    let mut sim = world(transport, GameMode::Survival);
    let mut clients = [(); 2].map(|()| TestClient::join(&mut sim, 1));
    for client in &mut clients {
        settle(&mut sim, client);
        // Or nothing would kill them.
        client.send(ClientMsg::Ready);
    }
    sim.tick();
    let mut keys = chests
        .each_ref()
        .map(|there| sim.add_container(Box::new(filled(there))));
    let mut expected = Sum::new();
    chests
        .iter()
        .for_each(|there| add_up(all_of(&filled(there)), &mut expected));
    for (client, own) in clients.iter().zip(own) {
        for stack in own.iter().flatten() {
            let mut given = Sum::new();
            let left = sim.give(&client.name, *stack);
            add_up([Some(*stack)], &mut given);
            let mut refused = Sum::new();
            add_up([left], &mut refused);
            for (kind, count) in given {
                let count = count - refused.get(&kind).copied().unwrap_or(0);
                *expected.entry(kind).or_default() += count;
            }
        }
    }
    expected.retain(|_, count| *count > 0);
    let mut seq = [0; 2];
    let total = |sim: &mut Sim, clients: &[TestClient; 2], keys: &mut [_; 2]| {
        let mut sum = Sum::new();
        for client in clients {
            let inventory = sim.inventory(&client.name).unwrap();
            assert_orderly(&inventory, &content.items);
            add_up(all_of(&inventory), &mut sum);
            add_up([inventory.cursor()], &mut sum);
        }
        for key in keys {
            let there = sim.remove_container(*key).unwrap();
            add_up(all_of(&*there), &mut sum);
            *key = sim.add_container(there);
        }
        add_up(sim.dropped().into_iter().map(Some), &mut sum);
        // A tool that has worn out is nowhere.
        for &(item, damage) in sum.keys() {
            let tool = content.tools.get(ItemId(item));
            assert!(
                tool.is_none_or(|tool| damage < tool.uses),
                "{item} {damage}"
            );
        }
        sum
    };
    for event in events {
        match event {
            Event::Act(who, action) => {
                seq[*who] += 1;
                act(&mut clients[*who], seq[*who], action.clone());
            }
            Event::Hold(who, slot) => clients[*who].send(ClientMsg::HeldSlot(*slot)),
            Event::Open(who, chest) => {
                assert!(sim.open_container(&clients[*who].name, keys[*chest]));
            }
            Event::Mine(who, kind, after) => {
                // What was asked for before is done first.
                sim.tick();
                let client = &mut clients[*who];
                let spot = BlockPos::new(11, FLOOR + 1, 6 + 2 * *who as i32);
                let kind = content.blocks.state(DUG[*kind]).unwrap();
                sim.set_block(spot, kind);
                let name = client.name.clone();
                let inventory = |sim: &mut Sim| sim.inventory(&name).unwrap();
                let in_hand = |own: Inventory| (own.held_slot(), own.held());
                let dead = sim.vitals(&client.name).unwrap().health == 0;
                let (slot, first) = in_hand(inventory(&mut sim));
                client.send(ClientMsg::Dig(Some(spot)));
                ticks(&mut sim, *after);
                let (now, held) = in_hand(inventory(&mut sim));
                seq[*who] += 1;
                let msg = ClientMsg::BreakBlock {
                    seq: seq[*who],
                    pos: spot,
                };
                client.send(msg);
                sim.tick();
                let is_broken = sim.set_block(spot, BlockState::AIR) == Some(BlockState::AIR);
                // Where the hand did not change, the server's count decides.
                let item = |held: Option<ItemStack>| held.map(|held| held.item);
                if dead {
                    assert!(!is_broken, "the dead dig nothing");
                } else if (slot, item(first)) == (now, item(held)) {
                    let props = content.blocks.props(kind);
                    let seconds = break_seconds(
                        props.hardness,
                        content.blocks.digging(kind),
                        content.tools.of(held),
                        Footing::default(),
                    );
                    let needed = seconds.unwrap() * f64::from(TICKS_PER_SECOND);
                    let is_due = f64::from(*after) + 2.0 >= needed - 1e-6;
                    assert_eq!(is_broken, is_due, "{after} of {needed} ticks");
                }
                if is_broken {
                    let got = total(&mut sim, &clients, &mut keys);
                    mined(&mut expected, &got, kind, held);
                }
                assert_eq!(total(&mut sim, &clients, &mut keys), expected, "{event:?}");
            }
            Event::Die(who) => {
                // Or one who has just begun again would take no harm.
                clients[*who].send(ClientMsg::Ready);
                sim.damage(&clients[*who].name, u8::MAX, DamageSource::Drowning);
            }
            Event::Respawn(who) => clients[*who].send(ClientMsg::Respawn),
            Event::Tick => sim.tick(),
        }
    }
    sim.tick();
    for (client, seq) in clients.iter_mut().zip(seq) {
        client.read();
        assert!(!client.gone);
        let told = told(client);
        let inventory = sim.inventory(&client.name).unwrap();
        assert_eq!(told.own, *inventory.items(), "the client knows the truth");
        assert_eq!(told.answered, seq);
        assert!(usize::from(inventory.held_slot()) < HOTBAR_SLOTS);
    }
    assert_eq!(total(&mut sim, &clients, &mut keys), expected);
    // Everything that lies about comes to rest or is picked up, and still nothing is gone.
    ticks(&mut sim, 60);
    assert_eq!(total(&mut sim, &clients, &mut keys), expected);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn two_players_at_the_same_chests_neither_make_nor_lose_an_item(
        first in stacks(8),
        second in stacks(8),
        near in stacks(6),
        far in stacks(6),
        events in prop::collection::vec(event(), 1..120),
    ) {
        for transport in BOTH {
            play(transport, &[first.clone(), second.clone()], &[near.clone(), far.clone()], &events);
        }
    }
}

/// Each of them by itself, so that a refusal is one for the right reason.
#[test]
fn forged_actions_are_refused_and_answered() {
    for transport in BOTH {
        let mut sim = world(transport, GameMode::Survival);
        let mut client = TestClient::join(&mut sim, 1);
        settle(&mut sim, &mut client);
        let name = client.name.clone();
        assert_eq!(sim.give(&name, stack("stone", 10)), None);
        let key = sim.add_container(Box::new(filled(&[Some(stack("coal", 5))])));
        // It was never opened for this player.
        let chest = |index| Slot::new(ContainerId(1), index);
        let (first, second) = (Slot::own(0), Slot::own(1));
        let from_first = |to, count| InventoryAction::Move {
            from: first,
            to,
            count,
        };
        let forged = [
            from_first(second, 11),
            from_first(second, 0),
            from_first(first, 1),
            from_first(Slot::own(SLOTS as u8), 1),
            from_first(Slot::new(ContainerId::CURSOR, 1), 1),
            // No armour yet.
            from_first(Slot::own(SLOTS as u8 - 1), 1),
            from_first(chest(0), 1),
            InventoryAction::QuickMove { from: chest(0) },
            InventoryAction::Collect { to: chest(0) },
            InventoryAction::Drop {
                from: first,
                count: 11,
            },
            InventoryAction::Drop {
                from: first,
                count: 0,
            },
            InventoryAction::Drop {
                from: second,
                count: 1,
            },
            InventoryAction::Create {
                to: second,
                stack: Some(stack("stone", 1)),
            },
            InventoryAction::Spread {
                from: first,
                to: vec![second, second],
                one_each: true,
            },
            InventoryAction::Spread {
                from: first,
                to: vec![first],
                one_each: true,
            },
            InventoryAction::Spread {
                from: first,
                to: vec![second; 60_000],
                one_each: false,
            },
        ];
        let before = sim.inventory(&name).unwrap();
        for (action, seq) in forged.into_iter().zip(1..) {
            act(&mut client, seq, action.clone());
            sim.tick();
            client.read();
            assert_eq!(told(&client).answered, seq, "{action:?}");
            assert_eq!(sim.inventory(&name), Some(before), "{action:?}");
        }
        // Once it is open, the same is possible, and not any more after it was closed.
        assert!(sim.open_container(&name, key));
        act(
            &mut client,
            50,
            InventoryAction::QuickMove { from: chest(0) },
        );
        act(&mut client, 51, InventoryAction::Close);
        act(&mut client, 52, InventoryAction::QuickMove { from: first });
        act(&mut client, 53, from_first(chest(1), 1));
        ticks(&mut sim, 2);
        let after = sim.inventory(&name).unwrap();
        assert_eq!(after.get(1), Some(stack("coal", 5)));
        assert_eq!(after.get(HOTBAR_SLOTS), Some(stack("stone", 10)));
        assert!(all_of(&*sim.remove_container(key).unwrap()).all(|there| there.is_none()));
        assert!(!client.gone);
    }
}

#[test]
fn whoever_looks_into_a_container_sees_what_others_do_and_that_it_is_gone() {
    for transport in BOTH {
        let mut sim = world(transport, GameMode::Survival);
        let mut clients = [(); 2].map(|()| TestClient::join(&mut sim, 1));
        let key = sim.add_container(Box::new(filled(&[Some(stack("coal", 5))])));
        for client in &mut clients {
            settle(&mut sim, client);
            assert!(sim.open_container(&client.name, key));
        }
        sim.tick();
        let from = Slot::new(ContainerId(1), 0);
        for client in &mut clients {
            act(
                client,
                1,
                InventoryAction::Move {
                    from,
                    to: Slot::CURSOR,
                    count: 3,
                },
            );
        }
        sim.tick();
        // The first was faster, and there were only two left for the second.
        let cursor = |sim: &mut Sim, i: usize, clients: &[TestClient; 2]| {
            sim.inventory(&clients[i].name).unwrap().cursor()
        };
        assert_eq!(cursor(&mut sim, 0, &clients), Some(stack("coal", 3)));
        assert_eq!(cursor(&mut sim, 1, &clients), None);
        for client in &mut clients {
            client.read();
            let opened = client.items.iter().any(|msg| {
                matches!(msg, ServerMsg::ContainerOpened { container: ContainerId(1), rules: r }
                    if *r == rules())
            });
            assert!(opened);
            let (id, there) = told(client).open.clone().unwrap();
            assert_eq!((id, there[0]), (ContainerId(1), Some(stack("coal", 2))));
        }
        drop(sim.remove_container(key));
        for client in &mut clients {
            act(client, 2, InventoryAction::QuickMove { from });
        }
        ticks(&mut sim, 2);
        for client in &mut clients {
            client.read();
            let closed =
                |msg: &ServerMsg| matches!(msg, ServerMsg::ContainerClosed(ContainerId(1)));
            assert!(client.items.iter().any(closed));
            assert_eq!(told(client).open, None);
        }
        // What hangs on the pointer goes to the slots when the screen is closed.
        act(&mut clients[0], 3, InventoryAction::Close);
        sim.tick();
        let first = sim.inventory(&clients[0].name).unwrap();
        assert_eq!(
            (first.cursor(), first.get(0)),
            (None, Some(stack("coal", 3)))
        );
    }
}

/// With the block in the hand, where the player looks at the floor.
fn place(client: &mut TestClient, seq: u32, against: BlockPos, name: &str) {
    let state = content().blocks.state(name).unwrap();
    let msg = ClientMsg::PlaceBlock {
        seq,
        against,
        face: Direction::Up,
        state,
    };
    // Not through `send`, which would take the block in the hand.
    client.transport.send(msg).unwrap();
}

/// What a client knows to be there.
fn block(client: &TestClient, pos: BlockPos) -> BlockState {
    let changes = client.other.iter().rev().filter_map(|msg| match msg {
        ServerMsg::BlocksChanged { section, blocks } if *section == pos.section() => Some(blocks),
        _ => None,
    });
    let mut changes = changes.flat_map(|blocks| blocks.iter().rev());
    let changed = changes.find(|(local, _)| pos.section().block(*local) == pos);
    changed.map_or_else(
        || client.columns[&pos.column()].get(pos),
        |(_, state)| *state,
    )
}

/// On foot along the floor, as fast as players go in survival.
fn walk(sim: &mut Sim, client: &mut TestClient, seq: &mut u32, from: DVec3, to: DVec3) {
    for step in 1..=20 {
        *seq += 1;
        let position = from.lerp(to, f64::from(step) / 20.0);
        client.send(ClientMsg::Move(MoveInput {
            seq: *seq,
            position,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: true,
            sneaking: false,
            flying: false,
        }));
        sim.tick();
    }
}

/// Digs for so many ticks, and then asks for the block to be broken.
fn dig(sim: &mut Sim, client: &mut TestClient, seq: u32, pos: BlockPos, after: u32) {
    client.send(ClientMsg::Dig(Some(pos)));
    ticks(sim, after);
    client.send(ClientMsg::BreakBlock { seq, pos });
    sim.tick();
}

const START: DVec3 = DVec3::new(8.5, FLOOR as f64 + 1.0, 8.5);

#[test]
fn in_survival_blocks_are_used_up_and_come_back_as_items() {
    let content = content();
    let coal = content.items.id("coal").unwrap();
    let dirt = content.items.id("dirt").unwrap();
    for transport in BOTH {
        let mut sim = world(transport, GameMode::Survival);
        let mut client = TestClient::join(&mut sim, 1);
        settle(&mut sim, &mut client);
        let name = client.name.clone();
        sim.give(&name, stack("dirt", 2));
        sim.give(&name, stack("coal", 1));
        let held = |sim: &mut Sim| sim.inventory(&name).unwrap().held();
        let spot = BlockPos::new(11, FLOOR, 8);
        place(&mut client, 1, spot, "dirt");
        // In the player, on something that is not there, and what is not in the hand.
        place(&mut client, 2, BlockPos::new(8, FLOOR, 8), "dirt");
        place(&mut client, 3, BlockPos::new(8, FLOOR + 9, 8), "dirt");
        place(&mut client, 4, spot, "planks");
        sim.tick();
        assert_eq!(held(&mut sim), Some(stack("dirt", 1)));
        client.read();
        assert_eq!(told(&client).answered, 4);
        // Coal is no block, and an empty hand has none.
        client.send(ClientMsg::HeldSlot(1));
        place(&mut client, 5, BlockPos::new(11, FLOOR, 9), "dirt");
        client.send(ClientMsg::HeldSlot(2));
        place(&mut client, 6, BlockPos::new(11, FLOOR, 9), "dirt");
        client.send(ClientMsg::HeldSlot(0));
        place(&mut client, 7, BlockPos::new(11, FLOOR, 9), "dirt");
        place(&mut client, 8, BlockPos::new(11, FLOOR, 10), "dirt");
        sim.tick();
        assert_eq!(held(&mut sim), None);

        // And back: what is broken lies there for a moment, and then goes to the player. By hand
        // that takes a second each.
        for (seq, z) in [(9, 8), (10, 9)] {
            dig(
                &mut sim,
                &mut client,
                seq,
                BlockPos::new(11, FLOOR + 1, z),
                20,
            );
        }
        assert_eq!(sim.count_dropped(dirt), 2);
        walk(&mut sim, &mut client, &mut 0, START, START + DVec3::X * 2.0);
        ticks(&mut sim, 40);
        assert_eq!(
            (sim.count_dropped(dirt), held(&mut sim)),
            (0, Some(stack("dirt", 2)))
        );
        assert_eq!(sim.count_dropped(coal), 0);
    }
}

#[test]
fn in_creative_nothing_drops_and_nothing_runs_out() {
    let mut sim = world(TransportKind::Local, GameMode::Creative);
    let mut client = TestClient::join(&mut sim, 1);
    settle(&mut sim, &mut client);
    let name = client.name.clone();
    let stone = stack("stone", 1);
    act(
        &mut client,
        1,
        InventoryAction::Create {
            to: Slot::own(0),
            stack: Some(stone),
        },
    );
    for (seq, z) in (2..).zip(6..11) {
        place(&mut client, seq, BlockPos::new(11, FLOOR, z), "stone");
        client.send(ClientMsg::BreakBlock {
            seq: seq + 10,
            pos: BlockPos::new(11, FLOOR, z),
        });
    }
    ticks(&mut sim, 5);
    client.read();
    assert!(!block(&client, BlockPos::new(11, FLOOR + 1, 8)).is_air());
    assert_eq!(sim.inventory(&name).unwrap().held(), Some(stone));
    assert_eq!(sim.count_dropped(stone.item), 0);
    // Too many of them, and what there is not.
    let forged = [
        ItemStack::new(stone.item, 255),
        ItemStack::new(ItemId(60_000), 1),
    ];
    for (stack, seq) in forged.into_iter().zip(50..) {
        act(
            &mut client,
            seq,
            InventoryAction::Create {
                to: Slot::own(1),
                stack,
            },
        );
    }
    sim.tick();
    assert_eq!(sim.inventory(&name).unwrap().get(1), None);
}

/// Throws one after the other from the first slot, and goes up. In creative mode, as others do
/// not fly.
fn throw(sim: &mut Sim, client: &mut TestClient, stack: ItemStack, count: u8) {
    let create = InventoryAction::Create {
        to: Slot::own(0),
        stack: Some(stack),
    };
    act(client, 1, create);
    for seq in 2..2 + u32::from(count) {
        act(
            client,
            seq,
            InventoryAction::Drop {
                from: Slot::own(0),
                count: 1,
            },
        );
    }
    sim.tick();
    client.move_to(START + DVec3::Y * 6.0);
    // The rest of them is not needed.
    let to = Slot::own(0);
    act(client, 99, InventoryAction::Create { to, stack: None });
    sim.tick();
}

#[test]
fn items_that_lie_together_join_and_vanish_after_five_minutes() {
    let mut sim = world(TransportKind::Local, GameMode::Creative);
    let mut client = TestClient::join(&mut sim, 1);
    settle(&mut sim, &mut client);
    let stone = stack("stone", 1).item;
    throw(&mut sim, &mut client, stack("stone", 9), 5);
    assert_eq!(sim.count_dropped(stone), 5);
    ticks(&mut sim, 5 * TICKS_PER_SECOND);
    client.read();
    let mut lying = BTreeMap::new();
    let mut hear = |client: &mut TestClient| {
        client.read();
        let mut news = 0;
        for msg in client.items.drain(..) {
            if let ServerMsg::DroppedItems(items) = msg {
                news += 1;
                items.gone.iter().for_each(|id| {
                    lying.remove(id);
                });
                lying.extend(
                    items
                        .seen
                        .iter()
                        .map(|item| (item.id, item.stack.count.get())),
                );
            }
        }
        (
            news,
            lying.values().map(|&count| u32::from(count)).sum::<u32>(),
            lying.len(),
        )
    };
    let (_, sum, heaps) = hear(&mut client);
    assert!(sum == 5 && heaps < 5, "{sum} in {heaps}");
    // While they lie still, there is nothing to say about them.
    ticks(&mut sim, 5 * TICKS_PER_SECOND);
    let (news, sum, _) = hear(&mut client);
    assert!(news <= 1 && sum == 5, "{news} messages about {sum}");
    ticks(&mut sim, 4 * 60 * TICKS_PER_SECOND);
    assert_eq!(sim.count_dropped(stone), 5);
    ticks(&mut sim, 60 * TICKS_PER_SECOND);
    assert_eq!(sim.count_dropped(stone), 0);
    // Whoever has read nothing for minutes is told as soon as they do.
    client.read();
    sim.tick();
    let (_, sum, heaps) = hear(&mut client);
    assert_eq!((sum, heaps), (0, 0));
}

/// Goes so far away that all around the start is let go.
fn go_away(sim: &mut Sim, client: &mut TestClient) {
    for step in 1..=12 {
        client.move_to(DVec3::new(8.5 + f64::from(step) * 30.0, 90.0, 8.5));
        ticks(sim, 4);
    }
    let start = std::time::Instant::now();
    while client.columns.contains_key(&ColumnPos::new(0, 0)) {
        assert!(start.elapsed() < LONG);
        sim.tick();
        client.read();
    }
    // The server keeps them for a while longer.
    ticks(sim, 40);
}

#[test]
fn items_wait_with_their_column_while_nobody_is_there() {
    let folder = tempfile::tempdir().unwrap();
    let mut sim = kept(folder.path(), GameMode::Creative);
    let mut client = TestClient::join(&mut sim, 1);
    settle(&mut sim, &mut client);
    let coal = stack("coal", 1).item;
    throw(&mut sim, &mut client, stack("coal", 5), 3);
    ticks(&mut sim, 40);
    assert_eq!(sim.count_dropped(coal), 3);
    go_away(&mut sim, &mut client);
    assert_eq!(
        sim.count_dropped(coal),
        0,
        "they are not among the loaded ones"
    );
    client.move_to(DVec3::new(8.5, 70.0, 8.5));
    settle(&mut sim, &mut client);
    assert_eq!(sim.count_dropped(coal), 3);
    // Also if the world is left meanwhile, though nothing but items has changed in that column.
    sim.stop().unwrap();
    let mut sim = kept(folder.path(), GameMode::Creative);
    let mut other = TestClient::join(&mut sim, 1);
    settle(&mut sim, &mut other);
    // Whoever begins there may have picked them up by now.
    let mut found = Sum::new();
    add_up(all_of(&sim.inventory(&other.name).unwrap()), &mut found);
    let found = found.get(&(coal.0, 0)).copied().unwrap_or(0);
    assert_eq!(sim.count_dropped(coal) + found, 3);
}

#[test]
fn a_player_gets_back_what_they_had() {
    for transport in BOTH {
        let folder = tempfile::tempdir().unwrap();
        let open = || {
            let mut config = config(Flat, transport);
            config.new_world_mode = GameMode::Survival;
            config.store = Some(Box::new(
                RedbStore::open(folder.path(), &content()).unwrap(),
            ));
            Sim::new(config).unwrap()
        };
        let mut sim = open();
        let mut client = TestClient::join(&mut sim, 1);
        settle(&mut sim, &mut client);
        let name = client.name.clone();
        let mut axe = stack("iron_axe", 1);
        axe.damage = 17;
        for stack in [stack("stone", 64), axe, stack("coal", 9)] {
            assert_eq!(sim.give(&name, stack), None);
        }
        act(
            &mut client,
            1,
            InventoryAction::QuickMove { from: Slot::own(0) },
        );
        act(
            &mut client,
            2,
            InventoryAction::Split {
                from: Slot::own(2),
                to: Slot::CURSOR,
            },
        );
        client.send(ClientMsg::HeldSlot(1));
        // Quits with coal on the pointer.
        sim.stop().unwrap();

        let mut sim = open();
        let mut again = TestClient::new(sim.connect());
        again.name = name.clone();
        again.hello(1);
        settle(&mut sim, &mut again);
        let own = sim.inventory(&name).unwrap();
        let mut expected = PlayerItems::default();
        expected.main[0] = Some(stack("stone", 64));
        expected.hotbar[1] = Some(axe);
        expected.hotbar[2] = Some(stack("coal", 9));
        assert_eq!((own.items(), own.held()), (&expected, Some(axe)));
        assert_eq!(told(&again).own, expected);
        let held = |msg: &ServerMsg| matches!(msg, ServerMsg::HeldSlot(1));
        assert_eq!(again.items.iter().filter(|msg| held(msg)).count(), 1);
        // Leaves by itself this time, and somebody else has none of it.
        again.send(ClientMsg::Goodbye);
        let mut other = TestClient::join(&mut sim, 1);
        settle(&mut sim, &mut other);
        assert!(sim.inventory(&other.name).unwrap().has_nothing());
        sim.stop().unwrap();
        let mut sim = open();
        let mut last = TestClient::new(sim.connect());
        last.name = name.clone();
        last.hello(1);
        settle(&mut sim, &mut last);
        assert_eq!(sim.inventory(&name).unwrap().items(), &expected);
    }
}

#[test]
fn nobody_joins_twice_and_has_everything_twice() {
    let mut sim = world(TransportKind::Local, GameMode::Survival);
    let mut first = TestClient::join(&mut sim, 1);
    let mut second = TestClient::new(sim.connect());
    second.name = first.name.clone();
    second.hello(1);
    settle(&mut sim, &mut first);
    second.read();
    assert!(second.dismissal().contains("name"));
    assert_eq!(sim.players(), 1);
    // Whoever comes back after that one has left is welcome.
    first.send(ClientMsg::Goodbye);
    let mut third = TestClient::new(sim.connect());
    third.name = first.name.clone();
    sim.tick();
    third.hello(1);
    settle(&mut sim, &mut third);
    assert_eq!(sim.players(), 1);
}

/// Sand that lands on a torch cannot become a block there.
#[test]
fn a_falling_block_that_breaks_is_an_item_in_survival() {
    let content = content();
    let state = |name: &str| content.blocks.state(name).unwrap();
    for (mode, expected) in [(GameMode::Survival, 1), (GameMode::Creative, 0)] {
        let mut sim = world(TransportKind::Local, mode);
        let mut client = TestClient::join(&mut sim, 1);
        settle(&mut sim, &mut client);
        // Out of reach of the player.
        let torch = BlockPos::new(20, FLOOR + 1, 20);
        sim.set_block(torch, state("torch")).unwrap();
        sim.set_block(torch.step(Direction::Up).step(Direction::Up), state("sand"));
        ticks(&mut sim, 60);
        let sand = content.items.id("sand").unwrap();
        assert_eq!(sim.count_dropped(sand), expected, "{mode:?}");
        client.read();
        assert_eq!(block(&client, torch), state("torch"));
    }
}

#[test]
fn whoever_has_no_room_leaves_it_on_the_ground() {
    let mut sim = world(TransportKind::Local, GameMode::Survival);
    let mut client = TestClient::join(&mut sim, 1);
    settle(&mut sim, &mut client);
    let name = client.name.clone();
    let coal = stack("coal", 1).item;
    let room = (SLOTS - outcrop_protocol::ARMOUR_SLOTS) as u32;
    for _ in 0..room - 1 {
        assert_eq!(sim.give(&name, stack("stone", 64)), None);
    }
    assert_eq!(sim.give(&name, stack("coal", 60)), None);
    // Full but for four more pieces of coal. Taken on the pointer, there is a free slot, which is
    // filled again, so that the pointer has nowhere to go when the screen is closed.
    let last = Slot::own(room as u8 - 1);
    act(
        &mut client,
        1,
        InventoryAction::Move {
            from: last,
            to: Slot::CURSOR,
            count: 60,
        },
    );
    sim.tick();
    assert_eq!(sim.give(&name, stack("stone", 64)), None);
    act(&mut client, 2, InventoryAction::Close);
    sim.tick();
    assert_eq!(sim.count_dropped(coal), 60);
    ticks(&mut sim, 100);
    assert_eq!(sim.count_dropped(coal), 60);
    // Four pieces fit now, and the others stay.
    act(
        &mut client,
        3,
        InventoryAction::Drop {
            from: Slot::own(3),
            count: 64,
        },
    );
    ticks(&mut sim, 1);
    assert_eq!(sim.give(&name, stack("coal", 60)), None);
    client.move_to(DVec3::new(8.5, f64::from(FLOOR) + 1.0, 6.5));
    ticks(&mut sim, 200);
    let own = sim.inventory(&name).unwrap();
    let mut sum = Sum::new();
    add_up(all_of(&own), &mut sum);
    let carried = sum.get(&(coal.0, 0)).copied().unwrap_or(0);
    assert_eq!(carried + sim.count_dropped(coal), 120);
}

/// A plant gives way to what is built there, also to one of its own kind.
#[test]
fn a_plant_is_not_used_up_on_itself_and_not_lost_under_a_block() {
    let content = content();
    for transport in BOTH {
        let mut sim = world(transport, GameMode::Survival);
        let mut client = TestClient::join(&mut sim, 1);
        settle(&mut sim, &mut client);
        let name = client.name.clone();
        let dead_bush = stack("dead_bush", 1).item;
        sim.give(&name, stack("dead_bush", 5));
        sim.give(&name, stack("stone", 1));
        let spot = BlockPos::new(11, FLOOR, 8);
        let above = spot.step(Direction::Up);
        place(&mut client, 1, spot, "dead_bush");
        for seq in 2..8 {
            place(&mut client, seq, above, "dead_bush");
        }
        sim.tick();
        client.read();
        let own = sim.inventory(&name).unwrap();
        assert_eq!(own.get(0), Some(stack("dead_bush", 4)));
        assert_eq!(told(&client).answered, 7);
        client.send(ClientMsg::HeldSlot(1));
        place(&mut client, 8, above, "stone");
        ticks(&mut sim, 2);
        client.read();
        assert_eq!(
            block(&client, above),
            content.blocks.state("stone").unwrap()
        );
        assert_eq!(sim.inventory(&name).unwrap().get(1), None);
        assert_eq!(sim.count_dropped(dead_bush), 1);
    }
}

#[test]
fn nothing_is_thrown_where_there_is_no_ground() {
    let (generator, gate) = Gated::new();
    let mut config = config(generator, TransportKind::Local);
    config.new_world_mode = GameMode::Survival;
    let mut sim = Sim::new(config).unwrap();
    let mut client = TestClient::join(&mut sim, 1);
    sim.tick();
    let name = client.name.clone();
    let coal = stack("coal", 9);
    assert_eq!(sim.give(&name, coal), None);
    let from = Slot::own(0);
    act(&mut client, 1, InventoryAction::Drop { from, count: 9 });
    sim.tick();
    assert_eq!(sim.inventory(&name).unwrap().get(0), Some(coal));
    assert!(sim.dropped().is_empty());
    gate.open();
    settle(&mut sim, &mut client);
    act(&mut client, 2, InventoryAction::Drop { from, count: 9 });
    sim.tick();
    assert_eq!(sim.dropped(), [coal]);
}

/// Looks along the ground to the east.
fn face_east(client: &mut TestClient, position: DVec3) {
    client.send(ClientMsg::Move(MoveInput {
        seq: 1,
        position,
        velocity: Vec3::ZERO,
        yaw: std::f32::consts::FRAC_PI_2,
        pitch: 0.0,
        on_ground: false,
        sneaking: false,
        flying: true,
    }));
}

/// The most that lie in one column, and that one player throws at once.
const MOST_IN_COLUMN: usize = 256;
const MOST_THROWS: usize = SLOTS + 1;

#[test]
fn what_is_thrown_is_limited_and_what_is_refused_stays_with_the_player() {
    let mut sim = world(TransportKind::Local, GameMode::Creative);
    let mut client = TestClient::join(&mut sim, 1);
    settle(&mut sim, &mut client);
    // What is thrown lands beyond the border of the column.
    face_east(&mut client, DVec3::new(31.5, f64::from(FLOOR) + 1.0, 8.5));
    let full = stack("coal", 64);
    let (to, mut seq) = (Slot::own(0), 0);
    let mut lying = BTreeMap::new();
    for tick in 1..=600 {
        for _ in 0..50 {
            act(
                &mut client,
                seq + 1,
                InventoryAction::Create {
                    to,
                    stack: Some(full),
                },
            );
            act(
                &mut client,
                seq + 2,
                InventoryAction::Drop {
                    from: to,
                    count: 64,
                },
            );
            seq += 2;
        }
        sim.tick();
        assert!(sim.dropped().len() <= MOST_THROWS + tick, "in tick {tick}");
        assert_eq!(sim.inventory(&client.name).unwrap().get(0), Some(full));
        client.read();
        for msg in client.items.drain(..) {
            if let ServerMsg::DroppedItems(items) = msg {
                for id in &items.gone {
                    lying.remove(id);
                }
                lying.extend(items.seen.iter().map(|item| (item.id, item.position)));
            }
        }
        for column in 0..2 {
            let here = |at: &&DVec3| BlockPos::containing(**at).column().x == column;
            let count = lying.values().filter(here).count();
            assert!(count <= MOST_IN_COLUMN, "{count} in {column}");
        }
    }
    assert_eq!(sim.dropped().len(), 2 * MOST_IN_COLUMN, "both are full");
}

#[test]
fn in_a_full_column_nothing_is_lost_that_a_player_has_and_blocks_still_drop() {
    let mut sim = world(TransportKind::Local, GameMode::Survival);
    let mut client = TestClient::join(&mut sim, 1);
    settle(&mut sim, &mut client);
    let name = client.name.clone();
    let coal = stack("coal", 64);
    let mut given = 0;
    for seq in 1..400 {
        // Does not fit any more once they cannot get rid of it.
        given += 64
            - sim
                .give(&name, coal)
                .map_or(0, |left| u64::from(left.count.get()));
        act(
            &mut client,
            seq,
            InventoryAction::Drop {
                from: Slot::own(0),
                count: 64,
            },
        );
        sim.tick();
        let mut sum = Sum::new();
        add_up(all_of(&sim.inventory(&name).unwrap()), &mut sum);
        add_up(sim.dropped().into_iter().map(Some), &mut sum);
        assert_eq!(sum.values().sum::<u64>(), given);
    }
    assert_eq!(sim.dropped().len(), MOST_IN_COLUMN);
    // Neither is what hangs on the pointer, with nowhere to go.
    act(
        &mut client,
        500,
        InventoryAction::Move {
            from: Slot::own(0),
            to: Slot::CURSOR,
            count: 64,
        },
    );
    sim.tick();
    assert_eq!(sim.give(&name, coal), None);
    act(&mut client, 501, InventoryAction::Close);
    sim.tick();
    assert_eq!(sim.inventory(&name).unwrap().cursor(), Some(coal));
    // What comes off at once, so that nothing is picked up again meanwhile.
    let pos = BlockPos::new(8, FLOOR + 1, 10);
    let bush = content().blocks.state("dead_bush").unwrap();
    sim.set_block(pos, bush);
    dig(&mut sim, &mut client, 502, pos, 0);
    assert_eq!(sim.count_dropped(stack("dead_bush", 1).item), 1);
    assert_eq!(sim.dropped().len(), MOST_IN_COLUMN);
}

/// While others keep the land loaded it lies there. If not, it is saved with who has left.
#[test]
fn who_leaves_with_full_hands_loses_nothing() {
    let coal = stack("coal", 40);
    for alone in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let mut sim = kept(folder.path(), GameMode::Survival);
        let mut client = TestClient::join(&mut sim, 1);
        settle(&mut sim, &mut client);
        let mut other = (!alone).then(|| TestClient::join(&mut sim, 1));
        if let Some(other) = &mut other {
            settle(&mut sim, other);
        }
        let name = client.name.clone();
        sim.give(&name, coal);
        let from = Slot::own(0);
        let to = Slot::CURSOR;
        act(
            &mut client,
            1,
            InventoryAction::Move {
                from,
                to,
                count: 40,
            },
        );
        sim.tick();
        while sim.give(&name, stack("stone", 64)).is_none() {}
        client.send(ClientMsg::Goodbye);
        sim.tick();
        assert_eq!(sim.players(), usize::from(!alone));
        let on_ground = if alone { vec![] } else { vec![coal] };
        assert_eq!(sim.dropped(), on_ground);
        sim.stop().unwrap();
        let mut sim = kept(folder.path(), GameMode::Survival);
        let mut again = TestClient::new(sim.connect());
        again.name.clone_from(&name);
        again.hello(1);
        settle(&mut sim, &mut again);
        let own = sim.inventory(&name).unwrap();
        assert_eq!(own.get(0), Some(stack("stone", 64)));
        assert_eq!(own.cursor(), alone.then_some(coal));
        assert_eq!(sim.dropped(), on_ground);
    }
}

/// What a pack that is gone has added cannot be drawn, picked up or used, but it can be kept.
#[test]
fn items_that_nothing_is_known_about_are_not_thrown_away() {
    let content = content();
    let strange = ItemStack::new(ItemId(60_000), 3).unwrap();
    let mut own = Inventory::default();
    let run = |own: &mut Inventory, action| {
        let mut reach = Reach { own, open: None };
        transact(&mut reach, &action, &content.items, false)
    };
    own.set_cursor(Some(strange));
    let from = Slot::CURSOR;
    assert!(run(&mut own, InventoryAction::Drop { from, count: 3 }).is_err());
    assert_eq!(run(&mut own, InventoryAction::Close), Ok(None));
    assert_eq!((own.cursor(), own.get(0)), (None, Some(strange)));
    // Without a slot for it, it stays where it is.
    own.set_cursor(Some(strange));
    while own.add(stack("stone", 64), &content.items).is_none() {}
    assert_eq!(run(&mut own, InventoryAction::Close), Ok(None));
    assert_eq!(own.cursor(), Some(strange));
}
