use std::ops::Range;

use glam::{DVec3, Vec3};
use outcrop_mesh::FaceLinks;
use outcrop_types::{
    BlockPos, ColumnPos, Direction, MIN_SECTION_Y, SECTION_SIZE, SECTIONS_PER_COLUMN, SectionPos,
};
use rustc_hash::FxHashMap;

use crate::Frustum;

/// The order in which a section's quads lie in the buffer. An eye outside the section sees one
/// direction of each axis, and here most of those triples are neighbours, so that one draw
/// covers them.
pub(super) const ORDER: [Direction; 6] = [
    Direction::Down,
    Direction::West,
    Direction::North,
    Direction::Up,
    Direction::East,
    Direction::South,
];

/// Quads that face away are drawn all the same if there are no more than this between two ranges
/// that are visible. On an M4 Pro another draw takes the CPU some 65 ns and a hidden quad the GPU
/// some 2 ns. That is even at 32, but the CPU has less time to spare.
const BRIDGE: u32 = 64;

/// The directions, as bits of [`ORDER`], whose faces in `section` can be seen from `eye`.
/// Never leaves out one that can.
#[inline]
pub(super) fn facing(eye: DVec3, section: SectionPos) -> u8 {
    let min = section.origin().min_corner();
    let max = min + DVec3::splat(f64::from(SECTION_SIZE));
    // Faces along +X lie between `min.x + 1` and `max.x`, and are seen from a greater x.
    let flags = [
        eye.y < max.y,
        eye.x < max.x,
        eye.z < max.z,
        eye.y > min.y,
        eye.x > min.x,
        eye.z > min.z,
    ];
    flags
        .iter()
        .enumerate()
        .map(|(i, &seen)| u8::from(seen) << i)
        .sum()
}

/// The ranges of quads to draw for the directions in `facing`. `ends` holds where each direction
/// of [`ORDER`] ends, and the first starts at `start`.
#[inline]
pub(super) fn runs(start: u32, ends: &[u32; 6], facing: u8, mut draw: impl FnMut(Range<u32>)) {
    let mut run = start..start;
    let mut from = start;
    for (i, &to) in ends.iter().enumerate() {
        if facing >> i & 1 == 1 && to > from {
            if run.is_empty() {
                run = from..to;
            } else if from - run.end <= BRIDGE {
                run.end = to;
            } else {
                draw(std::mem::replace(&mut run, from..to));
            }
        }
        from = to;
    }
    if !run.is_empty() {
        draw(run);
    }
}

/// Fills `order` with the sections that `frustum` sees and `keep` keeps, nearest first. The lower
/// half of each entry is an index into `sections`.
pub(super) fn visible(
    sections: &[SectionPos],
    eye: DVec3,
    frustum: &Frustum,
    mut keep: impl FnMut(SectionPos) -> bool,
    order: &mut Vec<u64>,
) {
    const HALF: DVec3 = DVec3::splat(SECTION_SIZE as f64 / 2.0);
    order.clear();
    for (i, &section) in sections.iter().enumerate() {
        if frustum.sees_section(section) && keep(section) {
            let middle = section.origin().min_corner() + HALF;
            // The bits of positive floats sort like the numbers.
            let distance = (middle - eye).length_squared() as f32;
            order.push(u64::from(distance.to_bits()) << 32 | i as u64);
        }
    }
    order.sort_unstable();
}

/// The lowest and highest section on each axis, or `None` of none.
pub(super) fn bounds(sections: &[SectionPos]) -> Option<[SectionPos; 2]> {
    let first = *sections.first()?;
    Some(sections.iter().fold([first; 2], |[min, max], s| {
        [
            SectionPos::new(min.x.min(s.x), min.y.min(s.y), min.z.min(s.z)),
            SectionPos::new(max.x.max(s.x), max.y.max(s.y), max.z.max(s.z)),
        ]
    }))
}

/// A walk that leaves out at most one in this many of the sections in view is not worth its time.
const LITTLE: usize = 20;
/// The frames without a walk after such a one, while the eye stays in its section.
pub(super) const REST: u32 = 30;

