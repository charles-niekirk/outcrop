# 0003: Light and ambient occlusion are baked into quads

**Situation.** Merging equal faces keeps quad counts low, but smooth light gives each corner its own value.

**Decision.** A quad is 12 bytes and carries four AO values and four corner light values. Faces merge only when their texture, tint, AO and light are all equal. Most surfaces lie in full sky light, so they still merge. Sky and block light stay separate and are combined in the shader.

**What follows.** A light change remeshes the section. The time of day does not.

**Fallback.** If PR-105 finds more than 2.5 times as many quads on real terrain as without AO and light, light moves to a per-section GPU buffer that the fragment shader reads. That needs a new decision page.

**Measured.** On generated terrain without trees, AO and light together give 1.80 times the quads, AO alone 1.79 and light alone 1.01 (PR-201, `quad_ratio` in `cargo xtask bench flythrough`). To be measured again with the forests of PR-303.
