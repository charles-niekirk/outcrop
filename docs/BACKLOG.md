# Backlog

Ideas and small problems found along the way, one or two lines each. Nothing here is scheduled.

- Move to wgpu 31 once `egui-wgpu` supports it.
- Logs lying along x or z need their side textures rotated in the face; quads carry no UV rotation.
- PR-207: nothing calls `Section::compact` on the sim's live sections. If only the I/O copy is compacted, an edited section never shrinks in memory.
- Remove `TestPattern` and its golden image from `outcrop-render`: since PR-103 the app draws `DebugBoxes` through `Renderer`.
- PR-305 may replace the overlay's bitmap font (`outcrop-render/src/overlay/font.txt`) or reuse it for the game UI.
