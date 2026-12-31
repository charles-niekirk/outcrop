//! What a player may do to blocks. The client predicts with these rules and the server judges by
//! them, so an edit is only refused for what the client could not know.

use glam::DVec3;
use outcrop_content::{BlockRegistry, Footing, Shape, StateProps};
use outcrop_types::{BlockPos, BlockState, Direction};

use crate::{Aabb, Body, CollisionWorld, EYE_HEIGHT, FULL, boxes_of, is_supported};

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

/// The state that a block has once it is at `pos`, whatever corner of stairs `state` says it is.
/// Where not all around it is loaded, stairs are straight until it is.
pub fn placed_state(
    blocks: &BlockRegistry,
    get: impl Fn(BlockPos) -> Option<BlockState>,
    pos: BlockPos,
    state: BlockState,
) -> BlockState {
    (blocks.joined(state, pos, get)).unwrap_or_else(|| blocks.alone(state))
}

/// The stairs next to `pos`, as they join now that the block there is another one. Some may be as
/// they were. All others that change by an edit do so later, by themselves.
pub fn joined_around(
    blocks: &BlockRegistry,
    get: impl Fn(BlockPos) -> Option<BlockState>,
    pos: BlockPos,
) -> [Option<(BlockPos, BlockState)>; 6] {
    Direction::ALL.map(|side| {
        let pos = pos.step(side);
        let there = get(pos).filter(|there| blocks.props(*there).shape == Shape::Stairs)?;
        Some((pos, blocks.joined(there, pos, &get)?))
    })
}

/// Whether the block would be in the way of a body, whose box is `body`.
pub fn is_in_the_way(props: &StateProps, pos: BlockPos, body: &Aabb) -> bool {
    let corner = pos.min_corner();
    let mut parts = boxes_of(props).iter();
    parts.any(|part| part.translated(corner).overlaps(body))
}

/// A torch on the floor.
const TORCH: [Aabb; 1] = [sixteenths([6, 0, 6], [10, 12, 10])];
/// Torches on the walls in the north, south, west and east, from the foot at the wall to the head
/// that leans away from it.
const WALL_TORCHES: [[Aabb; 1]; 4] = [
    [sixteenths([6, 3, 0], [10, 15, 7])],
    [sixteenths([6, 3, 9], [10, 15, 16])],
    [sixteenths([0, 3, 6], [7, 15, 10])],
    [sixteenths([9, 3, 6], [16, 15, 10])],
];
/// As wide as its planes, and as high as most of what is painted on them.
const PLANT: [Aabb; 1] = [sixteenths([2, 0, 2], [14, 13, 14])];

const fn sixteenths(min: [u8; 3], max: [u8; 3]) -> Aabb {
    let [a, b, c] = min;
    let [d, e, f] = max;
    Aabb::new(
        DVec3::new(a as f64 / 16.0, b as f64 / 16.0, c as f64 / 16.0),
        DVec3::new(d as f64 / 16.0, e as f64 / 16.0, f as f64 / 16.0),
    )
}

/// What a look at the block hits, counted from its lowest corner: its boxes, and for what stops
/// nobody a box around what is drawn. A whole block for anything else.
pub fn looks_of(props: &StateProps) -> &'static [Aabb] {
    match props.shape {
        Shape::Torch => match props.facing {
            Direction::North => &WALL_TORCHES[0],
            Direction::South => &WALL_TORCHES[1],
            Direction::West => &WALL_TORCHES[2],
            Direction::East => &WALL_TORCHES[3],
            Direction::Down | Direction::Up => &TORCH,
        },
        Shape::Cross => &PLANT,
        _ if boxes_of(props).is_empty() => &FULL,
        _ => boxes_of(props),
    }
}

/// The box around all of [`looks_of`].
pub fn outline_of(props: &StateProps) -> Aabb {
    let parts = looks_of(props).iter().copied();
    let around = |a: Aabb, b: Aabb| Aabb::new(a.min.min(b.min), a.max.max(b.max));
    parts.reduce(around).unwrap_or(FULL[0])
}

/// What slows somebody who digs while their feet are here. Worked out the same way on both
/// sides, rather than taken from what the client says about itself.
pub fn footing(world: &impl CollisionWorld, feet: DVec3) -> Footing {
    let eye = BlockPos::containing(feet + DVec3::Y * EYE_HEIGHT);
    Footing {
        submerged: world.cell(eye).fluid,
        airborne: !is_supported(world, &Body::PLAYER.bounds(feet), 0.05),
    }
}

