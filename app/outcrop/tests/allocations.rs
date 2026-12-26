//! The counter of the benchmark build. Alone in its file, because an allocator serves the whole
//! program.

#[path = "../src/bench/counting.rs"]
mod counting;

use std::hint::black_box;

use counting::{Counting, allocations};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn every_allocation_of_this_thread_counts_and_no_other() {
    let count = |work: &dyn Fn()| {
        let before = allocations();
        work();
        allocations() - before
    };
    assert_eq!(count(&|| {}), 0);
    assert_eq!(count(&|| drop(black_box(Box::new(7_u64)))), 1);
    assert_eq!(count(&|| drop(black_box(vec![0_u8; 64]))), 1);
    assert_eq!(
        count(&|| {
            let mut grows = Vec::<u64>::with_capacity(1);
            grows.reserve_exact(100);
            black_box(grows);
        }),
        2
    );
    let elsewhere = std::thread::spawn(|| {
        let before = allocations();
        (0..100).for_each(|i| drop(black_box(Box::new(i))));
        allocations() - before
    });
    let before = allocations();
    assert_eq!(elsewhere.join().unwrap(), 100);
    assert_eq!(allocations() - before, 0);
}
