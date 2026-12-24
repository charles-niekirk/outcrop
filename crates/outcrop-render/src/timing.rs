use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

use smallvec::SmallVec;

use crate::{Gpu, pass::MAX_TIMED_PASSES};

/// Frames that can be on their way back at once. When all are, a frame goes without timings.
const RING: usize = 8;
const QUERIES: u32 = 2 * MAX_TIMED_PASSES as u32;
/// Bytes per slot, which is also the alignment that resolving needs.
const BYTES: u64 = QUERIES as u64 * wgpu::QUERY_SIZE as u64;
const _: () = assert!(BYTES.is_multiple_of(wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT));

// A slot goes through these in order and then starts over.
const FREE: u8 = 0;
/// The frame is being recorded, or the GPU is still drawing it.
const DRAWING: u8 = 1;
/// The GPU has finished the frame, so its timestamps are complete.
const DRAWN: u8 = 2;
/// The copy to the read-back buffer is recorded but not submitted.
const COPYING: u8 = 3;
/// Mapping the read-back buffer has been requested.
const MAPPING: u8 = 4;
/// The read-back buffer is mapped.
const READY: u8 = 5;
const FAILED: u8 = 6;

/// GPU timestamps around passes, read back without ever waiting.
///
/// Timestamps are copied out by a **later** frame, once the GPU reports theirs as finished. On
/// Metal nothing orders a copy in the same submission after the passes it reads: it returned
/// zeros and values from earlier frames when tried.
#[derive(Debug)]
pub(crate) struct GpuTimer {
    /// Nanoseconds per tick.
    period: f64,
    /// [`QUERIES`] per slot.
    queries: wgpu::QuerySet,
    /// Queries resolve into this one, because a mappable buffer cannot be a resolve target.
    resolved: wgpu::Buffer,
    slots: [Slot; RING],
    /// The slot of the frame being recorded.
    active: Option<usize>,
    frame: u64,
    latest: GpuTimes,
}

/// The most recent frame that has arrived.
#[derive(Clone, Debug, Default)]
pub(crate) struct GpuTimes {
    frame: u64,
    pub total: Option<Duration>,
    passes: SmallVec<[(&'static str, Option<Duration>); MAX_TIMED_PASSES]>,
}

impl GpuTimes {
    pub fn pass(&self, name: &str) -> Option<Duration> {
        self.passes.iter().find(|(n, _)| *n == name)?.1
    }
}

#[derive(Debug)]
struct Slot {
    read_back: wgpu::Buffer,
    state: Arc<AtomicU8>,
    frame: u64,
    names: SmallVec<[&'static str; MAX_TIMED_PASSES]>,
}

impl GpuTimer {
    /// `None` if the device has no timestamps.
    pub fn new(gpu: &Gpu) -> Option<Self> {
        use wgpu::BufferUsages as Usage;

        let device = &gpu.device;
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let slot = |_| Slot {
            read_back: buffer(
                "timestamp read-back",
                BYTES,
                Usage::COPY_DST | Usage::MAP_READ,
            ),
            state: Arc::new(AtomicU8::new(FREE)),
            frame: 0,
            names: SmallVec::new(),
        };
        Some(Self {
            period: f64::from(gpu.queue.get_timestamp_period()),
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("pass timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: QUERIES * RING as u32,
            }),
            resolved: buffer(
                "timestamps",
                BYTES * RING as u64,
                Usage::QUERY_RESOLVE | Usage::COPY_SRC,
            ),
            slots: std::array::from_fn(slot),
            active: None,
            frame: 0,
            latest: GpuTimes::default(),
        })
    }

    pub fn latest(&self) -> &GpuTimes {
        &self.latest
    }

    /// Forgets the last result, so that an old one is not shown when timing is resumed.
    pub fn clear(&mut self) {
        self.latest = GpuTimes {
            frame: self.frame,
            ..GpuTimes::default()
        };
    }

    /// Takes in what has arrived, records copies for frames that have finished, and starts
    /// timing a new frame if a slot is free.
    pub fn begin(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        // Runs the callbacks that are due. `Poll` returns at once and cannot time out.
        let _ = device.poll(wgpu::PollType::Poll);
        for (i, slot) in self.slots.iter_mut().enumerate() {
            match slot.state.load(Ordering::Acquire) {
                DRAWN => {
                    let first = i as u32 * QUERIES;
                    let count = 2 * slot.names.len() as u32;
                    let offset = i as u64 * BYTES;
                    let bytes = u64::from(count * wgpu::QUERY_SIZE);
                    encoder.resolve_query_set(
                        &self.queries,
                        first..first + count,
                        &self.resolved,
                        offset,
                    );
                    encoder.copy_buffer_to_buffer(
                        &self.resolved,
                        offset,
                        &slot.read_back,
                        0,
                        bytes,
                    );
                    slot.state.store(COPYING, Ordering::Release);
                }
                READY => {
                    if slot.frame > self.latest.frame {
                        slot.read(self.period, &mut self.latest);
                    }
                    slot.read_back.unmap();
                    slot.state.store(FREE, Ordering::Release);
                }
                FAILED => slot.state.store(FREE, Ordering::Release),
                _ => {}
            }
        }

        self.active = self
            .slots
            .iter()
            .position(|slot| slot.state.load(Ordering::Acquire) == FREE);
        if let Some(i) = self.active {
            self.frame += 1;
            self.slots[i].frame = self.frame;
            self.slots[i].names.clear();
        }
    }

    /// Whether the frame being recorded has a slot.
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Timestamps for the next render pass, or `None` if it goes without.
    pub fn pass(&mut self, name: &'static str) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let active = self.active?;
        let names = &mut self.slots[active].names;
        if names.len() == MAX_TIMED_PASSES {
            return None;
        }
        let first = active as u32 * QUERIES + 2 * names.len() as u32;
        names.push(name);
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(first),
            end_of_pass_write_index: Some(first + 1),
        })
    }

