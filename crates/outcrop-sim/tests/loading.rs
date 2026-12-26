//! What the server has generated, and in which order. One worker, which waits at a gate, makes
//! that exact.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::{
    Gate, Gated, LONG, Markers, TestClient, circle, config, settle, sorted, with_neighbours,
};
use outcrop_jobs::{JobKind, JobPool};
use outcrop_protocol::ColumnGenerator;
use outcrop_sim::{Sim, TransportKind};
use outcrop_types::{BlockPos, ColumnPos};
use outcrop_world::Column;

const START: ColumnPos = ColumnPos::new(-2, 0);

/// A player with view distance 5, whose first column is being made.
fn stuck() -> (Sim, TestClient, Gate, Arc<JobPool>, JobKind) {
    let (generator, gate) = Gated::new();
    let jobs = Arc::new(JobPool::new(1).unwrap());
    let mut config = config(generator, TransportKind::Local);
    config.jobs = Arc::clone(&jobs);
    let mut sim = Sim::new(config).unwrap();
    let mut client = TestClient::join(&mut sim, 5);
    sim.tick();
    client.read();
    assert_eq!(gate.started.recv_timeout(LONG), Ok(START));
    let kind = jobs.kind("generate", 1);
    assert_eq!(
        jobs.counts(kind).queued,
        with_neighbours(circle(START, 5)).len() - 1
    );
    (sim, client, gate, jobs, kind)
}

#[test]
fn the_nearest_columns_are_made_first_also_after_moving() {
    let (mut sim, mut client, gate, ..) = stuck();
    let there = START.offset(3, 1);
    client.move_to_column(there);
    sim.tick();
    gate.open();
    settle(&mut sim, &mut client);
    let order: Vec<_> = gate.started.try_iter().collect();
    assert!(order.is_sorted_by_key(|pos| pos.distance_squared(there)));
    assert_eq!(order[0], there);
}

#[test]
fn columns_out_of_range_are_not_made() {
    let (mut sim, mut client, gate, jobs, kind) = stuck();
    let far = ColumnPos::new(500, 0);
    client.move_to_column(far);
    sim.tick();
    let needed = with_neighbours(circle(far, 5));
    assert_eq!(jobs.counts(kind).queued, needed.len());
    gate.open();
    settle(&mut sim, &mut client);
    assert_eq!(sorted(gate.started.try_iter()), needed);
    // The one that was already being made arrived too late, and was thrown away.
    assert_eq!(sorted(client.columns.keys().copied()), circle(far, 5));
    assert_eq!(sim.columns().0, needed.len());
}

/// Waits at the gate and then panics, but only the first time.
struct FailsOnce(Gated, AtomicBool);

impl ColumnGenerator for FailsOnce {
    fn generate(&self, pos: ColumnPos) -> Column {
        let column = self.0.generate(pos);
        assert!(self.1.swap(true, Ordering::Relaxed), "on purpose");
        column
    }

    fn spawn_point(&self) -> BlockPos {
        Markers.spawn_point()
    }

    fn version(&self) -> u32 {
        1
    }
}

/// The answer to a cancelled request must not pass for the answer to a later one.
#[test]
fn an_old_failure_does_not_count_against_a_new_request() {
    let (generator, gate) = Gated::new();
    let mut config = config(
        FailsOnce(generator, AtomicBool::new(false)),
        TransportKind::Local,
    );
    config.jobs = Arc::new(JobPool::new(1).unwrap());
    let mut sim = Sim::new(config).unwrap();
    let mut client = TestClient::join(&mut sim, 2);
    sim.tick();
    assert_eq!(gate.started.recv_timeout(LONG), Ok(START));
    for column in [ColumnPos::new(500, 0), START] {
        client.move_to_column(column);
        sim.tick();
    }
    gate.open();
    settle(&mut sim, &mut client);
    assert_eq!(sorted(client.columns.keys().copied()), circle(START, 2));
}
