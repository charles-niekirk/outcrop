# 0005: Single-player runs an in-process server

**Situation.** Version 1 is single-player, but adding multiplayer to a game with shared state means rewriting it.

**Decision.** The simulation runs on its own thread at 20 ticks per second and talks to the client only through messages. In process they share `Arc`s and cost almost nothing. A `serialized` transport encodes every message, and integration tests run in both.

**What follows.** The client predicts movement and edits and accepts corrections, exactly as over a network. A slow tick never drops a frame. A network transport can be added later behind the same traits.
