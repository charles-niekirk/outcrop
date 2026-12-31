# Content packs

Blocks, items, biomes, ores, features, food and animations are data. `Content::load` reads them from packs; the
game asks the registries for properties and never names a block, item or biome. The shipped pack is `assets/base`.

## Layout

```
<pack>/
  data/
    blocks/*.ron
    items/*.ron
    biomes/*.ron
    animations/*.ron
    ores/*.ron
    features/*.ron
    tools/*.ron
    loot/*.ron
    food/*.ron
  lang/*.ron
  textures/**/*.png
  sounds/*.wav
```

`data` must exist; its folders are optional, but terrain needs at least one biome. The loader refuses what it would otherwise
ignore: any other file or folder in `data`, and any file in one of these folders that does not
end in `.ron`. Hidden files (starting with `.`) are skipped. A file is at most 1 MiB of UTF-8, and a
folder holds at most 1024 files.

`sounds` is read by `outcrop-audio`, which describes the names: see `crates/outcrop-audio/src/bank.rs`.

Every file is one RON map from name to definition:

```ron
{
    "stone": (hardness: 4.0),
    "dirt": (hardness: 0.8, material: Dirt),
}
```

A name is 1 to 64 of `a`-`z`, `0`-`9` and `_`. How entries are spread over files does not matter.
Two entries with one name are an error, also across packs (overriding comes with PR-603). Unknown
fields are errors. Every error names the file and, unless the file itself does not parse, the
entry. `Some(...)` may be left out around optional values.

## Blocks

`air` is built in and may not be defined. Every field is optional:

