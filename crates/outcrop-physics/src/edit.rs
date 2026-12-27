//! What a player may do to blocks. The client predicts with these rules and the server judges by
//! them, so an edit is only refused for what the client could not know.

use glam::DVec3;
use outcrop_content::{BlockRegistry, Shape, StateProps};
use outcrop_types::{BlockPos, BlockState, Direction};

use crate::{Aabb, FULL, boxes_of};

/// How far from the eye a player can break blocks and place against them.
pub const REACH: f64 = 5.0;

/// Whether a player can point at the block. A look goes through air and fluids.
#[inline]
pub fn is_target(props: &StateProps) -> bool {
    !matches!(props.shape, Shape::None | Shape::Fluid)
}

/// Whether the block can be broken at all, however long that takes.
#[inline]
pub fn is_breakable(props: &StateProps) -> bool {
    is_target(props) && props.hardness.is_finite()
}

/// Where a block goes that is placed against the side `face` of the block at `against`: next to
/// it, or in its place if that block gives way. `None` if nothing can go there, or if there is
/// nothing to place it against. `get` says what is at a place, or `None` where nothing is loaded.
pub fn place_at(
    blocks: &BlockRegistry,
    get: impl Fn(BlockPos) -> Option<BlockState>,
    against: BlockPos,
    face: Direction,
) -> Option<BlockPos> {
    if !against.in_world() {
        return None;
    }
    let clicked = blocks.props(get(against)?);
    if !is_target(clicked) {
        return None;
    }
    if clicked.replaceable {
        return Some(against);
    }
    let pos = against.step(face);
    (pos.in_world() && blocks.props(get(pos)?).replaceable).then_some(pos)
}

/// Whether the block would be in the way of a body, whose box is `body`.
pub fn is_in_the_way(props: &StateProps, pos: BlockPos, body: &Aabb) -> bool {
    let corner = pos.min_corner();
    let mut parts = boxes_of(props).iter();
    parts.any(|part| part.translated(corner).overlaps(body))
}

/// The box around all of a block, counted from its lowest corner. A whole block if it stops
/// nobody.
pub fn outline_of(props: &StateProps) -> Aabb {
    let parts = boxes_of(props).iter().copied();
    let around = |a: Aabb, b: Aabb| Aabb::new(a.min.min(b.min), a.max.max(b.max));
    parts.reduce(around).unwrap_or(FULL[0])
}

/// The distance from a point to the nearest point of a block. Zero inside it.
pub fn distance_to(from: DVec3, pos: BlockPos) -> f64 {
    let corner = pos.min_corner();
    from.distance(from.clamp(corner, corner + 1.0))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use outcrop_content::Content;

    use super::*;
    use crate::Body;

    const HERE: BlockPos = BlockPos::new(0, 64, 0);

    #[test]
    fn a_block_goes_next_to_a_solid_one_and_in_place_of_what_gives_way() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let blocks = &content.blocks;
        let [stone, water] = ["stone", "water"].map(|name| blocks.state(name).unwrap());
        let up = HERE.step(Direction::Up);
        let place = |here, above: Option<BlockState>| {
            let get = |pos| if pos == HERE { Some(here) } else { above };
            place_at(blocks, get, HERE, Direction::Up)
        };
        assert_eq!(place(stone, Some(BlockState::AIR)), Some(up));
        assert_eq!(place(stone, Some(water)), Some(up));
        assert_eq!(place(stone, Some(stone)), None);
        assert_eq!(place(stone, None), None);
        // Nobody can point at these.
        assert_eq!(place(BlockState::AIR, Some(BlockState::AIR)), None);
        assert_eq!(place(water, Some(BlockState::AIR)), None);

        // The top and the bottom of the world.
        let all_stone = |_| Some(stone);
        for (y, face) in [
            (outcrop_types::MAX_Y - 1, Direction::Up),
            (outcrop_types::MIN_Y, Direction::Down),
            (i32::MAX, Direction::Up),
        ] {
            assert_eq!(
                place_at(blocks, all_stone, BlockPos::new(0, y, 0), face),
                None
            );
        }

        let props = |name| blocks.props(blocks.state(name).unwrap());
        assert!(is_breakable(props("stone")) && is_target(props("bedrock")));
        assert!(!is_breakable(props("bedrock")) && !is_breakable(props("water")));
        let standing = Body::PLAYER.bounds(DVec3::new(0.5, 65.0, 0.5));
        assert!(!is_in_the_way(props("stone"), HERE, &standing));
        assert!(is_in_the_way(props("stone"), up, &standing));
        assert!(!is_in_the_way(props("water"), up, &standing));
    }

    #[test]
    fn distances_are_to_the_nearest_point() {
        assert_eq!(distance_to(DVec3::new(0.5, 64.5, 0.5), HERE), 0.0);
        assert_eq!(distance_to(DVec3::new(0.5, 67.0, 0.5), HERE), 2.0);
        assert_eq!(distance_to(DVec3::new(-3.0, 69.0, 0.5), HERE), 5.0);
    }
}