/// Where a ray from `origin` first meets a box: how far that is, in lengths of `dir`, and the side
/// it comes in through. Inside the box that is at once, through the side that most faces back
/// along the ray.
pub fn enter(part: &Aabb, origin: DVec3, dir: DVec3) -> Option<(f64, Direction)> {
    let back = |axis: usize| {
        let sides = [
            [Direction::West, Direction::East],
            [Direction::Down, Direction::Up],
            [Direction::North, Direction::South],
        ];
        sides[axis][usize::from(dir[axis] < 0.0)]
    };
    let (mut near, mut far, mut through) = (f64::NEG_INFINITY, f64::INFINITY, 0);
    for axis in 0..3 {
        let (low, high) = (part.min[axis] - origin[axis], part.max[axis] - origin[axis]);
        if dir[axis] == 0.0 {
            if low > 0.0 || high < 0.0 {
                return None;
            }
            continue;
        }
        let (a, b) = (low / dir[axis], high / dir[axis]);
        if a.min(b) > near {
            (near, through) = (a.min(b), axis);
        }
        far = far.min(a.max(b));
    }
    if near > far || far < 0.0 {
        return None;
    }
    if near >= 0.0 {
        return Some((near, back(through)));
    }
    let main = (0..3).max_by(|&a, &b| dir[a].abs().total_cmp(&dir[b].abs()));
    Some((0.0, back(main?)))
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
    fn whose_eyes_are_in_water_or_whose_feet_are_on_nothing_is_slowed() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let blocks = &content.blocks;
        let [stone, slab, water] =
            ["stone", "cobble_slab", "water"].map(|name| blocks.state(name).unwrap());
        // A floor, and `what` at this height above it.
        let at = |what: BlockState, height: i32, feet: f64| {
            let world = crate::Voxels::new(blocks, |pos: BlockPos| {
                Some(match pos.y - HERE.y {
                    0 => stone,
                    above if above == height => what,
                    _ => BlockState::AIR,
                })
            });
            let found = footing(&world, DVec3::new(0.5, f64::from(HERE.y) + feet, 0.5));
            (found.submerged, found.airborne)
        };
        let air = BlockState::AIR;
        assert_eq!(at(air, 1, 1.0), (false, false));
        assert_eq!(at(air, 1, 1.5), (false, true));
        // On a slab.
        assert_eq!(at(slab, 1, 1.5), (false, false));
        // Water about the feet does not slow, about the eyes it does.
        assert_eq!(at(water, 1, 1.0), (false, false));
        assert_eq!(at(water, 2, 1.0), (true, false));
        assert_eq!(at(water, 2, 1.25), (true, true));
    }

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
    fn stairs_are_in_the_way_only_where_they_rise() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        // Above the lower half, over each edge of the block in turn.
        for (side, x, z) in [
            ("north", 0.5, 0.0),
            ("south", 0.5, 1.0),
            ("west", 0.0, 0.5),
            ("east", 1.0, 0.5),
        ] {
            let body = Body::PLAYER.bounds(DVec3::new(x, 64.5, z));
            for facing in ["north", "south", "west", "east"] {
                // Towards the side between, the step reaches under half of the body.
                let opposite = ["north south", "south north", "west east", "east west"]
                    .contains(&format!("{side} {facing}").as_str());
                let name = format!("cobble_stairs[facing={facing},half=bottom]");
                let props = content.blocks.props(content.blocks.state(&name).unwrap());
                assert_eq!(
                    is_in_the_way(props, HERE, &body),
                    !opposite,
                    "{name}, {side}"
                );
                assert_eq!(outline_of(props), FULL[0]);
                let upper = name.replace("bottom", "top");
                let props = content.blocks.props(content.blocks.state(&upper).unwrap());
                assert!(is_in_the_way(props, HERE, &body), "{upper}");
            }
        }
    }

    proptest::proptest! {
        /// Against small steps along the ray.
        #[test]
        fn a_ray_enters_a_box_where_small_steps_do(
            origin in proptest::array::uniform3(-2.0..3.0_f64),
            dir in proptest::array::uniform3(-1.0..1.0_f64),
            shape in 0..3_usize,
        ) {
            let part = [&TORCH[0], &WALL_TORCHES[3][0], &PLANT[0]][shape];
            let (origin, dir) = (DVec3::from(origin), DVec3::from(dir));
            proptest::prop_assume!(dir.length() > 0.1);
            let dir = dir.normalize();
            let margin = |t: f64| {
                let at = origin + dir * t;
                (at - part.min).min(part.max - at).min_element()
            };
            let first = (0..8000).map(|i| f64::from(i) * 0.001).find(|t| margin(*t) >= 0.0);
            match (enter(part, origin, dir), first) {
                (Some((t, side)), Some(first)) => {
                    proptest::prop_assert!((first - t).abs() <= 0.0011, "{first} {t}");
                    if t > 0.0 {
                        // It lies on the side that it names.
                        let axis = side.axis() as usize;
                        let ends = if side.is_positive() { part.max } else { part.min };
                        proptest::prop_assert!((origin + dir * t - ends)[axis].abs() < 1e-9);
                        proptest::prop_assert!(side.is_positive() == (dir[axis] < 0.0));
                    }
                }
                // Steps can miss a corner that is cut off by less than one.
                (Some((t, _)), None) => proptest::prop_assert!(margin(t + 0.001) < 0.0),
                (None, Some(first)) => proptest::prop_assert!(false, "missed at {first}"),
                (None, None) => {}
            }
        }
    }

    #[test]
    fn distances_are_to_the_nearest_point() {
        assert_eq!(distance_to(DVec3::new(0.5, 64.5, 0.5), HERE), 0.0);
        assert_eq!(distance_to(DVec3::new(0.5, 67.0, 0.5), HERE), 2.0);
        assert_eq!(distance_to(DVec3::new(-3.0, 69.0, 0.5), HERE), 5.0);
    }
}
