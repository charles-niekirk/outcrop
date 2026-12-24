//! Section storage. Every section here is noise, the worst case: terrain comes in runs.

use std::hint::black_box;

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use outcrop_types::{BlockState, LocalPos, SECTION_VOLUME};
use outcrop_world::Section;

/// One count per storage form: uniform, 1, 2, 4, 8 and 16 bits.
const STATES: [u16; 6] = [1, 2, 4, 16, 256, 1024];
/// Random operations per iteration.
const OPS: usize = 1024;

/// A fixed sequence of random numbers (xorshift), so that runs can be compared.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % end
    }
}

fn state(i: usize) -> BlockState {
    // Spread out, as the states of one place are in a real registry.
    BlockState((i * 37) as u16)
}

fn noise(states: u16) -> Box<[BlockState; SECTION_VOLUME]> {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut blocks = Box::new([BlockState::AIR; SECTION_VOLUME]);
    for (i, block) in blocks.iter_mut().enumerate() {
        // The first ones make sure that every state occurs.
        let n = usize::from(states);
        *block = state(if i < n { i } else { random.below(n) });
    }
    blocks
}

fn random_positions() -> Vec<LocalPos> {
    let mut random = Random(42);
    (0..OPS)
        .filter_map(|_| LocalPos::from_index(random.below(SECTION_VOLUME)))
        .collect()
}

fn copy_to(c: &mut Criterion) {
    let mut group = c.benchmark_group("copy_to");
    let mut out = Box::new([BlockState::AIR; SECTION_VOLUME]);
    for states in STATES {
        let section = Section::from_blocks(&noise(states));
        group.bench_function(BenchmarkId::from_parameter(states), |b| {
            b.iter(|| black_box(&section).copy_to(black_box(&mut out)));
        });
    }
}

fn random_get(c: &mut Criterion) {
    let mut group = c.benchmark_group("random_get");
    group.throughput(Throughput::Elements(OPS as u64));
    let positions = random_positions();
    for states in STATES {
        let section = Section::from_blocks(&noise(states));
        group.bench_function(BenchmarkId::from_parameter(states), |b| {
            b.iter(|| {
                let section = black_box(&section);
                positions
                    .iter()
                    .fold(0, |sum, &pos| sum ^ section.get(pos).0)
            });
        });
    }
}

/// Edits with states that the section already holds. Each one changes its voxel.
fn random_set(c: &mut Criterion) {
    let mut group = c.benchmark_group("random_set");
    group.throughput(Throughput::Elements(OPS as u64));
    // Distinct, or a later edit of a round could repeat an earlier one.
    let positions: Vec<_> = (0..OPS)
        .filter_map(|i| LocalPos::from_index(i * 7919 % SECTION_VOLUME))
        .collect();
    for states in &STATES[1..] {
        let states = usize::from(*states);
        let mut section = Section::from_blocks(&noise(states as u16));
        let mut random = Random(7);
        // One round's states, and the next round's, which differ everywhere.
        let first: Vec<_> = (0..OPS).map(|_| random.below(states)).collect();
        let rounds = [0, 1].map(|n| -> Vec<_> {
            let states = first.iter().map(|i| state((i + n) % states));
            positions.iter().copied().zip(states).collect()
        });
        let mut round = 0;
        group.bench_function(BenchmarkId::from_parameter(states), |b| {
            b.iter(|| {
                round ^= 1;
                let section = black_box(&mut section);
                for &(pos, state) in &rounds[round] {
                    black_box(section.set(pos, state));
                }
            });
        });
    }
}

fn compact(c: &mut Criterion) {
    let mut group = c.benchmark_group("compact");
    for states in &STATES[1..] {
        let tight = Section::from_blocks(&noise(*states));
        group.bench_function(BenchmarkId::new("nothing_to_do", states), |b| {
            b.iter_batched_ref(|| tight.clone(), Section::compact, BatchSize::SmallInput);
        });

        // One state more than the narrower form can hold, and then it goes away.
        let mut loose = tight;
        let pos = LocalPos::new(0, 0, 0);
        let old = loose.set(pos, BlockState(u16::MAX));
        loose.set(pos, old);
        group.bench_function(BenchmarkId::new("one_state_gone", states), |b| {
            b.iter_batched_ref(|| loose.clone(), Section::compact, BatchSize::SmallInput);
        });
    }
}

fn from_blocks(c: &mut Criterion) {
    let mut group = c.benchmark_group("from_blocks");
    for states in STATES {
        let blocks = noise(states);
        group.bench_function(BenchmarkId::from_parameter(states), |b| {
            b.iter(|| Section::from_blocks(black_box(&blocks)));
        });
    }
}

criterion_group!(
    benches,
    copy_to,
    random_get,
    random_set,
    compact,
    from_blocks
);
criterion_main!(benches);
