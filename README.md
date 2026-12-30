# Outcrop

A block sandbox built for speed, in Rust on [wgpu](https://wgpu.rs). Endless procedural terrain, block and sky light, caves, survival and creative play, for macOS, Windows and Linux.

> **Status:** early. You can walk and fly through an endless textured world, dig and build in it, light it with torches, and watch water flow, sand fall and night come. The [roadmap](docs/plan/ROADMAP.md) shows what comes next.

## Build

You need Rust 1.95 or newer.

```bash
cargo run --release -p outcrop
```

The game begins at its title screen, from which worlds are made, played and deleted and settings changed. In a world, Escape opens the game menu. You start on foot: W, A, S and D or the arrow keys walk, Space jumps and swims up, left Ctrl sneaks and dives, and Shift sprints. F switches to flying, where Space or E rises, left Ctrl or Q sinks, and Shift is faster. O shows or hides the numbers.

Once the mouse is captured, the left button breaks the block under the cross and the right button places one against it; hold them to go on. The mouse wheel, or X and C, chooses which block you place, and the numbers in the corner say which it is. Your world is saved as you play.

On Ubuntu or Debian, install these first:

```bash
sudo apt-get install libasound2-dev libudev-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev pkg-config
```

## Design

- The world is made of 32³ sections, stored compactly and shared without locks between simulation, meshing and saving.
- Single-player runs a real server on its own thread, so a slow tick never costs a frame and multiplayer stays possible.
- Blocks, items, recipes, biomes and creatures are data files.

The reasons are in [`docs/adr`](docs/adr/README.md). Conventions for contributors, human or not, are in [`CLAUDE.md`](CLAUDE.md).

## Licence

The code is licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Art and sound in `assets/base` are dedicated to the public domain under CC0-1.0. Contributions are accepted under the same terms.

Outcrop is an independent project with original art and code. It is not affiliated with, endorsed by or connected to Mojang or Microsoft.
