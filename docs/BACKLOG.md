# Backlog

Ideas and small problems found along the way, one or two lines each. Nothing here is scheduled.

- Move to wgpu 31 once `egui-wgpu` supports it.
- Logs lying along x or z need their side textures rotated in the face; quads carry no UV rotation.
- PR-207: nothing calls `Section::compact` on the sim's live sections. If only the I/O copy is compacted, an edited section never shrinks in memory.
- Remove `TestPattern` and its golden image from `outcrop-render`: since PR-103 the app draws `DebugBoxes` through `Renderer`.
- PR-305 may replace the overlay's bitmap font (`outcrop-render/src/overlay/font.txt`) or reuse it for the game UI.
- A `Lost` surface is only reconfigured (`outcrop-render/src/surface.rs`), while wgpu 30 says to recreate it through `Instance::create_surface`. Device loss is not handled either.
- Very rough ground leaves a few small floating rocks (`outcrop-worldgen`, PR-106): up to 6 pieces in the 1024×1024 block areas checked. PR-301 can drop them or keep them as a feature.
- PR-301: sand depends on height only (`outcrop-worldgen/src/surface.rs`), so on seed 1 19% of sand tops are more than 16 blocks from water. Biome or distance rules should decide.
- PR-303: the lock of the stage cache (`outcrop-worldgen/src/cache.rs`) took about 8.5 µs per call when 8 threads read the same nine columns. Measure it once features read their neighbours.
- PR-303: AO and light cost 2.35× the quads at 1/100 trees per block of ground, 2.54× at 1/45 and 2.83× at 1/20 (synthetic hills). Dense forest passes ADR 0003's 2.5× limit: measure again on real terrain and forests.
- A client dismissed while its channel is full sees the connection close without the reason (`outcrop-sim/src/session.rs`). Matters once there is a network transport.
- `Image::load_png` (`outcrop-render/src/image.rs`) allocates whatever size the PNG header claims. Only tests call it; block textures have their own reader (PR-107).
- PR-601: 6 million drawn quads take 14 ms of GPU time on an M4 Pro (PR-107's synthetic scene), against about 1 ms for generated terrain at radius 16. Look there if forests or view distance raise the quad count.
- PR-205: translucent draws go page by page with depth writes on (`outcrop-render/src/terrain/mod.rs`), so once a second page of quads exists, near water in the first can hide far water in the second.
- The 1×1 mip level of a cutout texture always ends up opaque, even at 20% coverage (`coverage_scale` in `outcrop-render/src/terrain/textures.rs` never considers covering no pixel). Leaves are fine; decide with the first thin plants.
- PR-110: `JobPool::spawn` sometimes keeps the main thread waiting for its lock for 3 to 6 ms, about once in two seconds of fast flight, probably because the system has paused the worker that holds it (PR-109). `parking_lot` and a higher priority for the main thread changed nothing; with 8 workers instead of 12, 7 frames of a 25 s flight took over 3 ms instead of 23 (one run each), and loading was as fast. Measure the default number of workers, or hand jobs over without a lock.
- A column that comes back after it was unloaded has its neighbours meshed again although their meshes are usually still right (`outcrop-client/src/world.rs`). Matters only for players who go back and forth at the edge.
- Scripts wait for the server's jobs by the name of their kind, "generate" (`app/outcrop/src/host.rs`). A way to ask `JobPool` or `Sim` whether anything is left would be cleaner.
- The overlay's memory is the resident size, which on macOS leaves out GPU memory (82 of 456 MB). The physical footprint needs `proc_pid_rusage`, so `unsafe` or another dependency.
- PR-205: seen from above, shallow water is grey and its bottom shows as hard contour lines, see `demos/phase-1.ron`. Water needs colour by depth.