/// Says in which frames to walk: not in all of them while there is little to find. A frame without
/// a walk draws all that is in view, so this never takes anything from the picture. It counts
/// frames, not time, so that the same flight draws the same.
#[derive(Debug, Default)]
pub(super) struct Rest {
    frames: u32,
    /// Set while the last walk found little: the section the eye was in, and what it left out.
    little: Option<(SectionPos, usize)>,
}

impl Rest {
    /// Whether to walk in this frame.
    pub fn is_over(&mut self, eye: SectionPos) -> bool {
        match self.little {
            Some((at, _)) if at == eye && self.frames > 0 => {
                self.frames -= 1;
                false
            }
            _ => true,
        }
    }

    /// Takes note of a walk that left out `culled` of the `in_view` sections.
    pub fn walked(&mut self, eye: SectionPos, culled: usize, in_view: usize) {
        self.little = (culled * LITTLE <= in_view).then_some((eye, culled));
        self.frames = REST;
    }

    /// While the last walk found little: what it left out.
    pub fn found_little(&self) -> Option<usize> {
        self.little.map(|(_, culled)| culled)
    }
}

/// A walk over more cells than this is not tried: then nothing is culled. 32 columns of view,
/// the most there is, take about 80,000.
const MOST_CELLS: usize = 1 << 19;
/// The most cells along one axis, so that a place fits in a queue entry.
const MOST_ALONG: i32 = 1 << 10;

/// In a cell: the pairs of faces that are **not** linked, so that zero is open, then the faces
/// through which the walk came in, and whether it has been there.
const CLOSED: u32 = 0x7FFF;
const ENTRY_SHIFT: u32 = 16;
/// Reached: the walk goes on from here, and the section may be seen.
const REACHED: u32 = 1 << 22;
/// Looked at and found to be outside the view.
const OUTSIDE: u32 = 1 << 23;

/// The pairs that lead out through a face, for each face and each set of faces come in through.
const EXITS: [[u16; 64]; 6] = {
    let mut exits = [[0; 64]; 6];
    let mut to = 0;
    while to < 6 {
        let mut from = 0;
        while from < 64 {
            exits[to][from] = FaceLinks::pairs_between(from as u8, Direction::ALL[to]);
            from += 1;
        }
        to += 1;
    }
    exits
};

type Links = [FaceLinks; SECTIONS_PER_COLUMN];

/// Which sections are linked through, and the walk that finds what may be seen past them.
///
/// The walk starts at the eye's section and only ever steps away from it, from one section into
/// a neighbour through a face that is linked with the one it came in by. A ray from the eye does
/// the same, so whatever a ray reaches, the walk reaches too. It needs a way from the eye to what
/// it shows that leads through blocks that do not occlude: an eye inside a block has none.
///
/// Sections about which nothing was said are open, which errs on the side of drawing.
#[derive(Debug, Default)]
pub struct SectionGraph {
    /// Columns with a section that is not open.
    columns: FxHashMap<ColumnPos, Links>,
    /// Of the last walk: a box of sections from `low` on, `size` along each axis, in `y`, `z`,
    /// `x` order.
    cells: Vec<u32>,
    low: [i32; 3],
    size: [i32; 3],
    /// Cells to go on from, each as its place in the box, 10 bits for `x`, `z` and `y`.
    queue: Vec<u32>,
}

impl SectionGraph {
    /// Says which faces of a section see each other. All of them, the same as never said, for
    /// one that is gone.
    pub fn set(&mut self, pos: SectionPos, links: FaceLinks) {
        let Some(i) = pos.index_in_column() else {
            return;
        };
        let column = pos.column();
        if links == FaceLinks::ALL {
            if let Some(sections) = self.columns.get_mut(&column) {
                sections[i] = links;
                if sections.iter().all(|&l| l == FaceLinks::ALL) {
                    self.columns.remove(&column);
                }
            }
        } else {
            self.columns
                .entry(column)
                .or_insert([FaceLinks::ALL; SECTIONS_PER_COLUMN])[i] = links;
        }
    }