    /// Call right after submitting the frame that was recorded since [`Self::begin`].
    pub fn submitted(&mut self, queue: &wgpu::Queue) {
        for slot in &self.slots {
            if slot.state.load(Ordering::Acquire) == COPYING {
                slot.map();
            }
        }
        let Some(slot) = self.active.take().map(|i| &self.slots[i]) else {
            return;
        };
        if slot.names.is_empty() {
            return;
        }
        slot.state.store(DRAWING, Ordering::Release);
        let state = Arc::clone(&slot.state);
        queue.on_submitted_work_done(move || state.store(DRAWN, Ordering::Release));
    }
}

impl Slot {
    fn map(&self) {
        self.state.store(MAPPING, Ordering::Release);
        let state = Arc::clone(&self.state);
        self.read_back
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let next = if result.is_ok() { READY } else { FAILED };
                state.store(next, Ordering::Release);
            });
    }

    fn read(&self, period: f64, into: &mut GpuTimes) {
        let Ok(bytes) = self.read_back.get_mapped_range(..) else {
            return;
        };
        let mut stamps = [0_u64; QUERIES as usize];
        bytemuck::cast_slice_mut(&mut stamps).copy_from_slice(&bytes);
        into.frame = self.frame;
        into.passes.clear();
        let pairs = &stamps.as_chunks::<2>().0[..self.names.len()];
        for (name, &[begin, end]) in self.names.iter().zip(pairs) {
            into.passes.push((name, elapsed(begin, end, period)));
        }
        let valid = || {
            pairs
                .iter()
                .filter(|[b, e]| elapsed(*b, *e, period).is_some())
        };
        let begin = valid().map(|pair| pair[0]).min();
        let end = valid().map(|pair| pair[1]).max();
        into.total = begin.zip(end).and_then(|(b, e)| elapsed(b, e, period));
    }
}

/// `None` for the values drivers report when they could not take a sample.
fn elapsed(begin: u64, end: u64, period: f64) -> Option<Duration> {
    if begin == 0 || end == u64::MAX {
        return None;
    }
    let ticks = end.checked_sub(begin)?;
    Some(Duration::from_nanos((ticks as f64 * period) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_samples_are_not_durations() {
        assert_eq!(elapsed(100, 300, 2.5), Some(Duration::from_nanos(500)));
        assert_eq!(elapsed(300, 100, 1.0), None);
        assert_eq!(elapsed(0, 100, 1.0), None);
        assert_eq!(elapsed(u64::MAX, u64::MAX, 1.0), None);
    }
}
