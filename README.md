<p align="center"><img src="branding/banner.jpg" alt="Shadowgrove"></p>

# <img src="branding/icon.svg" width="36" alt=""> Shadowgrove for Meshgrove

A [Meshgrove](https://github.com/DonDavis-vibe/MeshGrove) plugin that makes lamps to print whose shade
throws a picture as a shadow: on the wall, in a corner or on the ceiling. It runs on the same
engine as the standalone
[Shadowgrove app](https://github.com/Rec0iL/Shadowgrove), and both open each other's `*.shadowgrove.json`.

![The Lamp step: a mandala thrown over both walls of a corner, the lamp's parts below it](assets/screenshots/lamp.png)

## Download here

**[⬇ Download shadowgrove.wasm](https://github.com/Rec0iL/Shadowgrove-plugin/releases/latest/download/shadowgrove.wasm)**
(the newest version, about 6.6 MB)

What changed and the checksum are on the [releases page](https://github.com/Rec0iL/Shadowgrove-plugin/releases).
You need [Meshgrove](https://github.com/DonDavis-vibe/MeshGrove/releases) 0.15 or later (plugin API 0.4).
Best with 0.17: before it the 3D view goes blank for a moment with every new preview.

## Install

1. Download `shadowgrove.wasm` above, or [build it](#build).
2. In Meshgrove: **Settings → Plugins → Browse …**, choose `shadowgrove.wasm`. Dropping the file on
   the window works too.
3. Tick what it may do: putting files into the library, and being used by an assistant. Without the
   first the panel still shows everything, but cannot save.
4. Open the panel from the **Plugins** menu, or open an SVG, PNG, JPG, WebP or a Shadowgrove
   project with it.

## Use

1. **Picture:** one of eight patterns, your own picture, or a name or text in one of five fonts or
   your own (TTF, OTF). Dark becomes shadow; bold outlines work best. Up to 12 of them go on one lamp
   and become one shadow: each adds shadow or light to those behind it, cuts out of them or covers them.
   Text inside an SVG has to be converted to paths first. Here you also swap light and dark, black out
   the rest, and have a star or flower that was drawn a little unevenly made perfectly even.
2. **Lamp:** wall, corner or ceiling; square, diamond, round or up to 8 sides, width and height one by
   one; batteries or USB-C, a 5 mm LED or a 1 W star LED, your USB-C socket, a round switch of 4 to
   22 mm or a rectangular one; the picture on the cover too, in two colours or glued on.
3. **Position:** drag the picture into place, click another one to work on it. Orange is how far the
   lamp reaches.
4. **Print:** make the **test plate first**, it shows which play fits your printer. Then *Make the
   files*: an STL per part, a print list, assembly steps and the project file.

| 1 Picture | 3 Position | 4 Print |
|---|---|---|
| ![Eight patterns or your own picture](assets/screenshots/picture.png) | ![Dragging the picture into place round the lamp](assets/screenshots/position.png) | ![The corner lamp with its sizes, and the print settings](assets/screenshots/print.png) |

With magnets, *Only a new shade* makes another picture for a base you already have.

An assistant gets four tools: `options`, `preview`, `generate` and `test_print`. What it makes
always waits in Meshgrove's review.

## Build

```bash
rustup target add wasm32-wasip2
scripts/build.sh     # → target/plugin/shadowgrove.wasm
scripts/check.sh     # format, clippy, tests and the build
```

`Cargo.toml` pins the engine to a commit of the Shadowgrove repository; a new engine version means a
new commit there. To work on the plugin interface at the same time, see the note in `Cargo.toml` on
`local-api.toml` (not committed).

The tiles of step 1 are drawn from the engine's patterns:
`cargo test draw_the_tiles -- --ignored`.

The fonts in `assets/fonts` are the app's own, turned into TTF by `scripts/fonts.py`.

## License

MIT or Apache-2.0, as you like. The fonts come under the SIL Open Font License, see the `OFL.txt`
beside each of them.
