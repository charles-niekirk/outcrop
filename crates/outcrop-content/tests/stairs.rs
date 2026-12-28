//! How stairs join, against a simple version that only looks at which quarters are raised.

use std::path::Path;
use std::sync::Arc;

use outcrop_content::{BlockRegistry, Content, Corner, Property, Shape, StateProps};
use outcrop_types::{BlockPos, BlockState, Direction};

const HERE: BlockPos = BlockPos::new(0, 64, 0);
const SIDES: [(Direction, &str); 4] = [
    (Direction::North, "north"),
    (Direction::South, "south"),
    (Direction::West, "west"),
    (Direction::East, "east"),
];

fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).unwrap()
}

/// Whether the quarter at `x`, `z`, each 0 or 1, is higher than the half that stairs fill, or
/// lower if they are upside down.
fn is_raised(props: &StateProps, [x, z]: [u8; 2]) -> bool {
    let y = u8::from(!props.upper);
    props.octants() >> (x + 2 * z + 4 * y) & 1 == 1
}

/// The two quarters at a side, and those that touch them from the block next door.
fn along(side: Direction) -> [([u8; 2], [u8; 2]); 2] {
    let end = u8::from(side.is_positive());
    [0, 1].map(|i| match side {
        Direction::West | Direction::East => ([end, i], [1 - end, i]),
        _ => ([i, end], [i, 1 - end]),
    })
}

/// The first bend in which the stairs are as high as those that they turn to, all along the side
/// between them, and stay as they are where their own flight goes on.
fn simple(blocks: &BlockRegistry, stairs: BlockState, around: &[Option<BlockState>; 4]) -> Corner {
    let straight = *blocks.props(stairs);
    let beside = |side: Direction| {
        let i = SIDES.iter().position(|(other, _)| *other == side)?;
        let props = blocks.props(around[i]?);
        (props.shape == Shape::Stairs && props.upper == straight.upper).then_some(props)
    };
    let fits = |corner: Corner| {
        let bent = StateProps { corner, ..straight };
        let is_outer = matches!(corner, Corner::OuterLeft | Corner::OuterRight);
        let joint = if is_outer {
            straight.facing
        } else {
            straight.facing.opposite()
        };
        let meets = beside(joint).is_some_and(|other| {
            let touching = along(joint).into_iter();
            touching.fold(true, |all, (ours, theirs)| {
                all && is_raised(&bent, ours) == is_raised(other, theirs)
            })
        });
        let goes_on = SIDES.into_iter().filter(|&(side, _)| {
            side.axis() != joint.axis()
                && beside(side).is_some_and(|other| other.facing == straight.facing)
        });
        let mut kept = goes_on.flat_map(|(side, _)| along(side));
        meets && kept.all(|(ours, _)| is_raised(&bent, ours) == is_raised(&straight, ours))
    };
    let mut bends = Corner::ALL.into_iter().skip(1);
    bends.find(|corner| fits(*corner)).unwrap_or_default()
}

#[test]
fn stairs_join_as_the_simple_version_does_whatever_is_around_them() {
    let content = content();
    let blocks = &content.blocks;
    let named = |name: &str| blocks.state(name).unwrap();
    let stairs = |block: &str| {
        let ways = SIDES.into_iter().flat_map(|(_, facing)| {
            ["bottom", "top"].map(|half| format!("{block}[facing={facing},half={half}]"))
        });
        ways.map(|name| named(&name)).collect::<Vec<_>>()
    };
    // Made of something else, and in between what is as high but does not join.
    let mut others = stairs("cobble_stairs");
    others.push(named("stone"));
    let mut seen = [0; Corner::ALL.len()];
    for ours in stairs("planks_stairs") {
        for i in 0..others.len().pow(4) {
            let at = |place: u32| others[i / others.len().pow(place) % others.len()];
            let around = [0, 1, 2, 3].map(|place| Some(at(place)));
            let get = |pos: BlockPos| {
                let side = SIDES.iter().position(|(side, _)| HERE.step(*side) == pos);
                around[side.expect("only what is beside it matters")]
            };
            let joined = blocks.joined(ours, HERE, get).unwrap();
            let corner = simple(blocks, ours, &around);
            let props = blocks.props(joined);
            assert_eq!(props.corner, corner, "{}", blocks.name(ours));
            assert_eq!(blocks.alone(joined), ours);
            seen[corner as usize] += 1;

            // Once more, with others that are corners already, and from another one.
            if i % 7 == 0 {
                let bent = |state, by: usize| {
                    let corner = Corner::ALL[by % Corner::ALL.len()].name();
                    blocks
                        .with(state, Property::Corner, corner)
                        .unwrap_or(state)
                };
                let get = |pos| get(pos).map(|state| bent(state, i));
                assert_eq!(blocks.joined(bent(ours, i / 7), HERE, get), Some(joined));
            }
        }
    }
    assert!(seen.iter().all(|count| *count > 1000), "{seen:?}");
}

