# 0001: Many small crates, with two contract crates

**Situation.** Several sessions build different parts at once. They need fixed interfaces and few shared files.

**Decision.** One crate per area, each owned by one PR at a time. `outcrop-types` holds plain types. `outcrop-protocol` holds messages and the `WorldStore`, `ColumnGenerator` and transport traits. Both change by addition only.

The messages carry sections and columns, so `outcrop-protocol` sits above `outcrop-world`. Putting them in `outcrop-types` would have made a dependency cycle, or forced a second copy of the section type.

**What follows.** Crates build in parallel, and simulation, meshing and generation are tested without a GPU. Shared dependencies are declared in the root `Cargo.toml` before they are used.