    /// Walks from the section of `eye` as far as `frustum` sees, within `bounds`: a box around
    /// all sections that could be drawn. Returns false if it could not, and then nothing should
    /// be culled.
    pub fn walk(&mut self, eye: DVec3, frustum: &Frustum, bounds: [SectionPos; 2]) -> bool {
        let [min, max] = bounds.map(|p| [p.x, p.y, p.z]);
        // A rim of open sections round the box, so that an eye far from it can start in it.
        let low = min.map(|v| v - 1);
        let size: [i32; 3] = std::array::from_fn(|i| max[i] - low[i] + 2);
        let cells = size.iter().map(|&n| n as usize).product::<usize>();
        if size.iter().any(|&n| n > MOST_ALONG) || cells > MOST_CELLS {
            return false;
        }
        self.low = low;
        self.size = size;
        self.cells.clear();
        self.cells.resize(cells, 0);
        self.fill_links(min, max);

        let eye_section = BlockPos::containing(eye).section();
        let eye_section = [eye_section.x, eye_section.y, eye_section.z];
        let start: [i32; 3] =
            std::array::from_fn(|i| eye_section[i].saturating_sub(low[i]).clamp(0, size[i] - 1));
        let [sx, _, sz] = size;
        let index = |[x, y, z]: [i32; 3]| ((y * sz + z) * sx + x) as usize;
        // Where the box begins, relative to the eye.
        let origin: Vec3 = {
            let low = low.map(|v| f64::from(v) * f64::from(SECTION_SIZE));
            (DVec3::from(low) - eye).as_vec3()
        };
        let edge = SECTION_SIZE as f32;
        let in_bounds = |at: [i32; 3]| at.iter().zip(&size).all(|(&v, &n)| v > 0 && v < n - 1);

        self.queue.clear();
        self.queue.push(pack(start));
        self.cells[index(start)] |= REACHED;
        let mut next = 0;
        while next < self.queue.len() {
            let at = unpack(self.queue[next]);
            let here = self.cells[index(at)];
            let entries = (here >> ENTRY_SHIFT & 0x3F) as usize;
            // All that entered are known by now: the queue goes by distance from the start.
            let open = !(here & CLOSED) as u16;
            let is_start = next == 0;
            next += 1;
            for direction in Direction::ALL {
                let axis = direction.axis() as usize;
                let step = if direction.is_positive() { 1 } else { -1 };
                // Never back towards the eye, and never out of the box.
                let to = at[axis] + step;
                if (at[axis] - start[axis]) * step < 0 || to < 0 || to >= size[axis] {
                    continue;
                }
                if !is_start && open & EXITS[direction.index()][entries] == 0 {
                    continue;
                }
                let mut beside = at;
                beside[axis] = to;
                let cell = &mut self.cells[index(beside)];
                let entry = 1 << (ENTRY_SHIFT + direction.opposite().index() as u32);
                if *cell & REACHED != 0 {
                    *cell |= entry;
                } else if *cell & OUTSIDE == 0 {
                    // The rim is only a way to the box, and the sections next to the start are
                    // crossed by rays too close to the eye to be in the frustum.
                    let near = beside.iter().zip(&start).all(|(a, b)| (a - b).abs() <= 1);
                    let corner = origin + Vec3::from(beside.map(|v| v as f32 * edge));
                    let seen = near
                        || !in_bounds(beside)
                        || frustum.sees_relative_box(corner, corner + Vec3::splat(edge));
                    if seen {
                        *cell |= REACHED | entry;
                        self.queue.push(pack(beside));
                    } else {
                        *cell |= OUTSIDE;
                    }
                }
            }
        }
        true
    }

