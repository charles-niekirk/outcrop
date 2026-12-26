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
- PR-110: a few main-thread frames of a fast flight still take 4 to 14 ms (PR-109: 1 to 5 of 2,580 over 3 ms). Mostly the time goes inside `render` with nothing uploaded; the longest in one run was in reading messages (12.9 ms), in another in meshing (5.2 ms). The cause is unknown. Waiting for the lock of `JobPool`, which caused most long frames before, is no longer the main one.
- A column that comes back after it was unloaded has its neighbours meshed again although their meshes are usually still right (`outcrop-client/src/world.rs`). Matters only for players who go back and forth at the edge.
- PR-201, PR-207: scripts wait only for server jobs of the kind "generate" (`Stepped` in `app/outcrop/src/host.rs`). `JobPool` counts per kind only, so another kind of server job, such as light or saving, would make scripts unrepeatable without any error. Wait for that kind too, or let `Sim` say whether it has jobs out.
- The overlay's memory is the resident size, which on macOS leaves out GPU memory (82 of 456 MB). The physical footprint needs `proc_pid_rusage`, so `unsafe` or another dependency.
- PR-205: seen from above, shallow water is grey and its bottom shows as hard contour lines, see `demos/phase-1.ron`. Water needs colour by depth.
- PR-601: the long main-thread frames of a flight and most of its frame time seem to come from power management: spinning between frames instead of sleeping, the longest fell from 5–8 ms to under 0.9 ms and the main-thread p50 from 0.8 to 0.12 ms (PR-110, `docs/BUDGETS.md`). Try QoS classes and frame pacing.
- PR-601: frame p50 of the flythrough takes one of two values 10% apart between runs, which hides smaller changes (PR-110).
- PR-602: `cargo xtask bench flythrough` has no memory number on Windows, so the memory budget fails there.
