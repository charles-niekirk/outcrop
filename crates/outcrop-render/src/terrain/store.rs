use std::collections::{VecDeque, hash_map::Entry};

use outcrop_mesh::{FaceLinks, ModelQuad, Quad, SectionMesh, model_layout};
use outcrop_types::SectionPos;
use rustc_hash::FxHashMap;

use super::{cull::ORDER, ranges::Ranges};

/// Of block faces: opaque, cutout.
pub(super) const LAYERS: usize = 2;

/// Places that a [`ModelQuad`] takes. A section takes a multiple of it, so that all of them start
/// at one.
const MODEL: u32 = model_layout::QUADS as u32;

/// Freed places are used again after this many frames, by when the GPU no longer reads them.
const FRAMES_IN_FLIGHT: u64 = 3;

/// Empty buffers kept for the next meshes, and how many quads they may hold together: 12 MB.
const SPARE: usize = 64;
const SPARE_QUADS: usize = 1 << 20;

/// Changes to sections on the screen go before new sections, but after this many a new one has its
/// turn, or a world that keeps changing would never grow.
const CHANGES_PER_NEW: u32 = 3;

/// Where each direction of each layer ends, counted from the section's first quad.
type Ends = [[u32; ORDER.len()]; LAYERS];

/// Which sections lie where in the GPU's buffers, and which still have to go there. Makes no
/// GPU calls itself.
///
/// A section that is replaced stays as it is until the new quads are there.
#[derive(Debug)]
pub(super) struct Store {
    /// Quads per page. A page is one storage buffer.
    page_quads: u32,
    pages: Vec<Ranges>,
    /// Places in the buffer of origins that were used before, and the first that never was.
    free_slots: Vec<u32>,
    next_slot: u32,
    /// Places given up, oldest first, with the frame that happened in.
    retired: VecDeque<(u64, Retired)>,
    frame: u64,

    /// Index of each section in the two lists below.
    index: FxHashMap<SectionPos, u32>,
    /// Apart from the rest, because culling reads all of these and little else.
    positions: Vec<SectionPos>,
    placed: Vec<Placed>,
    quads: u64,

    waiting: FxHashMap<SectionPos, Waiting>,
    /// The order in which `waiting` goes, for sections that are there already and for new ones.
    changes: Queue,
    new: Queue,
    /// Those that go before both. They are in one of the others as well.
    urgent: Queue,
    /// How many sections are waiting in `urgent`.
    hurried: usize,
    /// Changes that have gone since a new section had its turn.
    changes_in_a_row: u32,
    next_ticket: u64,
    spare: Vec<Vec<Quad>>,
    /// What the buffers in `spare` can hold together.
    spare_quads: usize,
}

/// A section that can be drawn.
#[derive(Clone, Copy, Debug)]
pub(super) struct Placed {
    pub page: u32,
    /// In the buffer of origins.
    pub slot: u32,
    /// In the page.
    pub first: u32,
    pub parts: Parts,
}

/// What a section's quads are: block faces first, and then, from the next multiple of [`MODEL`],
/// its [`ModelQuad`]s, those that are blended last.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Parts {
    pub ends: Ends,
    pub models: u32,
    pub blended: u32,
}

impl Parts {
    fn faces(&self) -> u32 {
        self.ends[LAYERS - 1][ORDER.len() - 1]
    }

    /// Where the models begin, counted in models from the section's first quad.
    fn first_model(&self) -> u32 {
        self.faces().div_ceil(MODEL)
    }

    /// Places taken, in [`Quad`]s.
    fn size(&self) -> u32 {
        (self.first_model() + self.models + self.blended) * MODEL
    }

    fn quads(&self) -> u32 {
        self.faces() + self.models + self.blended
    }
}

impl Placed {
    /// Of the solid models, counted in models from the start of the page.
    pub fn first_model(&self) -> u32 {
        self.first / MODEL + self.parts.first_model()
    }