    /// Writes what is closed into the cells of the box from `min` to `max`.
    fn fill_links(&mut self, min: [i32; 3], max: [i32; 3]) {
        let [sx, _, sz] = self.size;
        // Levels of a column that lie in the box.
        let first = (min[1] - MIN_SECTION_Y).max(0);
        let last = (max[1] - MIN_SECTION_Y).min(SECTIONS_PER_COLUMN as i32 - 1);
        for z in min[2]..=max[2] {
            for x in min[0]..=max[0] {
                let Some(links) = self.columns.get(&ColumnPos::new(x, z)) else {
                    continue;
                };
                for i in first..=last {
                    let y = MIN_SECTION_Y + i - self.low[1];
                    let cell = (y * sz + z - self.low[2]) * sx + x - self.low[0];
                    let closed = !links[i as usize].bits() & CLOSED as u16;
                    self.cells[cell as usize] = u32::from(closed);
                }
            }
        }
    }

    /// Whether the last walk got to a section, which then may be seen.
    pub fn reached(&self, pos: SectionPos) -> bool {
        let at = [pos.x, pos.y, pos.z];
        let [dx, dy, dz]: [i64; 3] =
            std::array::from_fn(|i| i64::from(at[i]) - i64::from(self.low[i]));
        let [sx, sy, sz] = self.size.map(i64::from);
        if !(0..sx).contains(&dx) || !(0..sy).contains(&dy) || !(0..sz).contains(&dz) {
            return false;
        }
        self.cells[((dy * sz + dz) * sx + dx) as usize] & REACHED != 0
    }
}

fn pack([x, y, z]: [i32; 3]) -> u32 {
    (x | z << 10 | y << 20) as u32
}

