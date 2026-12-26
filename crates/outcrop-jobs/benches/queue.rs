//! What the pool itself costs, on top of the jobs.

use std::hint::black_box;
use std::sync::mpsc::channel;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use outcrop_jobs::JobPool;

/// Every section within a view radius of 16.
const SECTIONS: i64 = 804 * 16;

/// Moving across a column border with everything still in the queue.
fn rerank(c: &mut Criterion) {
    let pool = JobPool::new(1).expect("threads can be started");
    let kind = pool.kind("bench", 1);
    let (release, released) = channel::<()>();
    pool.spawn(kind, i64::MIN, move |_| {
        let _ = released.recv();
    });
    let ids: Vec<_> = (0..SECTIONS)
        .map(|i| pool.spawn(kind, i * 7919 % 1024, |_| {}))
        .collect();
    let mut round = 0;
    c.bench_function("rerank/12864 jobs", |b| {
        b.iter_batched_ref(
            || {
                round += 1;
                let ranks = ids.iter().zip(0..);
                ranks
                    .map(|(&id, i)| (id, (i * 7919 + round * 31) % 1024))
                    .collect::<Vec<_>>()
            },
            |ranks| pool.rerank(black_box(ranks)),
            BatchSize::LargeInput,
        );
    });
    drop(release);
}

/// Adding, running and finishing empty jobs, with all workers competing for the queue.
fn throughput(c: &mut Criterion) {
    let pool = JobPool::new(JobPool::default_threads()).expect("threads can be started");
    let kind = pool.kind("bench", pool.threads());
    c.bench_function("spawn and run/1000 jobs", |b| {
        b.iter(|| {
            let (sender, done) = channel::<()>();
            for i in 0..1000 {
                let sender = sender.clone();
                pool.spawn(kind, i, move |_| drop(sender));
            }
            drop(sender);
            done.recv()
        });
    });
}

criterion_group!(benches, rerank, throughput);
criterion_main!(benches);