    /// Of the blended ones.
    pub fn first_blended(&self) -> u32 {
        self.first_model() + self.parts.models
    }
}

#[derive(Debug)]
struct Waiting {
    ticket: u64,
    quads: Vec<Quad>,
    parts: Parts,
    links: FaceLinks,
    /// Whether it is in `Store::urgent`.
    hurried: bool,
}

/// First come, first served. Entries of sections that were removed stay until they are skipped:
/// their tickets are no longer in `Store::waiting`.
#[derive(Debug, Default)]
struct Queue {
    entries: VecDeque<(SectionPos, u64)>,
}

impl Queue {
    fn push(&mut self, pos: SectionPos, ticket: u64, waiting: &FxHashMap<SectionPos, Waiting>) {
        // Seldom enough to cost nothing on average, and it keeps the queue from growing without
        // end where no frames are drawn.
        if self.entries.len() > 2 * waiting.len() + 64 {
            self.entries.retain(|entry| is_waiting(waiting, *entry));
        }
        self.entries.push_back((pos, ticket));
    }

    /// The section whose turn it is.
    fn front(&mut self, waiting: &FxHashMap<SectionPos, Waiting>) -> Option<SectionPos> {
        while let Some(&entry) = self.entries.front() {
            if is_waiting(waiting, entry) {
                return Some(entry.0);
            }
            self.entries.pop_front();
        }
        None
    }
}

fn is_waiting(waiting: &FxHashMap<SectionPos, Waiting>, (pos, ticket): (SectionPos, u64)) -> bool {
    waiting.get(&pos).is_some_and(|w| w.ticket == ticket)
}

#[derive(Debug)]
enum Retired {
    Quads { page: u32, first: u32, count: u32 },
    Slot(u32),
}

/// Something for the GPU's buffers.
#[derive(Debug)]
pub(super) struct Transfer<'a> {
    pub pos: SectionPos,
    pub slot: u32,
    /// Pages come in order: a new one has the next number.
    pub page: u32,
    /// How many quads that page holds.
    pub page_quads: u32,
    pub first: u32,
    pub quads: &'a [Quad],
    /// Those of them that are blended.
    pub blended: &'a [ModelQuad],
    /// Of the mesh that these quads are, to take effect together with them.
    pub links: FaceLinks,
}

impl Store {
    pub fn new(page_quads: u32) -> Self {
        Self {
            page_quads,
            pages: Vec::new(),
            free_slots: Vec::new(),
            next_slot: 0,
            retired: VecDeque::new(),
            frame: 0,
            index: FxHashMap::default(),
            positions: Vec::new(),
            placed: Vec::new(),
            quads: 0,
            waiting: FxHashMap::default(),
            changes: Queue::default(),
            new: Queue::default(),
            urgent: Queue::default(),
            hurried: 0,
            changes_in_a_row: 0,
            next_ticket: 0,
            spare: Vec::new(),
            spare_quads: 0,
        }
    }

    pub fn positions(&self) -> &[SectionPos] {
        &self.positions
    }

    /// Of the section at `index` in [`Self::positions`].
    pub fn placed(&self, index: usize) -> &Placed {
        &self.placed[index]
    }

    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Those of them that [`Self::hurry`] was called for.
    pub fn hurried(&self) -> usize {
        self.hurried
    }

    pub fn quads(&self) -> u64 {
        self.quads
    }

