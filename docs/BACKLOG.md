# Backlog

Ideas and small problems found along the way, one or two lines each. Nothing here is scheduled.

- Move to wgpu 31 once `egui-wgpu` supports it.
- Logs lying along x or z need their side textures rotated in the face; quads carry no UV rotation.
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
- The overlay's memory is the resident size, which on macOS leaves out GPU memory (82 of 456 MB). The physical footprint needs `proc_pid_rusage`, so `unsafe` or another dependency.
- PR-205: seen from above, shallow water is grey and its bottom shows as hard contour lines, see `demos/phase-1.ron`. Water needs colour by depth.
- PR-601: in the long main-thread frames of a flight the thread is off the CPU inside `render`, cause unknown; they disappear when spinning between frames (PR-110, `docs/BUDGETS.md`). Sleeping, the main thread also ran at about 1.0 GHz against 4.5 GHz spinning, with the same instructions but twice the cycles, so clocks are not all of the difference (measured by PR-110's reviewer, not repeated). Try QoS classes and frame pacing.
- PR-601: frame p50 of the flythrough takes one of two values 10% apart between runs, which hides smaller changes (PR-110).
- PR-602: `cargo xtask bench flythrough` has no memory number on Windows, so the memory budget fails there, and it has no CPU time of the main thread.
- The camera uses the system's `sin_cos` (`outcrop-render/src/camera.rs`), so another libm could move a section across the edge of the view and change a counter of the small scene in CI (PR-110).
- PR-208: cave culling lets the walk leave the camera's section through every face (`outcrop-render/src/terrain/cull.rs`). Flooding from the eye's block would hide more when the eye is in a small cave.
- On the M4, two renders of the same frame can differ by 1 in one channel of a pixel. A test that compares frames exactly has to redraw before it calls that a difference (`outcrop-client/tests/culling.rs`, PR-208).
- PR-208 (for PR-601): a visibility walk costs about 0.3 ms of main-thread CPU on the flythrough. It rests while it finds little, so open ground pays it in 1 frame of 20. Measure again after PR-302, when caves make it walk in every frame.
- Single pixels show through hairline seams between quads of the terrain, with cave culling off too; with it on, such a pixel can show sky where it showed rock behind the seam (review of PR-208: 4 or 5 in 29,000 random poses).
- An edit that opens or closes a very large space lights it on the sim thread: up to 3.9 ms for a void of 31×31 over the full height, the largest there can be (`LightUpdater`, PR-201). A flood over some number of voxels could go to a job and arrive a tick later.
- PR-205: stairs collide as if they all rose towards the north (`boxes_of` in `outcrop-physics/src/world.rs`): take the facing from the state, and give the content pack a way to say a block's boxes if more shapes come.
- PR-406: the client ignores `GameModeChanged` for anything but flying, and nothing sends it yet.
- PR-406: the server judges each move of a walker by itself (`is_possible_move`), so a dishonest client can fly on foot. It has to know the velocity, or the time since the ground, before survival.
- PR-406: a player whose flight is forbidden while inside a block stays stuck in it. The server has to put them somewhere free.
- Saved worlds only grow: redb keeps freed pages for reuse, and nothing calls `Database::compact` (PR-207).
- A player comes back where they were, but the protocol's `Welcome` does not say whether they were flying, so the client's default applies (PR-207, with PR-202).
- Biomes are saved as raw ids (`outcrop-save/src/format.rs`), unlike blocks. PR-301 needs a name table for them once packs can reorder biomes.