fn unpack(packed: u32) -> [i32; 3] {
    [packed, packed >> 20, packed >> 10].map(|v| (v & 0x3FF) as i32)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, LazyLock};

    use outcrop_content::Content;
    use outcrop_mesh::connectivity;
    use outcrop_types::{BlockState, LocalPos, SECTION_VOLUME};
    use outcrop_world::Section;
    use proptest::prelude::*;

    use super::*;
    use crate::Camera;

    fn bit(direction: Direction) -> u8 {
        1 << ORDER.iter().position(|d| *d == direction).unwrap()
    }

    static CONTENT: LazyLock<Arc<Content>> = LazyLock::new(|| {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Content::load(&[pack]).expect("the base pack loads")
    });

    /// Rock from section 0 to `size`, but for the boxes of air that `holes` names. Each is two
    /// corners in blocks, the upper one excluded. Outside is air.
    struct Carved {
        size: [i32; 3],
        holes: Vec<[[i32; 3]; 2]>,
    }

    impl Carved {
        fn open(&self, block: [i32; 3]) -> bool {
            let inside = (0..3).all(|i| (0..self.size[i] * SECTION_SIZE).contains(&block[i]));
            !inside
                || self
                    .holes
                    .iter()
                    .any(|[a, b]| (0..3).all(|i| (a[i]..b[i]).contains(&block[i])))
        }

        fn sections(&self) -> impl Iterator<Item = SectionPos> {
            let [sx, sy, sz] = self.size;
            (0..sy).flat_map(move |y| {
                (0..sz).flat_map(move |z| (0..sx).map(move |x| SectionPos::new(x, y, z)))
            })
        }

        fn section(&self, pos: SectionPos) -> Section {
            let stone = CONTENT.blocks.state("stone").expect("in the base pack");
            let mut blocks = [stone; SECTION_VOLUME];
            for (i, block) in blocks.iter_mut().enumerate() {
                let p = pos.block(LocalPos::from_index(i).expect("inside"));
                if self.open([p.x, p.y, p.z]) {
                    *block = BlockState::AIR;
                }
            }
            Section::from_blocks(&blocks)
        }

        fn graph(&self) -> SectionGraph {
            let mut graph = SectionGraph::default();
            for pos in self.sections() {
                graph.set(pos, connectivity(&self.section(pos), &CONTENT.blocks));
            }
            graph
        }

        fn bounds(&self) -> [SectionPos; 2] {
            let [x, y, z] = self.size;
            [SectionPos::default(), SectionPos::new(x - 1, y - 1, z - 1)]
        }

        /// The first occluding block on a ray, found the slow way.
        fn hit(&self, eye: DVec3, direction: DVec3) -> Option<BlockPos> {
            let mut block = eye.floor().as_ivec3();
            let step = direction.signum().as_ivec3();
            let delta = direction.recip().abs();
            let mut next = DVec3::from_array(std::array::from_fn(|i| {
                let edge = f64::from(block[i] + i32::from(step[i] > 0));
                (edge - eye[i]).abs() * delta[i]
            }));
            for _ in 0..600 {
                if !self.open(block.to_array()) {
                    return Some(BlockPos::new(block.x, block.y, block.z));
                }
                let axis = usize::from(next.y < next.x);
                let axis = if next.z < next[axis] { 2 } else { axis };
                block[axis] += step[axis];
                next[axis] += delta[axis];
            }
            None
        }
    }

    fn looking(eye: DVec3, direction: DVec3, fov_y: f32) -> Camera {
        Camera {
            position: eye,
            yaw: direction.x.atan2(-direction.z) as f32,
            pitch: direction.y.asin() as f32,
            fov_y,
            aspect: 1.0,
        }
    }

    /// A tunnel from the eye's section along +x to the far end, then up into a room, and a
    /// second room that nothing leads to.
    fn rooms() -> Carved {
        Carved {
            size: [6, 3, 3],
            holes: vec![
                [[4, 4, 4], [140, 8, 8]],
                [[136, 4, 4], [140, 70, 8]],
                [[130, 66, 2], [150, 80, 20]],
                [[40, 40, 40], [56, 56, 56]],
            ],
        }
    }

    #[test]
    fn a_wall_of_rock_hides_what_is_behind_it() {
        let world = rooms();
        let mut graph = world.graph();
        let eye = DVec3::new(6.5, 6.0, 6.0);
        // East, along the tunnel.
        let camera = looking(eye, DVec3::X, 2.0);
        assert!(graph.walk(eye, &camera.frustum(), world.bounds()));
        // Along the tunnel, up the shaft and into the room.
        for reached in [[0, 0, 0], [2, 0, 0], [4, 0, 0], [4, 1, 0], [4, 2, 0]] {
            let [x, y, z] = reached;
            assert!(graph.reached(SectionPos::new(x, y, z)), "{reached:?}");
        }
        // The tunnel does not touch the faces up or south, so nothing is seen that way, but
        // for the sections right next to the eye's.
        assert!(graph.reached(SectionPos::new(0, 1, 0)));
        for behind in [[1, 1, 0], [2, 0, 1], [2, 2, 1], [5, 2, 2]] {
            let [x, y, z] = behind;
            assert!(!graph.reached(SectionPos::new(x, y, z)), "{behind:?}");
        }
        // Nothing is rock any more.
        for pos in world.sections() {
            graph.set(pos, FaceLinks::ALL);
        }
        assert!(graph.columns.is_empty());
        assert!(graph.walk(eye, &camera.frustum(), world.bounds()));
        let frustum = camera.frustum();
        for pos in world.sections() {
            assert!(graph.reached(pos) || !frustum.sees_section(pos), "{pos:?}");
        }
    }

    /// A dog-leg that comes back past the eye's height: a ray cannot follow it.
    #[test]
    fn the_walk_never_turns_back() {
        let size = [4, 3, 1];
        // East along y = 1, up, west again along y = 2, and there is a room.
        let world = Carved {
            size,
            holes: vec![
                [[4, 36, 4], [100, 40, 8]],
                [[96, 36, 4], [100, 72, 8]],
                [[36, 68, 4], [100, 72, 8]],
                [[34, 66, 2], [46, 76, 12]],
            ],
        };
        let mut graph = world.graph();
        let eye = DVec3::new(6.0, 38.0, 6.0);
        // Everywhere at once: a wide frustum looking north-east and up.
        let camera = looking(eye, DVec3::new(0.7, 0.3, -0.1).normalize(), 3.0);
        assert!(graph.walk(eye, &camera.frustum(), world.bounds()));
        assert!(graph.reached(SectionPos::new(3, 2, 0)), "up the far shaft");
        // The room lies back west. Reaching it would take a step towards the eye.
        for back in [2, 1] {
            assert!(!graph.reached(SectionPos::new(back, 2, 0)), "{back}");
        }
    }

    /// From far outside the box, where the walk starts at the rim.
    #[test]
    fn an_eye_far_away_still_sees_the_near_side() {
        let world = Carved {
            size: [3, 3, 3],
            holes: vec![],
        };
        let mut graph = world.graph();
        for eye in [
            DVec3::new(48.0, 9000.0, 48.0),
            DVec3::new(-9000.0, 48.0, 48.0),
            DVec3::new(9000.0, -9000.0, 9000.0),
            DVec3::new(48.0, 1.0e12, 48.0),
        ] {
            let to = (DVec3::splat(48.0) - eye).normalize();
            let camera = looking(eye, to, 1.0);
            assert!(graph.walk(eye, &camera.frustum(), world.bounds()));
            // Rock all through: the sections on the sides facing the eye, and no others.
            for pos in world.sections() {
                let at = [pos.x, pos.y, pos.z];
                let faces_eye = (0..3).any(|i| {
                    let low = at[i] == 0 && eye[i] < 0.0;
                    low || at[i] == 2 && eye[i] > 96.0
                });
                assert_eq!(graph.reached(pos), faces_eye, "{eye} {pos:?}");
            }
        }
    }

    /// A section can be entered from several sides, and what lies beyond may hang on any one.
    #[test]
    fn every_way_into_a_section_counts() {
        let at = |x, y| SectionPos::new(x, y, 0);
        let bounds = [at(0, 0), at(2, 1)];
        let eye = DVec3::new(16.0, 16.0, 16.0);
        let camera = looking(eye, DVec3::new(2.0, 1.0, 0.0).normalize(), 2.5);
        for from in [Direction::West, Direction::Down] {
            let mut graph = SectionGraph::default();
            // Nothing goes past the eye's row, so the only way east is along the row above.
            graph.set(at(2, 0), FaceLinks::NONE);
            let through = FaceLinks::pairs_between(1 << from.index(), Direction::East);
            graph.set(at(1, 1), FaceLinks::from_bits(through));
            assert!(graph.walk(eye, &camera.frustum(), bounds));
            assert!(graph.reached(at(2, 1)), "in from {from:?}");
        }
    }

    #[test]
    fn a_box_too_large_is_not_walked() {
        let mut graph = SectionGraph::default();
        let camera = looking(DVec3::ZERO, DVec3::X, 1.0);
        let far = [SectionPos::default(), SectionPos::new(100_000, 0, 0)];
        assert!(!graph.walk(DVec3::ZERO, &camera.frustum(), far));
    }

    fn holes() -> impl Strategy<Value = Vec<[[i32; 3]; 2]>> {
        let corner = prop::array::uniform3(0..96_i32);
        // Tunnels, along one axis or another, and rooms.
        let extent = prop_oneof![
            (0..3_usize, 24..90_i32, 1..5_i32).prop_map(|(axis, long, thin)| {
                let mut size = [thin; 3];
                size[axis] = long;
                size
            }),
            prop::array::uniform3(2..30_i32),
        ];
        let hole =
            (corner, extent).prop_map(|(a, size)| [a, std::array::from_fn(|i| a[i] + size[i])]);
        prop::collection::vec(hole, 1..24)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        /// Whatever rays can hit, the walk reaches.
        #[test]
        fn what_a_ray_hits_is_reached(
            holes in holes(),
            eye in prop::array::uniform3(-40.0..136.0_f64),
            in_hole in any::<prop::sample::Index>(),
            use_hole in prop::bool::weighted(0.8),
            directions in prop::collection::vec(prop::array::uniform3(-1.0..1.0_f64), 200),
        ) {
            let world = Carved { size: [3, 3, 3], holes };
            let eye = if use_hole {
                let [a, b] = world.holes[in_hole.index(world.holes.len())];
                let middle = std::array::from_fn(|i| (a[i] + b[i]) / 2);
                DVec3::from_array(middle.map(|v: i32| f64::from(v) + 0.3))
            } else {
                DVec3::from(eye)
            };
            // An eye in rock is not what the walk is for.
            prop_assume!(world.open(eye.floor().as_ivec3().to_array()));
            let mut graph = world.graph();
            for direction in directions {
                let Some(direction) = DVec3::from(direction).try_normalize() else {
                    continue;
                };
                let Some(hit) = world.hit(eye, direction) else {
                    continue;
                };
                // Narrow, so that little but the ray is in view.
                let camera = looking(eye, direction, 0.05);
                prop_assert!(graph.walk(eye, &camera.frustum(), world.bounds()));
                let section = hit.section();
                prop_assert!(graph.reached(section), "{section:?} along {direction}");
            }
        }
    }

    proptest! {
        /// Every face of every block in the section, by the definition of facing.
        #[test]
        fn no_face_that_can_be_seen_is_left_out(
            eye in prop::array::uniform3(-80.0_f64..80.0),
            section in prop::array::uniform3(-2..2_i32),
        ) {
            let section = SectionPos::new(section[0], section[1], section[2]);
            let facing = facing(DVec3::from(eye), section);
            let min = section.origin().min_corner();
            for face in Direction::ALL {
                let axis = face.axis() as usize;
                let sees = |block: i32| {
                    let plane = min[axis] + f64::from(block) + f64::from(face.is_positive());
                    if face.is_positive() { eye[axis] > plane } else { eye[axis] < plane }
                };
                if (0..32).any(sees) {
                    prop_assert!(facing & bit(face) != 0, "{:?}", face);
                }
                // One block outside, the opposite face is really dropped.
                let outside = if face.is_positive() {
                    eye[axis] < min[axis]
                } else {
                    eye[axis] > min[axis] + 32.0
                };
                prop_assert!(!outside || facing & bit(face) == 0, "{:?}", face);
            }
        }

        #[test]
        fn runs_cover_what_faces_the_eye_and_little_else(
            start in 0_u32..1000,
            counts in prop::array::uniform6(prop_oneof![Just(0_u32), 1..2 * BRIDGE, 200..5000_u32]),
            facing in 0_u8..64,
        ) {
            let mut end = start;
            let ends = counts.map(|count| {
                end += count;
                end
            });
            let mut drawn = vec![];
            runs(start, &ends, facing, |run| drawn.push(run));

            let mut from = start;
            for (i, to) in ends.into_iter().enumerate() {
                if facing >> i & 1 == 1 && to > from {
                    let whole = |run: &Range<u32>| run.start <= from && to <= run.end;
                    prop_assert_eq!(drawn.iter().filter(|run| whole(run)).count(), 1);
                }
                from = to;
            }
            // In order, apart, and starting and ending with quads that face the eye.
            prop_assert!(drawn.windows(2).all(|w| w[1].start - w[0].end > BRIDGE));
            let total: u32 = drawn.iter().map(|run| run.end - run.start).sum();
            let facing_quads: u32 =
                (0..6).filter(|i| facing >> i & 1 == 1).map(|i| counts[i]).sum();
            prop_assert!(total >= facing_quads);
            prop_assert!(total - facing_quads <= 5 * BRIDGE);
            prop_assert_eq!(drawn.is_empty(), facing_quads == 0);
        }
    }

    #[test]
    fn sections_come_nearest_first_and_only_from_the_frustum() {
        let camera = Camera {
            position: DVec3::new(16.0, 16.0, 16.0),
            yaw: 0.0,
            pitch: 0.0,
            fov_y: 1.0,
            aspect: 1.0,
        };
        let sections = [-3, 2, -1, 0, -2].map(|z| SectionPos::new(0, 0, z));
        let mut order = vec![7; 3];
        visible(
            &sections,
            camera.position,
            &camera.frustum(),
            |_| true,
            &mut order,
        );
        // The one behind is missing.
        let order: Vec<_> = order.iter().map(|entry| *entry as u32).collect();
        assert_eq!(order, [3, 2, 4, 0]);
    }
}
