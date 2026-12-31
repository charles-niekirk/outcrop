//! Every message must survive encoding, or the serialized transport and real networking break.

use std::sync::Arc;

use glam::DVec3;
use outcrop_protocol::{
    ClientMsg, ContainerId, Crack, DroppedItem, DroppedItems, InventoryAction, InventorySlots,
    MoveInput, PROTOCOL_VERSION, PlayerItems, ServerMsg, Slot, SlotRule, Vitals,
};
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, Direction, EntityId, GameMode, ItemId, ItemStack, PlayerId,
    SectionPos, WorldTime,
};
use outcrop_world::{Column, Light, LightSection};
use serde::{Serialize, de::DeserializeOwned};

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(msg: T) {
    let bytes = postcard::to_stdvec(&msg).unwrap();
    assert_eq!(postcard::from_bytes::<T>(&bytes).unwrap(), msg);
}

fn sample_column() -> Column {
    let mut column = Column::empty(ColumnPos::new(-3, 9));
    let origin = column.pos.section(6).origin();
    for i in 0..32 {
        column.set(
            BlockPos::new(origin.x + i, origin.y + i, origin.z),
            BlockState(i as u16),
        );
    }
    column.heights_mut()[5] = 99;
    column
}

#[test]
fn client_messages() {
    round_trip(ClientMsg::Hello {
        protocol: PROTOCOL_VERSION,
        name: "tester".into(),
        view_distance: 16,
    });
    round_trip(ClientMsg::Move(MoveInput {
        seq: 9,
        position: DVec3::new(1.0e6, 70.5, -3.25),
        velocity: glam::Vec3::new(0.0, -3.0, 1.0),
        yaw: 1.5,
        pitch: -0.5,
        on_ground: true,
        sneaking: false,
        flying: false,
    }));
    round_trip(ClientMsg::PlaceBlock {
        seq: 1,
        against: BlockPos::new(-1, 64, 3),
        face: Direction::Up,
        state: BlockState(300),
    });
    round_trip(ClientMsg::Goodbye);
    round_trip(ClientMsg::SetTime(WorldTime(18_000)));
    round_trip(ClientMsg::HeldSlot(8));
    round_trip(ClientMsg::Dig(Some(BlockPos::new(1, -2, 3))));
    round_trip(ClientMsg::Dig(None));
    round_trip(ClientMsg::Eat { seq: 3 });
    round_trip(ClientMsg::Respawn);
    round_trip(ClientMsg::Ready);
    let (from, to) = (Slot::own(3), Slot::CURSOR);
    for action in [
        InventoryAction::Move { from, to, count: 9 },
        InventoryAction::Split { from, to },
        InventoryAction::Swap { a: from, b: to },
        InventoryAction::QuickMove { from },
        InventoryAction::Drop { from, count: 1 },
        InventoryAction::Collect { to },
        InventoryAction::Spread {
            from: to,
            to: vec![from, Slot::new(ContainerId(7), 26)],
            one_each: true,
        },
        InventoryAction::Create {
            to,
            stack: ItemStack::new(ItemId(12), 64),
        },
        InventoryAction::Close,
    ] {
        round_trip(ClientMsg::InventoryAction { seq: 77, action });
    }
}

#[test]
fn server_messages() {
    round_trip(ServerMsg::Welcome {
        protocol: PROTOCOL_VERSION,
        player: PlayerId(1),
        position: DVec3::new(0.5, 80.0, 0.5),
        yaw: 0.0,
        pitch: 0.0,
        time: WorldTime(6_000),
        game_mode: GameMode::Creative,
    });
    round_trip(ServerMsg::ColumnLoaded(Arc::new(sample_column())));
    round_trip(ServerMsg::BlocksChanged {
        section: SectionPos::new(1, 2, -3),
        blocks: vec![(BlockPos::new(4, 5, 6).local(), BlockState(7))],
    });
    round_trip(ServerMsg::LightChanged {
        section: SectionPos::new(1, 2, -3),
        light: Arc::new(LightSection::uniform(Light::new(3, 12))),
    });
    round_trip(ServerMsg::EditResult {
        seq: 4,
        accepted: false,
    });
    round_trip(ServerMsg::SetFlying(true));
    round_trip(ServerMsg::Time(WorldTime(42)));
    round_trip(ServerMsg::TimeSet(WorldTime(u64::MAX)));
    round_trip(ServerMsg::HeldSlot(4));
    let pos = BlockPos::new(-7, 80, 7);
    round_trip(ServerMsg::Cracks(vec![Crack { pos, stage: 9 }]));
    round_trip(ServerMsg::Vitals(Vitals {
        health: 7,
        food: 20,
        air: 3,
        burning: true,
    }));
    round_trip(ServerMsg::Teleported {
        position: DVec3::new(0.5, 80.0, -0.5),
        yaw: 1.0,
        pitch: -1.0,
    });
    round_trip(ServerMsg::Knockback(glam::Vec3::new(6.0, 5.0, 0.0)));
    let mut own = PlayerItems::default();
    own.main[26] = ItemStack::new(ItemId(3), 12);
    own.cursor = ItemStack::new(ItemId(9), 1);
    round_trip(ServerMsg::InventorySlots(Box::new(InventorySlots {
        revision: 5,
        answered: 1_000,
        own,
        open: Some((ContainerId(4), vec![None, ItemStack::new(ItemId(1), 64)])),
    })));
    round_trip(ServerMsg::ContainerOpened {
        container: ContainerId(1),
        rules: vec![SlotRule::Any, SlotRule::Fuel, SlotRule::Output],
    });
    round_trip(ServerMsg::ContainerClosed(ContainerId(1)));
    round_trip(ServerMsg::DroppedItems(Arc::new(DroppedItems {
        seen: vec![DroppedItem {
            id: EntityId(9),
            stack: ItemStack::new(ItemId(3), 12).unwrap(),
            position: DVec3::new(0.5, 80.0, 0.5),
        }],
        gone: vec![EntityId(u64::MAX)],
    })));
}

#[test]
fn damaged_bytes_are_an_error_not_a_panic() {
    let bytes = postcard::to_stdvec(&ServerMsg::ColumnLoaded(Arc::new(sample_column()))).unwrap();
    // Cut the message short, and flip bytes throughout it.
    for len in (0..bytes.len()).step_by(997) {
        assert!(postcard::from_bytes::<ServerMsg>(&bytes[..len]).is_err());
    }
    for i in (0..bytes.len()).step_by(997) {
        let mut damaged = bytes.clone();
        damaged[i] ^= 0xFF;
        if let Ok(ServerMsg::ColumnLoaded(column)) = postcard::from_bytes(&damaged) {
            // Whatever decoded must still be safe to read everywhere.
            let origin = column.pos.section(6).origin();
            let _ = column.get(origin);
            let _ = column.height(origin.x, origin.z);
        }
    }
}
