# Performance budgets

How fast Outcrop has to be, and how that is measured. The budgets are those of the
[roadmap](plan/ROADMAP.md#performance-budgets); `benches/budgets.ron` holds the numbers that
`cargo xtask bench` judges by. A test keeps the three in step. **Only the owner may loosen one.**

## Budgets

On the reference machine (M4 Pro, 24 GB), 2560×1440, view radius 16 sections, fixed seed.

| Measure | Budget | Still preliminary |
| --- | --- | --- |
| Frame time in the scripted flythrough | p50 at most 8.3 ms, p99 at most 12.5 ms | |
| Main-thread CPU per frame | at most 3 ms | |
| Meshing one section, with AO and light | at most 200 µs median | Yes: light does not vary, see below |
| Full column: generate, features, light | at most 8 ms median on one core | Yes: no features, and no light is computed |
| New world to full view distance | at most 5 s | |
| Tick with 200 mobs | p99 at most 10 ms | |
| Block edit to visible | at most 2 frames | |
| Process memory | at most 1.5 GB | |

Until PR-201 there is no light engine: every column has full sky light everywhere.

**For the owner to decide: what the 3 ms of main-thread CPU means.** It can be read as the time
the main thread takes (wall time) or as the time it runs on a processor (CPU time). Both are
reported. Until that is decided the budget is judged by wall time, the stricter of the two.

The first results, measured at the end of Phase 1, are in `benches/results/` (`phase-1`,
`phase-1-second` for the run right after it, and `phase-1-tick`). Main-thread CPU per frame was
missed: the longest frame took 6.7 and 7.2 ms, and 7 frames of 4,800 took more than 3 ms.

The first results, measured at the end of Phase 1, are in `benches/results/` (`phase-1`,
`phase-1-second` for the run right after it, and `phase-1-tick`). Main-thread time per frame was
missed: the longest frame took 5.9 and 3.9 ms of wall time (1.8 ms of CPU time at most), and 3 and
2 frames of 4,800 took more than 3 ms.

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
| `main_thread_wall_*_ms` | How long `Game::frame` took on the main thread, waiting included. The budget is per frame, so the longest is judged. |
| `main_thread_cpu_*_ms` | How long the main thread ran on a processor in that time (its CPU clock). Not on Windows. |
| `gpu_*_ms` | Timestamps around the render passes. |
| `memory_gb` | macOS: the peak physical footprint of the process that flies, from `/usr/bin/time -l`, which includes GPU memory. Linux: peak resident size (`VmHWM`). Windows: not measured, so the budget fails there. |
| `full_view_s` | From `Game::open` until everything in view is on the screen. |
| `mesh_section_median_us` | Sections with faces around the end of the flight, one at a time on one thread. |
| `column_median_ms` | The columns next to where the flight was, one at a time. No features, and no light is computed. |
| `allocations_*` | Allocations of the main thread inside `Game::frame`, wgpu's own included. `still` is with nothing new to show. |
| `quad_ratio_ao_only` | Quads with AO and light over quads without, on every surrounded column that the flight saw. **AO only: light is uniform until PR-201**, so the number says nothing about what light costs, which is what [ADR 0003](adr/0003-light-in-quads.md)'s limit of 2.5 and its fallback are about. `terrain_quads_with_light_only` equals `terrain_quads_without` for that reason. No trees until PR-303. |
| `live_*` | What the game that was timed had drawn. It should be close to the stepped game's counts: a world that falls behind would only look faster. |

The longest frames are listed with the part of the frame they spent their time in.

### What the times depend on

**GPU timing is on while measuring**, and costs something: without it the same build made 77
allocations in a typical frame instead of 92, with a main-thread p50 of 0.73 ms instead of 0.80
to 0.82.

**Sleeping between frames.** The game sleeps, as a window that waits for the screen does. With
the threads that draw spinning instead, the same build had a main-thread p50 of 0.10 ms instead
of 0.80, and a frame p50 of 1.8 ms instead of 3.7. The budgets are judged with sleeping.

**The long frames.** In the frames over 3 ms the main thread was off the CPU for most of the
time, inside `render`: no frame had more than 1.8 ms of CPU time, against 4 to 8 ms of wall time
in the longest. The cause is unknown. They disappear when spinning (longest 0.5 to 0.9 ms), which
shows a link and not a cause.

**Runs differ.** In eight runs of one build on an idle M4 Pro the frame p50 was either 3.74 to
3.79 ms or 4.01 to 4.11 ms, with the GPU p50 at about 2.1 or 2.35 ms: probably two GPU clocks,
which was not measured. Do not read a change under 10 % in one run as real; compare several.
Counts do not have this problem.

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