| Field | Value | Default | Meaning |
| --- | --- | --- | --- |
| `properties` | list of `Axis`, `Facing`, `Half`, `Mount`, `Level`, `Corner`, `Lit` | `[]` | What tells the states of the block apart. See below |
| `shape` | `Cube`, `Cross`, `Slab`, `Stairs`, `Torch`, `Fluid`, `None` | `Cube` | Geometry. `None` draws nothing |
| `render` | `Opaque`, `Cutout`, `Translucent` | `Opaque` | How the texture is drawn: solid, with holes, or blended |
| `collision` | `true`, `false` | `false` for `None`, `Cross`, `Torch`, `Fluid`, else `true` | Whether bodies collide with the shape |
| `light_emission` | 0 to 15 | `0` | Block light given off |
| `light_filter` | 0 to 15 | `15` if the block occludes or is an opaque slab or stairs, else `0` | Light lost on the way in, but always at least 1. Through 0 (clear) sky light falls without loss. A block that gives light shines whatever its own filter is |
| `textures` | list of 1, 3 or 6 names | `["block/<name>"]` | See below. Not allowed with shape `None` |
| `lit` | `(textures: ..., light_emission: ...)`, both optional | nothing | What differs while the block is `lit`. Goes with the property `Lit`, and only with it |
| `tint` | `None`, `Grass`, `Foliage`, `Water`, `Lava` | `None` | Which colour of the surroundings the block takes on |
| `replaceable` | `true`, `false` | `false` | Placing a block here replaces this one |
| `hardness` | 0 or more, or `inf` | `1.0` | How hard it is to break, relative to other blocks. `inf` cannot be broken; a number too large to hold is an error, not `inf` |
| `dig` | `(tool: ..., tier: ...)`, both optional | nothing, `0` | What digs it fast, `Pickaxe`, `Axe` or `Shovel`, and the lowest tier of that which gets anything out of it. A `tier` needs a `tool`. See [Digging](#digging) |
| `material` | `None`, `Stone`, `Dirt`, `Grass`, `Sand`, `Gravel`, `Wood`, `Leaves`, `Glass`, `Snow`, `Water` | `Stone` | Which sounds it makes. `None` is silent |
| `behaviour` | `falls`, `fluid(...)`, `spreads(...)` | nothing | What the block does by itself. See below |
| `hurts` | `(damage: ..., burns: ...)` | nothing | What touching the block, or being in it if it is a fluid, does to a body. `damage` is the health that one hit costs, and hits come about twice a second for as long as it goes on. `burns` is the ticks for which the body then goes on burning; a fluid without it puts fires out |
| `placeholder` | `true`, `false` | `false` | This block stands in for blocks that a save names and no pack defines any more. At most one block in all packs |

A block **occludes** (hides its neighbours' faces) when its shape is `Cube` and its render layer
is `Opaque`. This is derived, not written.

### Textures

A texture name such as `block/stone` stands for `textures/block/stone.png`. It is made of
segments of `a`-`z`, `0`-`9` and `_`, joined by `/`, at most 128 bytes. The list is read by its
length:

| Names | Faces |
| --- | --- |
| 1 | all |
| 3 | top, bottom, sides |
| 6 | down, up, north, south, west, east (the order of `Direction`) |

`Content::textures()` lists all names in use, those of `lit` included, sorted; a `TextureId` is an index into it. The
packs name at most 4096 textures together (`MAX_TEXTURES`). Loading does not read the images.

For tinted blocks: cutout and translucent textures are multiplied by the tint. In opaque
textures, alpha is the tint mask (255 takes the tint, 0 stays as painted). That holds for every
face of the block, so `block/dirt`, the underside of `grass_block`, needs alpha 0.

### Properties and states

A block has one state per combination of property values, each with its own `BlockState` number.
A state is written `name[property=value,...]`, for example `log[axis=x]`. `BlockRegistry::state`
accepts properties in any order and fills in missing ones with their default;
`BlockRegistry::name` writes them all. Saves store these strings, never numbers.

| Property | Values (first is the default) | Effect |
| --- | --- | --- |
| `Axis` (written `axis`) | `y`, `x`, `z` | The block turns a quarter turn, so that its top faces east (`x`) or south (`z`). Each face takes its texture along, but no texture is rotated within its face |
| `Facing` (`facing`) | `north`, `south`, `west`, `east` | `Stairs` and `Cube` only. For stairs the side towards which they rise. For a cube the side that its front looks to: the textures are written with the front north, and the four sides turn together; top and bottom stay |
| `Half` (`half`) | `bottom`, `top` | `Slab` and `Stairs` only. The half that is filled; upper stairs are upside down |
| `Mount` (`mount`) | `floor`, `north`, `south`, `west`, `east` | `Torch` only. Whether it stands on the floor or leans from the wall on that side of it |
| `Level` (`level`) | `0` to `7` | `Fluid` only. 0 is a source; the higher the number, the lower the surface |
| `Corner` (`corner`) | `straight`, `outer_left`, `outer_right`, `inner_left`, `inner_right` | `Stairs` only. How they join the stairs next to them, to the left or the right of somebody who walks up. The game sets it, see below |
| `Lit` (`lit`) | `false`, `true` | `Cube` only. Whether it burns, as a furnace does: `lit` of the block says what then looks and shines otherwise. A state of the block, not a block of its own, so the item stays the same |

A property that means nothing for the block's shape is an error. `BlockRegistry::with` gives the
same block with another value, for example to place stairs that face away from the player, or to
light a furnace. A player places stairs so that they rise ahead, and a cube with a front so that it
looks back at them.

```ron
{
    "furnace": (
        properties: [Facing, Lit],
        // down, up, north (the front), south, west, east
        textures: ["block/top", "block/top", "block/front", "block/side", "block/side", "block/side"],
        lit: (
            textures: ["block/top", "block/top", "block/fire", "block/side", "block/side", "block/side"],
            light_emission: 13,
        ),
    ),
}
```

Stairs with the property `Corner` join others that meet them at a right angle, whatever those are
made of, as long as both are of the same `Half`. Turned stairs on the side towards which these rise
make an outer corner, of which only one quarter is raised; on the side behind, an inner one, of
which three are. With both, the one ahead counts. A flight that goes on past the corner stays
straight. `BlockRegistry::joined` is the rule. It looks at `Facing` and `Half` of the four
neighbours only, so stairs without `Corner` bend others and stay straight themselves. Nobody chooses
a corner: the server sets it when stairs are placed and whenever something next to them changes.
Stairs from a world without corners are `straight` until then.

### Shapes

| Shape | Looks |
| --- | --- |
| `Cube` | The whole block |
| `Cross` | Two upright planes along the diagonals, seen from both sides, for plants. Use `Cutout` |
| `Slab` | Half a block |
| `Stairs` | Half a block and half of the other half, or a quarter or three quarters of it in a corner |
| `Torch` | A stick with a head, cut out of one texture. See `xtask/src/textures/torch.rs` for where its parts lie. Use `Cutout` |
| `Fluid` | A surface whose corners follow the levels around it. A fluid with the same fluid above it fills its block. A `Translucent` one is coloured by its depth and tint, and hides what is behind it the more the deeper it is; the texture gives only its waves |
| `None` | Nothing |

Slabs and stairs take the part of the texture that a whole block would show there.

### Behaviours

A block does at most one of these. Names in them are blocks or states of any pack.

| Behaviour | Fields | What it does |
| --- | --- | --- |
| `falls` | | Falls when what is below gives way, that is, when it is air or `replaceable`. Lands on what is solid, and breaks on what is neither, such as a torch. Only for the shape `Cube` |
| `fluid(...)` | `ticks`: 1 to 1200, how long it takes from one block to the next. `renews` (`false`): two sources next to a place make a third there. `hardens` (nothing): `(by, source, flowing)`, what its sources and the rest of it become where they touch the fluid `by` | Flows down, else sideways, towards the nearest drop within 4 blocks. Needs the shape `Fluid` and the property `Level` |
| `spreads(...)` | `over`: a state | Now and then turns `over` nearby into itself, in light of 9 or more. Turns into `over` where a block on top keeps the light off |

```ron
{
    "sand": (material: Sand, behaviour: falls),
    "lava": (
        shape: Fluid,
        properties: [Level],
        behaviour: fluid(ticks: 30, hardens: (by: "water", source: "stone", flowing: "cobble")),
    ),
    "grass_block": (behaviour: spreads(over: "dirt")),
}
```

`outcrop-sim/src/blocks` carries them out. For a new kind, add a variant to `Behaviour` in
`outcrop-content/src/behaviour.rs` and a type with the trait `Behaviour` there.

## Animations

A texture can move. Its file is then a strip of frames below each other, 16 pixels wide and 16
times their number high, from 2 to 64 of them, and one entry in `data/animations` says so:

```ron
{
    "water": (texture: "block/water", frame_ms: 160),
}
```

| Field | Value | Default | Meaning |
| --- | --- | --- | --- |
| `texture` | a texture name | required | One that some block uses, animated once only |
| `frame_ms` | 10 to 60000 | required | Milliseconds that each frame shows |

The number of frames is read from the image, by the renderer. All of them go to the GPU once, and
the shaders choose one by the time in `FrameInput::animation`, so nothing is uploaded while it
plays. The frames of a fluid have the same mean colour, which the water's waves rely on.

## Items

| Field | Value | Default | Meaning |
| --- | --- | --- | --- |
| `max_stack` | 1 to 255 | `64` | The most one slot holds |
| `places` | a block state string | nothing | What using the item places |
| `texture` | a texture name | none | The picture of the item, 16×16 with holes, drawn as a thin plate. Without one it looks like the block that it places, so an item that places nothing needs one |
| `burns` | 0 to 65535 | `0` | Ticks that one of it burns for. What does not burn does not go into a slot for fuel |

A block that is broken leaves what its [loot table](#loot-tables) says, and without one the item
that places it, the first by name if there are several.

## Digging

Outside creative mode, breaking a block takes as long as it takes to dig it:

```
seconds = hardness × 1.25 ÷ speed × 2 (if nothing comes of it) × 3 (eyes under water) × 3 (nothing under the feet)
```

`speed` is that of the tool in the hand if it is of the block's `dig.tool`, and 1 otherwise,
whether the hand is empty or holds something else. Nothing comes of it if the block has a
`dig.tier` above 0 and the hand holds no tool of its kind of at least that tier. A block with a
hardness of 0 breaks at once, and wears no tool. The server measures the time by its ticks, 20 a
second, and forgives 2 of them: what it has forgiven comes back by one every ten ticks, so blocks
dug one after the other are not each given 2 anew. Ticks that the server ran late or dropped count
like any others. Another block, slot or item in the hand, a change of the block, or going out of
reach begins it again.

| Block | With | Seconds | Drops |
| --- | --- | --- | --- |
| `dirt` | the hand | 1.0 | yes |
| `dirt` | wooden shovel | 0.33 | yes |
| `log` | the hand | 3.75 | yes |
| `log` | wooden axe | 1.25 | yes |
| `planks` | stone pickaxe | 3.13 | yes |
| `stone` | the hand | 10.0 | no |
| `stone` | wooden pickaxe | 1.67 | yes |
| `stone` | stone pickaxe | 1.0 | yes |
| `stone` | iron pickaxe | 0.71 | yes |
| `coal_ore` | wooden pickaxe | 2.08 | yes |
| `iron_ore` | wooden pickaxe | 5.0 | no |
| `iron_ore` | stone pickaxe | 1.5 | yes |
| `gold_ore` | stone pickaxe | 3.25 | no |
| `gold_ore` | iron pickaxe | 1.16 | yes |
| `starstone_ore` | iron pickaxe | 1.43 | yes |
| `basalt_glass` | starstone pickaxe | 3.75 | yes |

The table is a test in `outcrop-content/src/tool.rs`.

### Tools

`data/tools` says what the tools can, by the name of their item, which must have a `max_stack` of 1:

| Field | Value | Meaning |
| --- | --- | --- |
| `kind` | `Pickaxe`, `Axe`, `Shovel` | Which blocks it is fast at |
| `tier` | 1 or more | Which blocks it gets anything out of. The base pack has 1 wood, 2 stone, 3 iron, 4 starstone |
| `speed` | 1 or more | How many times faster than the hand it is |
| `uses` | 1 or more | How many blocks it breaks before it is gone |

### Loot tables

`data/loot` says, by the name of a block, what one leaves that is broken: a list of up to 16
entries, each drawn by itself. An empty list leaves nothing.

| Field | Value | Default | Meaning |
| --- | --- | --- | --- |
| `item` | an item name | needed | What comes |
| `count` | `(min: ..., max: ...)`, with 1 ≤ min ≤ max ≤ the item's `max_stack` | `(min: 1, max: 1)` | How many, each number as likely |
| `chance` | above 0, at most 1 | `1.0` | How often it comes at all |
| `with` | `(tool: ..., tier: ...)` | nothing | Only with a tool of this kind, of at least this tier |

The server draws them from a generator that it seeds itself, so a client cannot tell what will come.
Whether a tool gets anything out of a block at all is the block's `dig.tier`, before any table.

## Food

An entry of `data/food` is either something to eat, named like its item, or the rules of going
hungry, under any name and at most once. Without rules nobody goes hungry.

```ron
{
    "berries": Food(points: 2, saturation: 1.2),
    "hunger": Hunger(sprint: 0.1, swim: 0.01, jump: 0.05, sprint_jump: 0.2, mining: 0.005,
        healing: 6.0, point: 4.0, heals_from: 18, heal_ticks: 80, starve_ticks: 80, eat_ticks: 32),
}
```

`points` (1 to 20) is the food it gives, `saturation` what is used up before food is. The rules
say how tiring work is: per block run or swum, per jump, per block dug that takes any time, and per
point of health healed. Every `point` of tiredness costs a point of saturation, or of food once
there is none.

The player reads `item.<id>` of `lang/en.ron` as the name of an item. One without such a text is
called by its id, with spaces for underscores.

## Biomes

A biome says in which climate it lies, what the ground is made of there, and which colours grass,
leaves and water take on. It does not make the land: height follows from the climate, the same for
all biomes, so that a border between two never makes a cliff.

```ron
{
    "moor": (
        climate: (temperature: (max: 0.1), humidity: (min: 0.2), continentalness: (min: -0.04)),
        relief: (crags: 0.5),
        colours: (
            grass: (0x8A, 0x9A, 0x50),
            foliage: (0x6A, 0x84, 0x40),
            water: (0x50, 0x70, 0x90),
        ),
        ground: (floor: "bedrock", rock: "stone", sea: "water", deep: "lava"),
        surface: [
            (block: "sand", depth: 4, height: (max: 66), shore: (max: 8)),
            (block: "stone", depth: 4, slope: (min: 2.2)),
            (block: "grass_block"),
            (block: "dirt", depth: 4),
        ],
    ),
}
```

| Field | Value | Default | Meaning |
| --- | --- | --- | --- |
| `climate` | `(temperature, humidity, continentalness, erosion)`, each a span | everywhere | Where it lies. See below |
| `relief` | `(hills, crags)`, each 0 to 1 | `1.0` | How much of the rolling ground and of the cliffs that the climate would give is left. Goes over from one biome to the next within 32 blocks |
| `colours` | `(grass, foliage, water)`, each `(red, green, blue)`, 0 to 255 in sRGB | required | For blocks with that `tint` |
| `ground` | `(floor, rock, sea, deep)`, each a block state | `deep`: air | The lowest layer of the world, all other ground, what fills the open up to the height of the sea, and what fills caves below y -96 |
| `surface` | list of at most 64 rules | `[]` | What lies on the rock. See below |

A **span** is `(min: 0.2, max: 0.5)`, both ends included. An end that is left out is open.

### Climate

Four slow fields of noise, each from -1 to 1. Values beyond 0.5 to either side are rare.

| Field | -1 | 1 |
| --- | --- | --- |
| `temperature` | coldest | hottest |
| `humidity` | driest | wettest |
| `continentalness` | the middle of an ocean; the coast is near 0 | far inland |
| `erosion` | young and mountainous | worn flat |

A place gets the biome whose spans are nearest: the one with the least sum of the squared distances
of the four values to its spans. Of two that are equally near it is the first by name, so spans
should share no more than their ends. There are no gaps: where no biome fits, the nearest is taken.

### Surface rules

Every rule lays a `block` where all its conditions hold:

| Field | Value | Default | Meaning |
| --- | --- | --- | --- |
| `block` | a block state | required | What it lays |
| `depth` | 1 to 16 | `1` | How many layers it reaches down, counting the surface itself |
| `height` | span | all | World y of the surface block. The sea stands up to and including 64 |
| `slope` | span | all | Blocks up per block along: 0 is level, 1 is 45°, and overhangs are 100 |
| `noise` | span | all | Noise from -1 to 1, in patches some 30 blocks wide |
| `shore` | span | all | Blocks to the nearest place whose ground lies below the sea, or infinity beyond 16. A `max` is at most 16 |

A surface is the highest block of ground below something open, under water and in overhangs too. All
conditions are about the surface, not about the layer. **Order counts**: each layer below a surface
goes by the first rule that holds and reaches down to it, and is `rock` if there is none. So the
example has grass on three layers of dirt, but bare rock on steep ground, and sand at the shore.

### Colours

The colour of a block with a tint is the mean of the biomes in the 5×5 block columns around it.
Quads name colours by a number of 8 bits in a palette that all content shares
(`BiomeRegistry::tints`): first the colours where no biome is known, then those of all biomes,
exactly, then as many as fit of those between any two. What is blended gets the nearest.

## Ores

Veins of ore lie in the rock. All fields are required:

| Field | Value | Meaning |
| --- | --- | --- |
| `block` | a block state | What a vein is made of |
| `host` | a block state | The only block a vein replaces, for example `"stone"` |
| `height` | `(min, peak, max)`, world y | Where veins start: most near `peak`, none beyond `min` and `max`. Within -128 to 384, `min <= peak <= max` and `min < max` |
| `size` | 1 to 32 | Blocks in one vein |
| `veins` | 0 to 64 | Veins that start in a column of 32×32, on average |

```ron
{
    "iron": (
        block: "iron_ore", host: "stone",
        height: (min: -64, peak: 16, max: 128), size: 8, veins: 18.0,
    ),
}
```

A vein is a clump of `size` blocks. It may reach into the columns next to the one it starts in, and
loses what lies in air, lava or other blocks than its host. Where two meet, the ore whose name sorts
first has the place. At most 64 ores, and all together at most 32,768 blocks in a column
(`veins` × `size`, added up). The seed, the name of the ore and the position decide where veins lie,
so another ore in a pack moves none of the others'.

## Features

What stands on the finished ground: trees, boulders, plants and ruins.

```ron
{
    "oak": (
        shape: Tree(
            crown: Clouds, trunk: "log", leaves: "leaves",
            height: (min: 5, max: 8), width: (min: 2, max: 3),
        ),
        on: ["grass_block"],
        every: 8,
        noise: (min: -0.42),
        height: (max: 150),
        biomes: {"forest": 0.5, "plains": 0.015},
    ),
}
```

| Field | Value | Default | Meaning |
| --- | --- | --- | --- |
| `shape` | see below | required | What it is made of and how large it gets |
| `on` | list of 1 to 16 block states | required | The ground it stands on. For a ruin, all the ground under it |
| `every` | a power of two: 64 to 1024 for a ruin, 4 to 32 for trees and boulders, 1 to 32 for the others | required | The land is divided into squares with sides of so many blocks, and each has one spot at random |
| `biomes` | map from biome to a chance, 0 to 1 | required | How often this is what stands on a spot there. Never in a biome that is left out |
| `noise` | span | all | Noise from -1 to 1, in patches some 40 blocks wide. An error for a ruin |
| `height` | span | all | World y of the ground |

**Features of the same kind with the same `every` share their spots.** At most one of them stands on
each: their chances in a biome add up, and what is missing to 1 is the chance that the spot stays
empty. More than 1 in total is an error, also where `noise` or `height` keeps them apart. So a wood of two kinds of trees has both in the same squares, never one inside the other. With
`every: 8` a column of 32×32 has 16 spots.

| Shape | Fields | Looks |
| --- | --- | --- |
| `Tree(...)` | `crown`: `Clouds` or `Tiers`. `trunk`, `leaves`: a block state each. `height`: blocks of trunk, 3 to 24. `width`: how far the crown reaches from the trunk, 1 to 6 | `Clouds`: round clumps of leaves, on boughs too if the trunk has 6 blocks or more. If the trunk has the property `Axis`, boughs lie along it. `Tiers`: layers that get narrower towards a tip |
| `Boulder(...)` | `blocks`: 1 to 16 block states, one at random for each place. `radius`: 1 to 6 | One or two lumps, half sunk into the ground. Over a slope it goes on down to the ground, up to 8 blocks. What is over a cliff, deep water or a hole is left out |
| `Stack(...)` | `block`. `height`: 1 to 24 | Blocks on top of each other |
| `Plant(...)` | `block` | One block |
| `Ruin(...)` | `walls`, `floor`: as `blocks` above. `side`: 5 to 16 blocks. `height` of the tallest corner: 1 to 24 | Broken walls around a floor, levelled into the ground |

`height`, `width`, `radius` and `side` are `(min: 5, max: 8)`, both ends included. To make one of
several blocks more common, name it more than once.

A tree or a boulder also needs four blocks of ground below it. Nothing but plants stands inside a
ruin or right beside its walls, and up to the height that its walls may have nothing reaches into it
either: such blocks of crowns and boulders are left out. Crowns may hang over it. A ruin is one to a square at most: of the columns there, one that the climate says is
dry and level gets it, if it has room.

Where two features meet, the order in the whole world decides: ruins first, then trees, boulders,
stacks and plants, and within a kind by `every`, then by the place. Leaves only take the place of
air; trunks and boulders also that of leaves. A block that keeps light off turns what `spreads` below
it into what it grows `over`, as time would. The seed and the place decide where features stand. At
most 256 in all packs.

No feature reaches further than the 32 blocks of a column (`FeatureShape::reach`), as a column looks
at those of the 3×3 around it and no further. `outcrop-worldgen/src/features` draws the shapes.

## Text

Every text on the screen has a key, and `lang/en.ron` says what it reads. It is one RON map:

```ron
{
    "menu.play": "Play",
    "menu.players": "{0} of {1} players",
}
```

A key is 1 to 128 of `a`-`z`, `0`-`9`, `_` and `.`; a text is at most 4096 bytes, and a file at most
1 MiB. The game fills in `{0}` to `{9}`. Where it has nothing to fill in they stay as they are, as
does any other brace. `\n` begins a new line. A key with two texts is an error, also across packs.

Another language is a file of its own, such as `lang/de.ron`, and takes what it lacks from `en.ron`.
A key without any text shows itself on the screen, and the log mentions it once.

`Lang::load` in `outcrop-ui/src/text.rs` reads the files. A pack need not have any, but the base pack
has every text of the game.

### The font

The interface writes the printable characters of Latin-1, and `€ … ‘ ’ “ ” • – —`. Everything else
is a box. The letters are drawn as text in `xtask/src/textures/ui_font.txt`, and `cargo xtask
textures` paints them into `textures/ui/font.png`: 16×16 cells of 8×12 pixels, white on nothing. A
letter begins at the left edge of its cell and is as wide as what is drawn of it.

`textures/ui/widgets.png` has the panels, buttons and everything else. `outcrop-ui/src/art.rs` says
where each picture lies and how wide its border is. A pack that replaces one of the two files keeps
its size and these places.

## Numbering

`BlockState(0)` and `BlockId(0)` are air. The other blocks are numbered by sorted name and the
states of one block are consecutive; items, biomes and ores are numbered by sorted name. There are at
most 65,536 block states, air included, and 255 biomes; the number 255 is a place whose biome is not
known. Loading the same packs
gives the same numbers on every system, but adding content changes them, so they are never
stored: a saved world has tables of the names of its blocks and biomes.
