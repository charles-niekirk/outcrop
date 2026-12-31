# Roadmap

Outcrop v0.1.0 in six phases after the bootstrap. Each PR has a brief in [`prs/`](prs/). How the work is run is in [`ORCHESTRATION.md`](ORCHESTRATION.md), and the speed targets are at the end of this page.

**Model:** O = Opus 5.6 (`claude-opus-5-6`), S = Sonnet 5.6 (`claude-sonnet-5-6`). **Status:** blank, `in progress`, `merged`. The orchestrator keeps it current.

## Phase 1: Fly through an endless world

| PR | Scope | Depends | Model | Status |
| --- | --- | --- | --- | --- |
| [101](prs/PR-101.md) | Bit-packed sections, heightmaps, raycast | P0 | **O** | merged |
| [102](prs/PR-102.md) | Content packs and registries | P0 | **S** | merged |
| [103](prs/PR-103.md) | Renderer foundation | P0 | **O** | merged |
| [104](prs/PR-104.md) | Procedural texture painter | P0 | **S** | merged |
| [105](prs/PR-105.md) | Binary greedy mesher | 101, 102 | **O** | merged |
| [106](prs/PR-106.md) | Deterministic terrain | 101, 102 | **O** | merged |
| [107](prs/PR-107.md) | Terrain renderer | 103, 104, 105 | **O** | merged |
| [108](prs/PR-108.md) | Server thread, transports and job pool | 101, 106 | **O** | merged |
| [109](prs/PR-109.md) | Playable client: fly around | 107, 108 | **O** | merged |
| [110](prs/PR-110.md) | Benchmark and budgets | 109 | **S** | merged |

**Demo:** Fly in one direction for several minutes over textured terrain, with stable memory and no hitches.

## Phase 2: Touch the world

| PR | Scope | Depends | Model | Status |
| --- | --- | --- | --- | --- |
| [201](prs/PR-201.md) | Sky and block light | P1 | **O** | merged |
| [202](prs/PR-202.md) | Movement and collision | P1 | **S** | merged |
| [203](prs/PR-203.md) | Breaking and placing blocks | 201, 202 | **O** | merged |
| [204](prs/PR-204.md) | Day/night cycle and sky | 201 | **S** | merged |
| [205](prs/PR-205.md) | Non-cube shapes and water | 201 | **O** | merged |
| [206](prs/PR-206.md) | Falling blocks and fluids | 203 | **O** | merged |
| [207](prs/PR-207.md) | Saving and loading worlds | P1 | **S** | merged |
| [208](prs/PR-208.md) | Cave culling | P1 | **S** | merged |
| [209](prs/PR-209.md) | Stairs that join at corners | 205, 206 | **O** | merged |

**Demo:** Dig a cave, light it with torches, flood it, drop sand into it, watch night fall, quit and reload.

## Phase 3: A world worth exploring

| PR | Scope | Depends | Model | Status |
| --- | --- | --- | --- | --- |
| [301](prs/PR-301.md) | Biomes and surface rules | P2 | **O** | merged |
| [302](prs/PR-302.md) | Caves, ores and lava | 301 | **S** | merged |
| [303](prs/PR-303.md) | Trees, plants and small structures | 302, 304 | **O** | merged |
| [304](prs/PR-304.md) | Full block set and animated textures | 301 | **S** | merged |
| [305](prs/PR-305.md) | Pixel UI toolkit | P2 | **O** | merged |
| [306](prs/PR-306.md) | Menus and settings | 305, 307 | **S** | merged |
| [307](prs/PR-307.md) | Sound effects and ambience | P2 | **S** | merged |

**Order:** 301, 305 and 307 first, which share no files. Then 302, 304 and 306, and 303 last.

**Demo:** Create a world from the menu, walk through every biome, find a cave with ore.

## Phase 4: Survive

| PR | Scope | Depends | Model | Status |
| --- | --- | --- | --- | --- |
| [401](prs/PR-401.md) | Items and inventory | P3 | **O** | |
| [402](prs/PR-402.md) | Hotbar and inventory screens | 401 | **S** | |
| [403](prs/PR-403.md) | Crafting | 402 | **S** | |
| [404](prs/PR-404.md) | Mining, tools and drops | 401 | **S** | |
| [405](prs/PR-405.md) | Chests and furnaces | 402, 403 | **O** | |
| [406](prs/PR-406.md) | Health, hunger and game modes | 401 | **S** | |

**Order:** 401 alone, then 402, 404 and 406 side by side, 403 once 402 is merged, and 405 last.

**Demo:** From an empty inventory, make wooden, stone and iron tools, smelt ore, store it, die and recover the items.

## Phase 5: Life

| PR | Scope | Depends | Model | Status |
| --- | --- | --- | --- | --- |
| [501](prs/PR-501.md) | Entity framework | P4 | **O** | |
| [502](prs/PR-502.md) | Entity models and animation | 501 | **S** | |
| [503](prs/PR-503.md) | Behaviour and pathfinding | 501 | **O** | |
| [504](prs/PR-504.md) | Boar, goat and grouse | 502, 503 | **S** | |
| [505](prs/PR-505.md) | Shambler, spitter and crawler | 502, 503 | **S** | |
| [506](prs/PR-506.md) | Particles and feedback | 502 | **S** | |

**Demo:** Survive three nights on hunted and cooked food. The tick budget holds with 200 mobs.

## Phase 6: v0.1.0

| PR | Scope | Depends | Model | Status |
| --- | --- | --- | --- | --- |
| [601](prs/PR-601.md) | Performance pass and presets | P5 | **O** | |
| [602](prs/PR-602.md) | Controllers and Steam Deck | 601 | **S** | |
| [603](prs/PR-603.md) | User content packs | 601 | **S** | |
| [604](prs/PR-604.md) | Fuzzing, soak and recovery | 601 | **S** | |
| [605](prs/PR-605.md) | Release builds | 601 | **S** | |
| [606](prs/PR-606.md) | Documentation | 602, 603 | **S** | |

**Demo:** A downloaded build starts on each system, and all budgets pass on the reference Mac.

43 PRs: 19 on Opus, 24 on Sonnet.

## v1 content

- **Blocks (about 60):** solid, gravity (sand, gravel), liquid (water, lava), transparent (glass, ice, leaves), plants, shaped (slab, stairs, torch), light-emitting, interactive (workbench, furnace, chest), ores.
- **Biomes (6):** plains, forest, desert, snowy taiga, mountains, ocean with beaches.
- **Mobs:** boar, goat and grouse; shambler (melee), spitter (ranged), crawler (climbs, lives in caves).

## Performance budgets

On the reference machine (M4 Pro, 24 GB), 2560×1440, view radius 16 sections, fixed seed. **Only the owner may loosen one.**

| Measure | Budget |
| --- | --- |
| Frame time in the scripted flythrough | p50 at most 8.3 ms, p99 at most 12.5 ms |
| Main-thread CPU per frame | at most 3 ms |
| Meshing one section, with AO and light | at most 200 µs median |
| Full column: generate, features, light | at most 8 ms median on one core |
| New world to full view distance | at most 5 s |
| Tick with 200 mobs | p99 at most 10 ms |
| Block edit to visible | at most 2 frames |
| Process memory | at most 1.5 GB |

60 fps on five-year-old integrated graphics is a goal that cannot be checked on the reference machine.

## After v1

Networking and a dedicated server, farming, beds and doors, weather, script mods, distant terrain.