    /// Queues a section. Replaces what is known of it, also in the queue.
    pub fn upload(&mut self, pos: SectionPos, mesh: &SectionMesh) {
        if mesh.is_empty() {
            self.remove(pos);
            return;
        }
        // A newer mesh takes the place of the older one in the queue.
        let (ticket, mut quads, hurried) = match self.waiting.remove(&pos) {
            Some(waiting) => (waiting.ticket, waiting.quads, waiting.hurried),
            None => {
                let ticket = self.next_ticket;
                self.next_ticket += 1;
                let queue = if self.index.contains_key(&pos) {
                    &mut self.changes
                } else {
                    &mut self.new
                };
                queue.push(pos, ticket, &self.waiting);
                (ticket, Vec::new(), false)
            }
        };
        let layers = [&mesh.opaque, &mesh.cutout];
        // Glass and the like are sorted together with water, so they take its format.
        let glass = || mesh.translucent.iter().flatten();
        let mut parts = Parts {
            models: mesh.models.len() as u32,
            blended: (glass().count() + mesh.blended.len()) as u32,
            ..Parts::default()
        };
        parts.ends[LAYERS - 1][ORDER.len() - 1] =
            layers.into_iter().flatten().map(Vec::len).sum::<usize>() as u32;
        let count = parts.size() as usize;
        if quads.capacity() < count {
            self.recycle(quads);
            quads = self.buffer(count);
        }
        quads.clear();
        for (layer, ends) in layers.into_iter().zip(&mut parts.ends) {
            for (direction, end) in ORDER.into_iter().zip(ends) {
                quads.extend_from_slice(&layer[direction.index()]);
                *end = quads.len() as u32;
            }
        }
        if parts.models + parts.blended > 0 {
            // Drawn by nothing.
            quads.resize((parts.first_model() * MODEL) as usize, Quad([0; 3]));
        }
        quads.extend_from_slice(bytemuck::cast_slice(&mesh.models));
        for &quad in glass() {
            // Only bits that are no quad have no such form, and those show nothing.
            let quad = ModelQuad::from_quad(quad).unwrap_or(ModelQuad([0; model_layout::WORDS]));
            quads.extend_from_slice(bytemuck::cast_slice(&quad.0));
        }
        quads.extend_from_slice(bytemuck::cast_slice(&mesh.blended));
        let waiting = Waiting {
            ticket,
            quads,
            parts,
            links: mesh.links,
            hurried,
        };
        self.waiting.insert(pos, waiting);
    }

    /// Lets a section that is waiting go before all others.
    pub fn hurry(&mut self, pos: SectionPos) {
        if let Some(waiting) = self.waiting.get_mut(&pos)
            && !waiting.hurried
        {
            waiting.hurried = true;
            self.hurried += 1;
            let ticket = waiting.ticket;
            self.urgent.push(pos, ticket, &self.waiting);
        }
    }

    /// Returns the place in the buffer of origins that the section had.
    pub fn remove(&mut self, pos: SectionPos) -> Option<u32> {
        if let Some(waiting) = self.waiting.remove(&pos) {
            self.hurried -= usize::from(waiting.hurried);
            self.recycle(waiting.quads);
        }
        let index = self.index.remove(&pos)?;
        self.positions.swap_remove(index as usize);
        let placed = self.placed.swap_remove(index as usize);
        if let Some(moved) = self.positions.get(index as usize) {
            self.index.insert(*moved, index);
        }
        self.retire_quads(&placed);
        self.retired
            .push_back((self.frame, Retired::Slot(placed.slot)));
        Some(placed.slot)
    }

