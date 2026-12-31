//! Players and their items: what they ask for, and what they are told.

use bevy_ecs::prelude::*;
use outcrop_content::ItemRegistry;
use outcrop_protocol::{ClientMsg, InventoryAction, InventorySlots, PlayerItems, ServerMsg};
use outcrop_types::ItemStack;

use super::{Container, Containers, Inventory, Reach, Viewing, transact};
use crate::chunks::Chunks;
use crate::session::{Client, Pose};

/// What a player has, and what their client believes that to be.
#[derive(Component)]
pub(crate) struct Carrier {
    pub inventory: Inventory,
    /// The number of the last action or edit that used items, or tried to.
    answered: u32,
    /// The client has to hear what is in the slots.
    owed: bool,
    revision: u32,
    /// What was in them when it became so.
    own: PlayerItems,
    open: Vec<Option<ItemStack>>,
}

impl Carrier {
    /// With what was saved. What hung on the pointer goes back to the slots, if there is room.
    pub fn new(mut inventory: Inventory, items: &ItemRegistry) -> Self {
        if let Some(stack) = inventory.cursor() {
            let left = inventory.add(stack, items);
            inventory.set_cursor(left);
        }
        Self {
            inventory,
            answered: 0,
            owed: true,
            revision: 0,
            own: PlayerItems::default(),
            open: Vec::new(),
        }
    }

    /// Something that the client has done with its items is decided, one way or the other.
    pub fn answer(&mut self, seq: u32) {
        self.answered = seq;
        self.owed = true;
    }
}

/// A player who does something with their items.
pub(crate) struct Hands<'a> {
    pub carrier: &'a mut Carrier,
    pub viewing: &'a mut Viewing,
    pub pose: &'a Pose,
    pub creative: bool,
}

impl Hands<'_> {
    /// Does what the player asks, if it is possible.
    pub fn apply(
        &mut self,
        msg: &ClientMsg,
        containers: &mut Containers,
        chunks: &mut Chunks,
        items: &ItemRegistry,
    ) {
        match msg {
            ClientMsg::HeldSlot(slot) => {
                self.carrier.inventory.hold(*slot);
            }
            ClientMsg::InventoryAction { seq, action } => {
                self.carrier.answer(*seq);
                if matches!(action, InventoryAction::Close) {
                    self.close(chunks, items);
                    return;
                }
                // Otherwise it would be gone.
                if matches!(action, InventoryAction::Drop { .. }) && !chunks.has_ground(self.pose) {
                    return;
                }
                let open = self.viewing.opened();
                let mut reach = Reach {
                    own: &mut self.carrier.inventory,
                    open: open.and_then(|(id, key)| {
                        Some((id, containers.get_mut(key)? as &mut dyn Container))
                    }),
                };
                let done = transact(&mut reach, action, items, self.creative);
                if let Ok(Some(thrown)) = done {
                    chunks.throw(thrown, self.pose);
                }
            }
            _ => {}
        }
    }

    /// Leaves whatever is open. What hangs on the pointer goes back to the slots, or to the ground
    /// if there is no room. If there is no ground either it stays, and is saved like that.
    pub fn close(&mut self, chunks: &mut Chunks, items: &ItemRegistry) {
        self.viewing.close();
        let own = &mut self.carrier.inventory;
        if let Some(stack) = own.cursor() {
            own.set_cursor(None);
            let left = own.add(stack, items);
            own.set_cursor(left.and_then(|left| chunks.throw(left, self.pose)));
        }
    }
}

/// Tells everyone what they have, if that is not what they were told last.
pub(crate) fn send(
    mut players: Query<(&mut Client, &mut Carrier, &mut Viewing)>,
    containers: Res<Containers>,
) {
    for (mut client, mut carrier, mut viewing) in &mut players {
        let mut open = viewing.opened();
        let container = open.and_then(|(_, key)| containers.get(key));
        if container.is_none() && open.is_some() {
            // It is gone.
            viewing.close();
            open = None;
        }
        let id = open.map(|(id, _)| id);
        let told = viewing.told();
        if *told != id {
            let msg = match (id, container, *told) {
                (Some(container_id), Some(container), _) => ServerMsg::ContainerOpened {
                    container: container_id,
                    rules: (0..container.len())
                        .map(|slot| container.rule(slot))
                        .collect(),
                },
                (_, _, Some(told)) => ServerMsg::ContainerClosed(told),
                _ => continue,
            };
            if client.send(msg).is_err() {
                // Once there is room.
                continue;
            }
            *told = id;
            carrier.owed = true;
        }

        let Carrier {
            inventory,
            answered,
            owed,
            revision,
            own,
            open,
        } = &mut *carrier;
        if own != inventory.items() {
            *own = *inventory.items();
            *owed = true;
        }
        let slots = container.map_or(0, Container::len);
        let now = (0..slots).map(|slot| container.and_then(|container| container.get(slot)));
        if !now.clone().eq(open.iter().copied()) {
            open.clear();
            open.extend(now);
            *owed = true;
        }
        if *owed {
            let msg = InventorySlots {
                revision: revision.wrapping_add(1),
                answered: *answered,
                own: *own,
                open: id.map(|id| (id, open.clone())),
            };
            if client
                .send(ServerMsg::InventorySlots(Box::new(msg)))
                .is_ok()
            {
                *revision = revision.wrapping_add(1);
                *owed = false;
            }
        }
    }
}
