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
| Meshing one section, with AO and light | at most 200 µs median | |
| Full column: generate, features, light | at most 8 ms median on one core | Yes: no features |
| New world to full view distance | at most 5 s | |
| Tick with 200 mobs | p99 at most 10 ms | |
| Block edit to visible | at most 2 frames | |
| Process memory | at most 1.5 GB | |

Results saved before PR-201 are from a game without a light engine, where every column had full
sky light everywhere.

**For the owner to decide: what the 3 ms of main-thread CPU means.** It can be read as the time
the main thread takes (wall time) or as the time it runs on a processor (CPU time). Both are
reported. Until that is decided the budget is judged by wall time, the stricter of the two.

The first results, measured at the end of Phase 1, are in `benches/results/` (`phase-1`,
`phase-1-second` for the run right after it, and `phase-1-tick`). Main-thread time per frame was
missed: the longest frame took 5.9 and 3.9 ms of wall time (1.8 ms of CPU time at most), and 3 and
2 frames of 4,800 took more than 3 ms. Two later runs of the same code gave 5.5 and 6.4 ms, with 2
and 7 such frames and at most 1.9 ms of CPU time.

The end of Phase 2 is in `phase-2`, `phase-2-second` (right after it) and `phase-2-tick`, all from
commit `51339da`. Every budget that can be measured yet is met except main-thread time, by wall
time. Five flights, the first three right after a build and so on a busier machine; the last two are
the saved ones. A system malware scan took one of the 14 cores before and probably during those.

| Flight | Longest main-thread frame, wall | the same, CPU time at most | Frames over 3 ms, of 4,800 | Frame p50 | Frame p99 |
| --- | --- | --- | --- | --- | --- |
| 1 | 9.9 ms | 2.4 ms | 7 | 4.6 ms | 10.4 ms |
| 2 | 8.4 ms | 2.6 ms | 2 | 4.7 ms | 10.3 ms |
| 3 | 6.5 ms | 2.2 ms | 4 | 4.4 ms | 10.3 ms |
| `phase-2` | 8.7 ms | 2.4 ms | 10 | 4.4 ms | 10.1 ms |
| `phase-2-second` | 34.2 ms | 2.3 ms | 6 | 4.3 ms | 10.6 ms |

The 34 ms were one frame 0.12 s into the flight, with 1.3 ms of CPU time. As in Phase 1, the long
frames wait inside `render`, off the CPU, for a reason not yet known (PR-601). Since Phase 1 the
frame p50 grew from 3.7 to 4.4 ms, and memory from 0.51 to 0.66 GB. A tick in which nothing happens
takes 24 µs instead of 0.3, which is the random ticks. The flood of PR-206
(`cargo bench -p outcrop-sim --bench tick -- flood`) has a p99 of 2.4 ms.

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
looking down (`PATH` in `app/outcrop/src/bench.rs`). After it, 200 edits near the ground.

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
| `column_median_ms` | The columns next to where the flight was, one at a time: generating and lighting. No features yet. |
| `light_column_*_ms` | Of that, the light. |
| `allocations_*` | Allocations of the main thread inside `Game::frame`, wgpu's own included. `still` is with nothing new to show. |
| `quad_ratio` | Quads with AO and light over quads without, on every surrounded column that the flight saw. This is what the limit of 2.5 in [ADR 0003](adr/0003-light-in-quads.md) is about. No trees until PR-303. `quad_ratio_ao_only` and `quad_ratio_light_only` are the same with one of the two. In results from before PR-201, `quad_ratio_ao_only` is all there is. |
| `block_edit_frames` | The most frames that any of 200 edits took from the click until its new meshes were in the picture. The frame that takes the click is the first and the one that draws the meshes the last. Half of the edits (`_still`) are made with everything loaded, the other half (`_loading`) 1000 blocks away as soon as the ground there is drawn, while the world around still comes in. They dig and fill up at every phase between two ticks. |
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
