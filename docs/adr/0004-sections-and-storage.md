# 0004: 32³ sections in fixed-height columns, copy-on-write

**Situation.** Section size trades draw count against the cost of a remesh. Unlimited height makes sky light and generation much harder.

**Decision.** Columns of sixteen 32³ sections, from y −128 to 383, endless horizontally. A section is an `Arc` with a palette and packed indices, and one filled with a single block allocates nothing. Edits use `Arc::make_mut`.

**What follows.** A row of 32 voxels plus one neighbour on each side fits in a `u64`, which the mesher relies on. A mesh or save job can keep its snapshot for as long as it likes while the world changes. Blocks are numbered per loaded registry, so saves store names.
