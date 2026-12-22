# Outcrop: conventions for every session

Outcrop is a performance-first block sandbox in Rust on wgpu. Read this file, then your brief in `docs/plan/prs/PR-<id>.md`. The roadmap is `docs/plan/ROADMAP.md`, the process is `docs/plan/ORCHESTRATION.md`, and the reasons behind the design are in `docs/adr/`.

## Commands

```bash
cargo xtask check                      # fmt, clippy, tests, licences side by side. Before every push
cargo xtask check --fix                # the same, reformatting first
cargo run -p outcrop                   # the game
cargo run -p outcrop -- --headless --screenshot out/shot.png --size 1280x720
OUTCROP_GOLDEN=update cargo test -p outcrop-render <test>   # rewrite a golden image, then look at it
```

## Crates

| Crate | Role | May depend on |
| --- | --- | --- |
| `outcrop-types` | **Contract.** Ids, coordinates, directions, time, items, errors | nothing of ours |
| `outcrop-world` | Sections, light, columns, raycast, light engine | types, content |
| `outcrop-protocol` | **Contract.** Messages, transports, `WorldStore`, `ColumnGenerator` | types, world |
| `outcrop-content` | RON packs to registries | types |
| `outcrop-jobs` | Prioritised worker pool | nothing of ours |
| `outcrop-physics` | Box against voxels, shared by client and sim | types, world, content |
| `outcrop-worldgen` | Terrain | types, world, content, protocol |
| `outcrop-save` | redb storage | types, world, content, protocol |
| `outcrop-sim` | The server | all of the above |
| `outcrop-mesh` | Section to quads. No GPU | types, world, content |
| `outcrop-render` | wgpu. The only crate that names wgpu | types, content, mesh, ui |
| `outcrop-ui` | Widgets and screens to draw lists | types, content, protocol |
| `outcrop-audio` | kira | types, content |
| `outcrop-client` | Input, prediction, client world | everything except worldgen and save |
| `app/outcrop` | Binary: puts it together | everything |

## Rules that hold the design together

1. **Client and sim share no mutable state.** Only `ClientMsg` and `ServerMsg` cross. In-process messages share `Arc`s. Integration tests run in both the `local` and the `serialized` transport.
2. **Sections are copy-on-write.** Edit through `Arc::make_mut`. Meshing, lighting and saving read snapshots, without locks.
3. **Nothing blocks the main thread or the sim thread.** Heavy work goes to `outcrop-jobs`. Files belong to the I/O thread. No lock is held across a send or a job.
4. **No allocation per frame or per tick in hot paths** once warm. Reuse scratch buffers.
5. **Worldgen is a pure function of seed and position.** Only `+ - * /`, `sqrt`, `floor` and `libm`. Never `sin`, `powf`, `exp` or `mul_add` from std: they differ between systems. The same goes for anything painted by `xtask`.
6. **Content is data.** Code asks for properties and behaviours and never names a block, item or mob. Tests may.
7. **Input is actions, not keys.** Every screen works with focus navigation alone.
8. **World positions are `f64` or integers.** Subtract the camera before converting to `f32`.
9. **Light channels stay separate** (sky, block), so the time of day never causes a remesh.

Conventions: +Y up, +X east, +Z south. Yaw 0 looks to -Z and grows towards +X. Per-voxel arrays are in `LocalPos` order (`y`, `z`, `x`). Faces use `Direction`'s numbering everywhere.

## Contracts

`outcrop-types` and `outcrop-protocol` change **by addition only**: new items, new enum variants at the end. Never rename, remove or reorder. Keep additions small and list them in the PR.

## Dependencies

- Shared versions live in the root `Cargo.toml`. Use `dep.workspace = true`. Look up new versions with `cargo info`, never from memory, and check the licence with `cargo deny check`.
- wgpu, egui and bevy_ecs are pinned exactly. Bumping one is its own PR. wgpu stays on 30 until `egui-wgpu` supports 31.
- **Their APIs are newer than your memory.** Read the pinned source in `~/.cargo/registry/src/*/` before using one.
- `Cargo.lock` is never merged by hand: take `main`'s, build, commit.

## Code

- Edition 2024, default rustfmt, clippy without warnings.
- Libraries return `outcrop_types::Result` across crate borders, or a `thiserror` enum of their own. `anyhow` only in `app` and `xtask`. No `unwrap` or `expect` outside tests unless it states an invariant.
- Bytes from disk, packs or the network never cause a panic or an unbounded allocation.
- `unsafe` is denied. Where a measurement justifies it, allow it on that item, with a `SAFETY` comment and a test.
- Logging through `tracing`, never `println!` outside `xtask`. No logging inside per-voxel loops.
- Comments explain why, not what.

## Tests

- Property tests against a simple, slow reference for storage, light, meshing and inventory.
- Golden images through `outcrop_render::testing`. Compared on Ubuntu in CI only; everywhere else tests still render, and validation errors fail them.
- Tests use temporary directories, never real worlds or settings, and never the network.
- Keep each test under a few seconds. Timings belong in benches, not in tests.
- Performance claims in a PR come with numbers, the command, and what else the machine was doing.

## Originality

All art, sounds, names and creatures are our own. Do not copy, trace, recolour or imitate Mojang's assets, and do not use "Minecraft" or "craft" in names. Assets in `assets/base` are CC0.

## Workflow

1. Work in your own worktree on `pr/<id>-<slug>`, inside your owned paths.
2. Add tests, run `cargo xtask check` until it passes, look at your own screenshots.
3. Push, and open the PR with `.github/pull_request_template.md`. Be exact about what you did not verify.
4. Do not merge. The orchestrator reviews and squash-merges.
5. If `main` moves, rebase and run the checks again.
6. Anything out of scope becomes one line in `docs/BACKLOG.md`.

## Local notes

The reference Mac has Homebrew Rust 1.100 without rustup, so `rust-toolchain.toml` only acts in CI. `cargo xtask check` builds twice at once with half the cores each; set `CARGO_BUILD_JOBS` to lower that further. Don't run `cargo clean` in the main checkout while workers are running.
