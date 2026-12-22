# Architecture decisions

One page each: the situation, the decision, what follows from it. A decision is changed by a new page that replaces the old one.

| # | Decision |
| --- | --- |
| [0001](0001-crates-and-contracts.md) | Many small crates, with two contract crates |
| [0002](0002-wgpu-and-cpu-culling.md) | wgpu 30, culling on the CPU, vertex pulling |
| [0003](0003-light-in-quads.md) | Light and ambient occlusion are baked into quads |
| [0004](0004-sections-and-storage.md) | 32³ sections in fixed-height columns, copy-on-write |
| [0005](0005-in-process-server.md) | Single-player runs an in-process server |