    /// Starts a frame, which makes places free that were given up long enough ago.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        while let Some((frame, _)) = self.retired.front()
            && frame + FRAMES_IN_FLIGHT <= self.frame
            && let Some((_, retired)) = self.retired.pop_front()
        {
            match retired {
                Retired::Quads { page, first, count } => {
                    self.pages[page as usize].free(first, count);
                }
                Retired::Slot(slot) => self.free_slots.push(slot),
            }
        }
    }

    /// Hands sections from the queue to `write` and counts them as there, up to `budget` bytes.
    /// The first goes whatever its size. Returns the bytes handed over.
    pub fn transfer(&mut self, budget: u64, mut write: impl FnMut(Transfer<'_>)) -> u64 {
        let mut bytes = 0;
        while let Some((pos, new)) = self.next() {
            let size = self
                .waiting
                .get(&pos)
                .map_or(0, |w| size_of_val(w.quads.as_slice()) as u64);
            if bytes > 0 && bytes + size > budget {
                break;
            }
            // Its entry in the queue goes with the next look at the front.
            let Some(Waiting {
                quads,
                parts,
                links,
                hurried,
                ..
            }) = self.waiting.remove(&pos)
            else {
                break;
            };
            self.hurried -= usize::from(hurried);
            self.changes_in_a_row = if new { 0 } else { self.changes_in_a_row + 1 };
            bytes += size;

            let (page, first) = self.place(parts.size());
            let mut placed = Placed {
                page,
                slot: 0,
                first,
                parts,
            };
            match self.index.entry(pos) {
                Entry::Occupied(entry) => {
                    let current = &mut self.placed[*entry.get() as usize];
                    placed.slot = current.slot;
                    let old = std::mem::replace(current, placed);
                    self.retire_quads(&old);
                }
                Entry::Vacant(entry) => {
                    placed.slot = self.free_slots.pop().unwrap_or_else(|| {
                        self.next_slot += 1;
                        self.next_slot - 1
                    });
                    entry.insert(self.positions.len() as u32);
                    self.positions.push(pos);
                    self.placed.push(placed);
                }
            }
            self.quads += u64::from(parts.quads());
            let blended = quads.len() - (parts.blended * MODEL) as usize;
            write(Transfer {
                pos,
                slot: placed.slot,
                page,
                page_quads: self.pages[page as usize].len(),
                first,
                quads: &quads,
                blended: bytemuck::cast_slice(&quads[blended..]),
                links,
            });
            self.recycle(quads);
        }
        bytes
    }

    /// The section whose turn it is, and whether it is a new one.
    fn next(&mut self) -> Option<(SectionPos, bool)> {
        if let Some(pos) = self.urgent.front(&self.waiting) {
            return Some((pos, !self.index.contains_key(&pos)));
        }
        let change = self.changes.front(&self.waiting);
        let new = self.new.front(&self.waiting);
        if new.is_none() {
            // Nothing is held up, so nothing is owed.
            self.changes_in_a_row = 0;
        }
        match (change, new) {
            (Some(pos), _) if self.changes_in_a_row < CHANGES_PER_NEW => Some((pos, false)),
            (_, Some(pos)) => Some((pos, true)),
            (change, None) => change.map(|pos| (pos, false)),
        }
    }

    /// Room for `count` quads, on a new page if no other has it.
    fn place(&mut self, count: u32) -> (u32, u32) {
        let pages = self.pages.iter_mut().enumerate();
        for (page, ranges) in pages {
            if let Some(first) = ranges.allocate(count) {
                return (page as u32, first);
            }
        }
        let mut ranges = Ranges::new(self.page_quads.max(count));
        let first = ranges.allocate(count).unwrap_or_default();
        self.pages.push(ranges);
        (self.pages.len() as u32 - 1, first)
    }

    fn retire_quads(&mut self, placed: &Placed) {
        let count = placed.parts.size();
        self.quads -= u64::from(placed.parts.quads());
        let quads = Retired::Quads {
            page: placed.page,
            first: placed.first,
            count,
        };
        self.retired.push_back((self.frame, quads));
    }

    /// An empty buffer for `count` quads: the smallest spare one that is large enough. Otherwise
    /// the largest grows, so that after a while the spare ones fit whatever comes.
    fn buffer(&mut self, count: usize) -> Vec<Quad> {
        let spare = self.spare.iter().map(Vec::capacity).enumerate();
        let best = spare.min_by_key(|(_, size)| match size.checked_sub(count) {
            Some(waste) => (false, waste),
            None => (true, count - size),
        });
        let mut quads = match best {
            Some((i, size)) => {
                self.spare_quads -= size;
                self.spare.swap_remove(i)
            }
            None => Vec::new(),
        };
        quads.reserve(count);
        quads
    }

    fn recycle(&mut self, mut quads: Vec<Quad>) {
        let size = quads.capacity();
        if size > 0 && self.spare.len() < SPARE && self.spare_quads + size <= SPARE_QUADS {
            quads.clear();
            self.spare_quads += size;
            self.spare.push(quads);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use proptest::prelude::*;

    use super::*;

    /// A mesh whose quads all say `mark`, with `count` in every third direction. Every other one
    /// has some models, too.
    fn mesh(mark: u32, count: usize) -> SectionMesh {
        let mut mesh = SectionMesh::default();
        let model = |k: usize| ModelQuad([mark + k as u32; model_layout::WORDS]);
        let has_models = mark.is_multiple_of(2);
        if has_models {
            mesh.models.extend((0..count / 2).map(model));
            mesh.blended.extend((0..count / 3).map(model));
        }
        for (i, quads) in [&mut mesh.opaque, &mut mesh.cutout, &mut mesh.translucent]
            .into_iter()
            .flatten()
            .enumerate()
        {
            if i % 3 == 0 && (i < 12 || has_models) {
                quads.extend((0..count).map(|k| Quad([mark, i as u32, k as u32])));
            }
        }
        mesh
    }

    /// What the section should be in the buffer.
    fn flat(mesh: &SectionMesh) -> Vec<Quad> {
        let mut quads: Vec<_> = [&mesh.opaque, &mesh.cutout]
            .into_iter()
            .flat_map(|layer| ORDER.map(|direction| layer[direction.index()].clone()))
            .flatten()
            .collect();
        let has_models = !(mesh.models.is_empty() && mesh.blended.is_empty())
            || mesh.translucent.iter().any(|quads| !quads.is_empty());
        while has_models && quads.len() % 3 != 0 {
            quads.push(Quad([0; 3]));
        }
        let glass = mesh.translucent.iter().flatten();
        let glass = glass.map(|quad| ModelQuad::from_quad(*quad).unwrap());
        let models = mesh.models.iter().copied().chain(glass);
        for ModelQuad(words) in models.chain(mesh.blended.iter().copied()) {
            quads.extend(words.as_chunks::<3>().0.iter().map(|words| Quad(*words)));
        }
        quads
    }

    /// The GPU's buffers, and a check that nothing is written where a recent frame reads.
    #[derive(Default)]
    struct Buffers {
        quads: HashMap<(u32, u32), Quad>,
        origins: HashMap<u32, SectionPos>,
        /// What each of the last frames read.
        in_flight: VecDeque<HashSet<(u32, u32)>>,
    }

    impl Buffers {
        fn write(&mut self, transfer: &Transfer<'_>) {
            for (at, quad) in (transfer.first..).zip(transfer.quads) {
                let place = (transfer.page, at);
                assert!(self.in_flight.iter().all(|frame| !frame.contains(&place)));
                self.quads.insert(place, *quad);
            }
            self.origins.insert(transfer.slot, transfer.pos);
        }

        /// Draws a frame and returns what it shows.
        fn draw(&mut self, store: &Store) -> HashMap<SectionPos, Vec<Quad>> {
            let mut read = HashSet::new();
            let sections = store.positions.iter().zip(&store.placed);
            let shown = sections.map(|(pos, placed)| {
                assert_eq!(self.origins[&placed.slot], *pos);
                assert_eq!(placed.first % MODEL, 0);
                let parts = &placed.parts;
                let has_models = parts.models + parts.blended > 0;
                let drawn = if has_models {
                    parts.size()
                } else {
                    parts.faces()
                };
                let places = (placed.first..placed.first + drawn).map(|at| {
                    assert!(read.insert((placed.page, at)), "two sections in one place");
                    self.quads[&(placed.page, at)]
                });
                (*pos, places.collect())
            });
            let shown = shown.collect();
            self.in_flight.push_back(read);
            if self.in_flight.len() as u64 >= FRAMES_IN_FLIGHT {
                self.in_flight.pop_front();
            }
            shown
        }
    }

    #[derive(Clone, Debug)]
    enum Step {
        Upload(i32, usize),
        Remove(i32),
        Hurry(i32),
        /// With this budget in quads.
        Frame(u64),
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            4 => (0..12, 0_usize..9).prop_map(|(at, count)| Step::Upload(at, count)),
            2 => (0..12).prop_map(Step::Remove),
            1 => (0..12).prop_map(Step::Hurry),
            3 => (0_u64..100).prop_map(Step::Frame),
        ]
    }

    proptest! {
        #[test]
        fn what_is_drawn_is_what_was_uploaded(steps in prop::collection::vec(step(), 1..120)) {
            // Small pages, so that there are several and some meshes need one of their own.
            let mut store = Store::new(40);
            let mut buffers = Buffers::default();
            let mut wanted = HashMap::new();
            // What the screen may show of each section: every version since the last one drawn.
            let mut versions = HashMap::<SectionPos, Vec<Vec<Quad>>>::new();
            let last = [Step::Frame(u64::MAX)];
            for (mark, step) in steps.into_iter().chain(last).enumerate() {
                match step {
                    Step::Upload(x, count) => {
                        let pos = SectionPos::new(x, -x, 7);
                        let mesh = mesh(mark as u32, count);
                        store.upload(pos, &mesh);
                        if count == 0 {
                            wanted.remove(&pos);
                            versions.remove(&pos);
                        } else {
                            wanted.insert(pos, flat(&mesh));
                            versions.entry(pos).or_default().push(flat(&mesh));
                        }
                    }
                    Step::Remove(x) => {
                        let pos = SectionPos::new(x, -x, 7);
                        store.remove(pos);
                        wanted.remove(&pos);
                        versions.remove(&pos);
                    }
                    Step::Hurry(x) => store.hurry(SectionPos::new(x, -x, 7)),
                    Step::Frame(quads) => {
                        let budget = quads.saturating_mul(12);
                        store.begin_frame();
                        let mut sizes = vec![];
                        let bytes = store.transfer(budget, |transfer| {
                            sizes.push(transfer.quads.len() as u64 * 12);
                            let blended: &[Quad] = bytemuck::cast_slice(transfer.blended);
                            assert!(transfer.quads.ends_with(blended));
                            buffers.write(&transfer);
                        });
                        prop_assert_eq!(bytes, sizes.iter().sum::<u64>());
                        prop_assert!(bytes <= budget || sizes.len() == 1);
                        let shown = buffers.draw(&store);
                        let total: u32 = store.placed.iter().map(|p| p.parts.quads()).sum();
                        prop_assert_eq!(store.quads(), u64::from(total));
                        for (pos, quads) in &shown {
                            let known = versions.get_mut(pos).expect("removed, but still drawn");
                            let at = known.iter().position(|v| v == quads);
                            known.drain(..at.expect("never uploaded"));
                        }
                        if store.waiting() == 0 {
                            prop_assert_eq!(&shown, &wanted);
                        } else {
                            // Never less than one section a frame, or it would wait forever.
                            prop_assert!(!sizes.is_empty());
                        }
                    }
                }
                // Everything that waits is in one queue, once.
                let entries = store.changes.entries.iter().chain(&store.new.entries);
                let live: Vec<_> = entries.filter(|e| is_waiting(&store.waiting, **e)).collect();
                prop_assert_eq!(live.len(), store.waiting.len());
                let urgent = store.urgent.entries.iter();
                let urgent = urgent.filter(|e| is_waiting(&store.waiting, **e)).count();
                prop_assert_eq!(urgent, store.hurried());
                let marked = store.waiting.values().filter(|w| w.hurried).count();
                prop_assert_eq!(marked, store.hurried());
                let spare: usize = store.spare.iter().map(Vec::capacity).sum();
                prop_assert_eq!(spare, store.spare_quads);
            }
            prop_assert_eq!(store.waiting(), 0);

            // Once all is removed and no frame reads it, all space is free again.
            for x in 0..12 {
                store.remove(SectionPos::new(x, -x, 7));
            }
            for _ in 0..FRAMES_IN_FLIGHT {
                store.begin_frame();
            }
            prop_assert_eq!(store.quads(), 0);
            prop_assert_eq!(store.free_slots.len() as u32, store.next_slot);
            let sizes: Vec<_> = store.pages.iter_mut().map(|page| page.allocate(page.len())).collect();
            prop_assert!(sizes.iter().all(|start| *start == Some(0)));
        }
    }

    #[test]
    fn changes_to_visible_sections_go_first() {
        let [seen, new] = [0, 1].map(|x| SectionPos::new(x, 0, 0));
        let mut store = Store::new(1000);
        store.upload(seen, &mesh(0, 1));
        store.transfer(u64::MAX, |_| ());
        store.upload(new, &mesh(1, 1));
        store.upload(seen, &mesh(2, 1));
        let mut order = vec![];
        store.transfer(u64::MAX, |transfer| order.push(transfer.pos));
        assert_eq!(order, [seen, new]);
    }

    #[test]
    fn a_section_in_a_hurry_goes_before_all_others() {
        let [seen, new, other] = [0, 1, 2].map(|x| SectionPos::new(x, 0, 0));
        let mut store = Store::new(1000);
        store.upload(seen, &mesh(0, 1));
        store.transfer(u64::MAX, |_| ());
        store.upload(seen, &mesh(1, 1));
        store.upload(other, &mesh(1, 1));
        store.upload(new, &mesh(1, 1));
        store.hurry(new);
        // Nothing waits here.
        store.hurry(SectionPos::new(9, 9, 9));
        // Twice is no more than once, and a newer mesh is in as much of a hurry.
        store.hurry(new);
        store.upload(new, &mesh(2, 1));
        assert_eq!((store.hurried(), store.waiting()), (1, 3));
        let mut order = vec![];
        for _ in 0..3 {
            store.begin_frame();
            store.transfer(1, |transfer| order.push(transfer.pos));
            assert_eq!(store.hurried(), 0);
        }
        assert_eq!(order, [new, seen, other]);
    }

    /// With room for one section a frame, and every section on the screen changing all the time.
    #[test]
    fn neither_new_sections_nor_old_changes_wait_forever() {
        let mut store = Store::new(1000);
        let seen: Vec<_> = (0..10).map(|x| SectionPos::new(x, 0, 0)).collect();
        for pos in &seen {
            store.upload(*pos, &mesh(0, 1));
        }
        store.transfer(u64::MAX, |_| ());
        let new: Vec<_> = (0..5).map(|x| SectionPos::new(x, 1, 0)).collect();
        for pos in &new {
            store.upload(*pos, &mesh(1, 1));
        }
        let mut order = vec![];
        for _ in 0..40 {
            for pos in &seen {
                store.upload(*pos, &mesh(2, 1));
            }
            store.begin_frame();
            store.transfer(1, |transfer| order.push(transfer.pos));
        }
        assert_eq!(order.len(), 40);
        // The new ones in turn, each after three changes.
        let places = new.iter().map(|pos| order.iter().position(|p| p == pos));
        assert_eq!(places.collect::<Vec<_>>(), [3, 7, 11, 15, 19].map(Some));
        // The changes in turn as well.
        for pos in &seen {
            assert!(order.iter().filter(|p| *p == pos).count() >= 3, "{pos:?}");
        }
    }

    /// Entries of removed sections are left behind in the queue, but not without end.
    #[test]
    fn the_queue_stays_short_when_nothing_is_drawn() {
        let mut store = Store::new(1000);
        let kept = SectionPos::new(0, 1, 0);
        store.upload(kept, &mesh(1, 1));
        for i in 0..10_000 {
            let pos = SectionPos::new(i % 7, 0, 0);
            store.upload(pos, &mesh(0, 1));
            store.remove(pos);
        }
        assert!(store.new.entries.len() < 100);
        let mut order = vec![];
        store.transfer(u64::MAX, |transfer| order.push(transfer.pos));
        assert_eq!(order, [kept]);
    }
}
