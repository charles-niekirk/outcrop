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
| Full column: generate, features, light | at most 8 ms median on one core | |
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
frames wait inside `render`, off the CPU; most of that has gone since, see
[below](#what-the-times-depend-on). Since Phase 1 the frame p50 grew from 3.7 to 4.4 ms, and
memory from 0.51 to 0.66 GB. A tick in which nothing happens takes 24 µs instead of 0.3, which is
the random ticks. The flood of PR-206 (`cargo bench -p outcrop-sim --bench tick -- flood`) has a p99 of 2.4 ms.

The end of Phase 3 is in `phase-3`, `phase-3-second` (right after it) and `phase-3-tick`, from commit
`d03427a` with a change to one line of the report. The first flight began while the load of the checks
before it was still going down. Every budget that can be measured yet is met except main-thread time, now
by CPU time too:

| Flight | Longest main-thread frame, wall | the same, CPU time at most | Frames over 3 ms, of 4,800 | Frame p50 | Frame p99 |
| --- | --- | --- | --- | --- | --- |
| `phase-3` | 16.2 ms | 3.9 ms | 11 | 7.0 ms | 9.4 ms |
| `phase-3-second` | 3.8 ms | 3.8 ms | 2 | 7.1 ms | 9.3 ms |

Since Phase 2 the frame p50 grew from 4.4 to 7.0 ms, mostly on the GPU, and memory from 0.66 to 1.29 GB:
caves and then trees took the quads on the GPU from 0.7 to 8.0 million. The p99 fell from 10.1 to 9.3 ms, as
frames no longer wait behind the workers. The frames with the most CPU time are those that upload close
to the 1 MB that a frame may.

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
| `column_median_ms` | The columns next to where the flight was, one at a time: generating, with the terrain of neighbours that nobody has made yet, and lighting. Without features before PR-303. |
| `light_column_*_ms` | Of that, the light. |
| `allocations_*` | Allocations of the main thread inside `Game::frame`, wgpu's own included. `still` is with nothing new to show. |
| `quad_ratio` | Quads with AO and light over quads without, on every surrounded column that the flight saw. This is what the limit of 2.5 in [ADR 0003](adr/0003-light-in-quads.md) is about. No trees before PR-303. `quad_ratio_ao_only` and `quad_ratio_light_only` are the same with one of the two. In results from before PR-201, `quad_ratio_ao_only` is all there is. |
| `block_edit_frames` | The most frames that any of 200 edits took from the click until its new meshes were in the picture. The frame that takes the click is the first and the one that draws the meshes the last. Half of the edits (`_still`) are made with everything loaded, the other half (`_loading`) 1000 blocks away as soon as the ground there is drawn, while the world around still comes in. They dig and fill up at every phase between two ticks. Only the edit's own sections count. In earlier results all others that waited for the GPU did too, which with caves read up to 6 where the edits took 2. |
| `live_*` | What the game that was timed had drawn. It should be close to the stepped game's counts: a world that falls behind would only look faster. |

The longest frames are listed with the part of the frame they spent their time in.

### What the times depend on

**GPU timing is on while measuring**, and costs something: without it the same build made 77
allocations in a typical frame instead of 92, with a main-thread p50 of 0.73 ms instead of 0.80
to 0.82.

**Sleeping between frames.** The game sleeps, as a window that waits for the screen does. With
the threads that draw spinning instead, the same build had a main-thread p50 of 0.10 ms instead
of 0.80, and a frame p50 of 1.8 ms instead of 3.7. The budgets are judged with sleeping.

**The long frames** came from the workers. With one per core less two, all as important to macOS
as the main thread, a burst of jobs held the cores while a frame waited for the driver or for the
GPU's answer. Since all workers but the first run a little behind (`outcrop-jobs/src/priority.rs`),
that has all but gone. Not on Windows, where the workers stay level: below normal they stalled
loading in CI. On the M4 Pro, two flights for the first and last line and three for the
others; "waits" are frames of 4,800 with more than 3 ms that neither the main thread nor the GPU
accounts for:

| | Frame p50 | p95 | p99 | GPU p50 | Waits | Main thread over 3 ms, and longest |
| --- | --- | --- | --- | --- | --- | --- |
| `main` before | 4.17, 4.19 ms | 7.1, 7.5 ms | 10.7, 10.9 ms | 2.46 ms | 252, 270 | 1 and 7 frames, 6.5 and 7.3 ms |
| `main` after | 4.14 to 4.18 ms | 5.7 ms | 6.4 to 6.6 ms | 2.46 ms | 0, 1, not counted | 0 to 1 frames, 2.6 to 6.1 ms |
| with the caves of PR-302 before | 6.22 to 6.48 ms | 8.6 to 9.1 ms | 15.4 to 15.5 ms | 4.16 to 4.41 ms | 176 to 206 | 4 to 9 frames, 3.7 to 9.1 ms |
| with the caves of PR-302 after | 6.63, 6.64 ms | 8.3, 8.4 ms | 9.0 ms | 4.63, 4.67 ms | 1, 2 | 3 and 8 frames, 3.3 and 3.5 ms |

PR-302 as merged (`9f97d42`), three flights, with one of `main` before it between them: p50 6.5, 6.5 and
6.9 ms (`main` 4.6), p99 9.6, 9.2 and 8.9 ms (7.6). The main thread took more than 3 ms in 15, 11 and
8 frames (3), 7.0, 4.7 and 3.9 ms at most (13.5), of which at most 3.1, 3.3 and 3.4 ms were CPU time
(2.5). So the 3 ms are missed by CPU time too since the caves, by up to 0.4 ms. The PR's own flights had
single frames of 10 to 19 ms, waiting inside `render`; so did this one of `main`.

What exactly the frame waited for was not traced. Spinning instead of sleeping between frames also
made the long frames go away, when that was tried. The one long frame that is left in two of the
three flights of `main` waits off the CPU inside `render` as before; with caves most of what is
left is CPU time.

**With the trees and plants of PR-303**, four flights, and one of `main` (`0490ef1`) right before the
last of them. The load was 2.6 to 6.9 on 14 cores at their starts. Two more flights are left out, as
another session compiled and tested during them:

| | Frame p50 | p99 | GPU p50 | Main thread over 3 ms, longest, and most CPU time | Memory | Column |
| --- | --- | --- | --- | --- | --- | --- |
| `main` | 6.64 ms | 9.08 ms | 4.66 ms | 18 frames, 16.4 ms, 3.6 ms | 1.11 GB | 1.39 ms |
| PR-303 | 6.76 to 7.11 ms | 9.5 to 9.8 ms | 5.00 to 5.30 ms | 14 to 32 frames, 4.2 to 18.2 ms, 3.2 to 4.6 ms | 1.29 to 1.30 GB | 2.02 to 2.12 ms |

The 3 ms are missed in all of them. The 16.4 and 18.2 ms were single frames, mostly off the CPU inside
`render`. Why was not traced. The flight meshes 29.4 million quads instead of 24.4 and ends with 8.0
million on the GPU instead of 6.4.

**The GPU's clock.** With caves the GPU p50 is 0.2 to 0.5 ms higher since, and that is its clock
and not more work. macOS chooses the clock by itself: in the flights with the long waits the GPU
was at its lowest step, 338 MHz, for 76 to 78 % of its busy time, and without them for 85 to 91 %.
Clock times busy time stayed the same within 5 %. On `main` it is at the lowest step all the time,
before and after.

**A busy machine.** With 14 other threads that never rest, one per core, an edit is still there
after 2 frames at most and a new world after 0.90 to 0.97 s, as before. For the edits that takes
the first worker, which is not behind: without it 1 edit in 10 took at least 4 or 5 frames and the
slowest 12. The frames themselves suffer from such a load either way (p99 20 ms).

**Runs differ.** In eight runs of one build on an idle M4 Pro the frame p50 was either 3.74 to
3.79 ms or 4.01 to 4.11 ms, with the GPU p50 at about 2.1 or 2.35 ms: probably two GPU clocks,
which was not measured then. Do not read a change under 10 % in one run as real; compare several.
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