#[test]
fn nothing_is_said_about_stairs_next_to_what_is_not_known() {
    let content = content();
    let blocks = &content.blocks;
    let named = |name: &str| blocks.state(name).unwrap();
    let stairs = named("cobble_stairs");
    for (missing, _) in SIDES {
        let get = |pos| (pos != HERE.step(missing)).then_some(BlockState::AIR);
        assert_eq!(blocks.joined(stairs, HERE, get), None);
    }
    // Nothing else asks.
    for name in ["stone", "cobble_slab", "air", "torch"] {
        assert_eq!(
            blocks.joined(named(name), HERE, |_| None),
            Some(named(name))
        );
        assert_eq!(blocks.alone(named(name)), named(name));
    }
}

/// Seen from above, with the raised quarters as `#`.
#[test]
fn corners_raise_a_quarter_or_three() {
    let content = content();
    let blocks = &content.blocks;
    let draw = |props: &StateProps| {
        let row = |z| [0, 1].map(|x| if is_raised(props, [x, z]) { '#' } else { '.' });
        [row(0), row(1)].map(String::from_iter).join(" ")
    };
    let of = |facing: &str| {
        Corner::ALL.map(|corner| {
            let [lower, upper] = ["bottom", "top"].map(|half| {
                let corner = corner.name();
                let name = format!("cobble_stairs[facing={facing},half={half},corner={corner}]");
                blocks.props(blocks.state(&name).unwrap())
            });
            // Upside down they are the same from above, and the rest is a slab.
            assert_eq!(lower.octants().rotate_left(4), upper.octants());
            assert_eq!(lower.octants() & 0b1111, 0b1111);
            assert_eq!(draw(lower), draw(upper));
            draw(lower)
        })
    };
    // Straight, outer left and right, inner left and right.
    assert_eq!(of("north"), ["## ..", "#. ..", ".# ..", "## #.", "## .#"]);
    assert_eq!(of("east"), [".# .#", ".# ..", ".. .#", "## .#", ".# ##"]);
    assert_eq!(of("south"), [".. ##", ".. .#", ".. #.", ".# ##", "#. ##"]);
    assert_eq!(of("west"), ["#. #.", ".. #.", "#. ..", "#. ##", "## #."]);
}

/// Older worlds, and packs, name stairs without a corner.
#[test]
fn stairs_without_a_corner_are_straight() {
    let content = content();
    let blocks = &content.blocks;
    for block in ["planks_stairs", "cobble_stairs"] {
        let state = |rest: &str| blocks.state(&format!("{block}[facing=west,half=top{rest}]"));
        assert_eq!(state(""), state(",corner=straight"));
        assert!(state("").is_some() && state(",corner=round").is_none());
        let first = blocks.state(block).unwrap();
        assert_eq!(blocks.props(first).corner, Corner::Straight);
        assert_eq!(blocks.default_state(blocks.block_of(first)), first);
    }
}

/// A pack may have stairs that stay as they are. Others still join them.
#[test]
fn stairs_that_a_pack_gives_no_corners_stay_straight() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("data/blocks");
    std::fs::create_dir_all(&folder).unwrap();
    let pack = r#"{
        "old": (shape: Stairs, properties: [Facing, Half]),
        "new": (shape: Stairs, properties: [Corner, Facing]),
    }"#;
    std::fs::write(folder.join("test.ron"), pack).unwrap();
    let content = Content::load(&[dir.path().to_path_buf()]).unwrap();
    let blocks = &content.blocks;
    let named = |name: &str| blocks.state(name).unwrap();
    let ahead = |state| {
        move |pos| {
            Some(if pos == HERE.step(Direction::North) {
                state
            } else {
                BlockState::AIR
            })
        }
    };
    let (old, new) = (named("old[facing=west]"), named("new[facing=west]"));
    let north = named("old[facing=north]");
    assert_eq!(blocks.joined(north, HERE, ahead(new)), Some(north));
    assert_eq!(
        blocks.joined(named("new"), HERE, ahead(old)),
        Some(named("new[corner=outer_left]"))
    );
}
