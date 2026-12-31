//! Containers that players look into together.

use bevy_ecs::prelude::*;
use outcrop_protocol::ContainerId;
use rustc_hash::FxHashMap;

use super::Container;

/// A container of the world, whoever looks into it. Never used again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContainerKey(u64);

/// All containers that players can open now.
#[derive(Resource, Default)]
pub(crate) struct Containers {
    all: FxHashMap<ContainerKey, Box<dyn Container>>,
    last: u64,
}

impl Containers {
    pub fn add(&mut self, container: Box<dyn Container>) -> ContainerKey {
        self.last += 1;
        let key = ContainerKey(self.last);
        self.all.insert(key, container);
        key
    }

    /// Takes a container away, with all that is in it. Whoever looks into it sees it close.
    pub fn remove(&mut self, key: ContainerKey) -> Option<Box<dyn Container>> {
        self.all.remove(&key)
    }

    pub fn get(&self, key: ContainerKey) -> Option<&dyn Container> {
        self.all.get(&key).map(|container| &**container)
    }

    pub fn get_mut(&mut self, key: ContainerKey) -> Option<&mut (dyn Container + 'static)> {
        self.all.get_mut(&key).map(|container| &mut **container)
    }
}

/// What a player looks into.
#[derive(Component, Default)]
pub(crate) struct Viewing {
    open: Option<(ContainerId, ContainerKey)>,
    /// The number that was given last.
    last: u8,
    /// What the client has heard of.
    told: Option<ContainerId>,
}

impl Viewing {
    /// Opens a container for the player, in place of any other.
    pub fn open(&mut self, key: ContainerKey) -> ContainerId {
        // All numbers in turn but the two that mean something else.
        self.last = self.last % (ContainerId::CURSOR.0 - 1) + 1;
        let id = ContainerId(self.last);
        self.open = Some((id, key));
        id
    }

    pub fn close(&mut self) {
        self.open = None;
    }

    pub fn opened(&self) -> Option<(ContainerId, ContainerKey)> {
        self.open
    }

    /// The container that the client believes to be open, and has yet to hear the truth of.
    pub fn told(&mut self) -> &mut Option<ContainerId> {
        &mut self.told
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_containers_go_round_without_those_of_the_player() {
        let mut viewing = Viewing::default();
        let mut seen = [0; 256];
        for i in 0..2 * 254 {
            seen[usize::from(viewing.open(ContainerKey(i)).0)] += 1;
        }
        assert_eq!((seen[0], seen[255]), (0, 0));
        assert!(seen[1..255].iter().all(|&count| count == 2));
    }
}
