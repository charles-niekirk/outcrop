# Outcrop

A block sandbox built for speed, in Rust on [wgpu](https://wgpu.rs). Endless procedural terrain, block and sky light, caves, survival and creative play, for macOS, Windows and Linux.

> **Status:** just started. The program opens a window with a test pattern. The [roadmap](docs/plan/ROADMAP.md) shows what comes next.

## Build

You need Rust 1.95 or newer.

```bash
cargo run --release -p outcrop
```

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
