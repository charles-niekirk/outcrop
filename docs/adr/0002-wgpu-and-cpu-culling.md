# 0002: wgpu 30, culling on the CPU, vertex pulling

**Situation.** One renderer must run on Metal, Vulkan and DX12. Fully GPU-driven drawing would be fastest on paper.

**What wgpu 30 offers** (read in its source on 2026-12-22): on Metal, `draw_indexed_indirect` with a count is a CPU loop over single draws, and `draw_indexed_indirect_count` is an empty function. DX12 supports both. `INDIRECT_FIRST_INSTANCE` exists on Metal and DX12.

**Decision.**
- wgpu is pinned to 30.0.2. `egui-wgpu` 0.38 does not support 31 yet.
- Sections are culled on the CPU: frustum, facing direction, then cave visibility.
- Quads are read from storage buffers in the vertex shader. There are no vertex buffers, and all sections share one index buffer.
- `multi_draw_indexed_indirect` is used where `INDIRECT_FIRST_INSTANCE` exists.

**What follows.** The number of draws matters most on Metal. PR-107 measures recording time with 5,000 visible sections. Above 2 ms, neighbouring sections are grouped into larger draw regions.
