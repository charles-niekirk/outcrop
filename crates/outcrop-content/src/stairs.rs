//! Stairs that meet at a right angle join in a corner.
//!
//! [`corner`] is the only place that knows how. The server decides by it, and the client guesses
//! by it what the server will decide.

use outcrop_types::{BlockPos, BlockState, Direction};

use crate::block::{BlockRegistry, Property, Shape, StateProps};

/// Whether stairs go straight on, or which way they bend. Left and right are those of somebody
/// who walks up them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Corner {
    #[default]
    Straight,
    /// Of the raised side, only the quarter on the left is there.
    OuterLeft,
    OuterRight,
    /// The left side is raised as well.
    InnerLeft,
    InnerRight,
}

impl Corner {
    /// In the order of the values of [`Property::Corner`].
    pub const ALL: [Self; 5] = [
        Self::Straight,
        Self::OuterLeft,
        Self::OuterRight,
        Self::InnerLeft,
        Self::InnerRight,
    ];

    /// How it is written in a state such as `cobble_stairs[facing=north,half=bottom,corner=straight]`.
    pub const fn name(self) -> &'static str {
        Property::Corner.values()[self as usize]
    }

    /// The side that stairs which rise towards `facing` turn to.
    pub const fn side(self, facing: Direction) -> Option<Direction> {
        match self {
            Self::Straight => None,
            Self::OuterLeft | Self::InnerLeft => Some(left_of(facing)),
            Self::OuterRight | Self::InnerRight => Some(left_of(facing).opposite()),
        }
    }
}

/// The side on the left of somebody who looks to `facing`.
const fn left_of(facing: Direction) -> Direction {
    match facing {
        Direction::North => Direction::West,
        Direction::West => Direction::South,
        Direction::South => Direction::East,
        Direction::East => Direction::North,
        up_or_down => up_or_down,
    }
}

/// How stairs join those around them, which `beside` gives by side.
///
/// Stairs join others of the same half, whatever those are made of. Ahead of them, on the side
/// that they rise to, others that are turned by 90° make an outer corner, and behind them an inner
/// one. The way those others rise is the side that the corner turns to. Ahead comes first.
///
/// A flight that goes on is not bent by one that only runs into it: a corner that would cut off
/// the raised side in front of the next stairs of the same flight, or raise what is low there, is
/// none.
///
/// Only the way the others rise and their half count, and never what corner they are. So when
/// one bends, no other has to follow.
fn corner<'a>(stairs: &StateProps, beside: impl Fn(Direction) -> &'a StateProps) -> Corner {
    let facing = stairs.facing;
    let left = left_of(facing);
    let rises = |side: Direction| {
        let other = beside(side);
        (other.shape == Shape::Stairs && other.upper == stairs.upper).then_some(other.facing)
    };
    // Whether the flight goes on on that side.
    let goes_on = |side| rises(side) == Some(facing);
    let turned = |side| rises(side).filter(|way| way.axis() != facing.axis());
    // An outer corner is low on the side that it turns away from, and an inner one is high on the
    // side that it turns to.
    if let Some(to) = turned(facing).filter(|to| !goes_on(to.opposite())) {
        return if to == left {
            Corner::OuterLeft
        } else {
            Corner::OuterRight
        };
    }
    match turned(facing.opposite()).filter(|to| !goes_on(*to)) {
        Some(to) if to == left => Corner::InnerLeft,
        Some(_) => Corner::InnerRight,
        None => Corner::Straight,
    }
}

impl BlockRegistry {
    /// The state that a block at `pos` takes on by what is around it: stairs join others in a
    /// corner, and anything else stays as it is. `get` says what is at a place. `None` if it does
    /// not know one that matters.
    pub fn joined(
        &self,
        state: BlockState,
        pos: BlockPos,
        get: impl Fn(BlockPos) -> Option<BlockState>,
    ) -> Option<BlockState> {
        let stairs = self.props(state);
        if stairs.shape != Shape::Stairs {
            return Some(state);
        }
        const SIDES: [Direction; 4] = [
            Direction::North,
            Direction::South,
            Direction::West,
            Direction::East,
        ];
        // By the index of the side. Nobody asks for those above and below.
        let mut around = [stairs; 6];
        for side in SIDES {
            around[side.index()] = self.props(get(pos.step(side))?);
        }
        let corner = corner(stairs, |side| around[side.index()]);
        if corner == stairs.corner {
            return Some(state);
        }
        // Stairs that a pack gives no corners stay straight.
        Some((self.with(state, Property::Corner, corner.name())).unwrap_or(state))
    }

    /// The same block without what it takes on by its surroundings, for where these are not known.
    pub fn alone(&self, state: BlockState) -> BlockState {
        let straight = Corner::Straight.name();
        (self.with(state, Property::Corner, straight)).unwrap_or(state)
    }
}
