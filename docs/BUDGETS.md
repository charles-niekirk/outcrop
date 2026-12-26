# Performance budgets

How fast Outcrop has to be, and how that is measured. The budgets are those of the
[roadmap](plan/ROADMAP.md#performance-budgets); `benches/budgets.ron` holds the numbers that
`cargo xtask bench` judges by. A test keeps the three in step. **Only the owner may loosen one.**

## Budgets

On the reference machine (M4 Pro, 24 GB), 2560×1440, view radius 16 sections, fixed seed.

| Measure | Budget |
| --- | --- |
| Frame time in the scripted flythrough | p50 at most 8.3 ms, p99 at most 12.5 ms |
| Main-thread CPU per frame | at most 3 ms |
| Meshing one section, with AO and light | at most 200 µs median |
| Full column: generate, features, light | at most 8 ms median on one core |
| New world to full view distance | at most 5 s |
| Tick with 200 mobs | p99 at most 10 ms |
| Block edit to visible | at most 2 frames |
| Process memory | at most 1.5 GB |

The first results, measured at the end of Phase 1, are in `benches/results/` (`phase-1`,
`phase-1-second` for the run right after it, and `phase-1-tick`). Main-thread CPU per frame was
missed: the longest frame took 6.7 and 7.2 ms, and 7 frames of 4,800 took more than 3 ms.

## Commands

```bash
cargo xtask bench flythrough                 # about a minute after the release build
cargo xtask bench flythrough --save NAME     # keep the result in benches/results/NAME.ron
cargo xtask bench flythrough --compare NAME  # and how it differs from that one
cargo xtask bench tick                       # the server; takes --save and --compare too
cargo xtask bench counters                   # the counts of a small scene, as CI checks them
cargo xtask bench counters --update          # after a change that is meant to move them
```

The exit code is not zero when a budget is missed or has no value, and when the game fails or
writes no result. A result is saved also then. Measure with nothing else running: the output
starts with the load of the machine and warns when a build is running.

## What the flythrough does

Seed 1, view distance 16, 2560×1440 off screen, no window. First the time from a new world until
everything in view is there. Then 40 s of flight, 4,800 frames: along a coast to the mountains,
up between the peaks, once round at walking pace, south and down over the lowlands, and east
looking down (`PATH` in `app/outcrop/src/bench.rs`).

It runs twice, in two processes. **Times** come from a live game, paced to 120 frames a second.
**Counts** come from a stepped game, where server, workers and frames take turns, so two runs
count the same in every frame; `every_frame_digest` shows that they did.

| Value | What it is |
| --- | --- |
| `frame_*_ms` | From taking input until the GPU has finished. CPU and GPU work one after the other, which a window does not do, and nothing is presented. The wait for the next frame is not in it. |
| `main_thread_*_ms` | `Game::frame` on the main thread. The budget is per frame, so the longest is judged. |
| `gpu_*_ms` | Timestamps around the render passes. |
| `memory_gb` | macOS: the peak physical footprint of the process that flies, from `/usr/bin/time -l`, which includes GPU memory. Linux: peak resident size (`VmHWM`). Windows: not measured, so the budget fails there. |
| `full_view_s` | From `Game::open` until everything in view is on the screen. |
| `mesh_section_median_us` | Sections with faces around the end of the flight, one at a time on one thread. |
| `column_median_ms` | 256 neighbouring columns, one at a time. No features yet. |
| `allocations_*` | Allocations of the main thread inside `Game::frame`, wgpu's own included. `still` is with nothing new to show. |
| `quad_ratio_ao_light` | Quads with AO and light over quads without, on every surrounded column that the flight saw. [ADR 0003](adr/0003-light-in-quads.md) allows 2.5. **Preliminary**: light only falls straight down until PR-201, and there are no trees until PR-303. |

The longest frames are listed with the part of the frame they spent their time in.

### Times depend on how the machine sleeps

Between frames the game sleeps, as a window that waits for the screen does. The system then
lowers clocks, and that is most of what a frame costs. With the threads that draw spinning
instead, the same build measured a main-thread p50 of 0.11 to 0.12 ms instead of 0.79 to 0.86,
a frame p50 of 1.7 to 1.9 ms instead of 3.7 to 4.1, and longest frames under 0.9 ms instead of 5
to 8 ms. The budgets are judged with sleeping, which is how the game is played.

**Runs differ by up to 10 % in frame p50.** In eight runs on an idle M4 Pro it was either 3.74 to
3.79 ms or 4.01 to 4.11 ms, with the GPU p50 at 2.1 or 2.35 ms: the GPU settles on one of two
clocks. Do not read a change under 10 % in one run as real; compare several. Counts do not have
this problem.

## CI

The Ubuntu job runs `cargo xtask bench counters`: view distance 4, three places, everything
loaded before anything is counted, compared with `benches/results/counters-small.ron`. It checks
no times, and nothing that depends on the number of cores.

## Adding to it

- **A value or counter:** insert it into `record.values` or `record.counters` in
  `app/outcrop/src/bench.rs`. It is printed, saved and compared without anything else. A counter
  must be the same in every run.
- **A budget:** an entry in `benches/budgets.ron` whose `id` is the name of a value, and the same
  words in both tables. While nothing can measure it, give it a `not_yet`.
