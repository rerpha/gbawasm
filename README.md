# gbawasm

> **⚠️ Please don't take this seriously.** This project is purely the output
> of my personal experimenting with vibe coding (AI-assisted programming) —
> specifically built with **Gemini 4 Carbon (`claude-gemini-4-carbon`)**.
> It isn't maintained, reviewed or supported, and nobody should really use
> it or rely on it for anything.

A Game Boy Advance emulator written in Rust and compiled to WebAssembly, so
it runs in a web browser.

**Try it:** https://rerpha.github.io/gbawasm/ — the start screen includes
original homebrew demos made for this project (nothing else needed):
**Skyward Drift** (a Mode-7 pseudo-3D island sky-glider and three-course
time-trial racer with per-scanline HBlank perspective, hardware affine
sprites, PSG + DirectSound audio and SRAM best times), **Star Warden** (a
Mode-0 4-layer parallax action game with semi-transparent shields and a
built-in 6-channel **Sound Deck** synthesizer), and an interactive
**Controller** test. Or drop in any `.gba` game of your own.

## Run it locally

Needs [Rust](https://rustup.rs) and Node.js 18+:

```sh
rustup target add wasm32-unknown-unknown
npm install
npm run build
npm run serve        # http://localhost:8080
```

[`demos/`](demos/README.md) holds standalone `no_std` Rust GBA homebrew
programs used to show the emulator off. They are separate programs, not part
of the emulator (committed prebuilt; `node demos/build.mjs` rebuilds them
with Rust nightly).

`npm test` runs the Rust unit, hardware and fuzz tests; `npm run test:e2e`
runs the Chromium browser tests (after `npm run build`).
`tools/fetch-test-assets.sh` downloads the optional real-hardware reference
suites (`jsmolka/gba-tests` and `PeterLemon/GBA`).

## Features

- **CPU:** Full ARM7TDMI (`16.78 MHz`) — complete 32-bit ARM and 16-bit Thumb
  instruction sets, all 7 processor modes and banked registers, 3-stage
  pipeline prefetch, and misaligned-load hardware quirks.
- **BIOS:** Built-in copyright-free ARM7 BIOS + full HLE SWI suite (`Div`,
  `Sqrt`, `ArcTan`/`ArcTan2`, `CpuSet`/`CpuFastSet`, `LZ77`/`RL`/`Huffman`/
  `BitUnPack`/`DiffUnFilter`, `BgAffineSet`/`ObjAffineSet`, `IntrWait`/
  `VBlankIntrWait`, BIOS read-protection latch) — no external BIOS needed, or
  load your own 16 KB `gba_bios.bin` in Settings.
- **PPU:** Scanline-accurate `240×160` renderer — Modes 0–5 (4bpp/8bpp
  regular tiles, affine rotation/scaling backgrounds, 8-bit/16-bit bitmaps
  with page flipping), 128 OAM sprites (normal, affine, double-size,
  semi-transparent, OBJ-window, mosaic, 1D/2D mapping), `WIN0`/`WIN1`/
  `OBJWIN`/`WINOUT`, alpha blending and brightness fades, plus optional
  authentic GBA LCD colour warmth.
- **Audio:** Dual DirectSound DMA FIFOs A & B (Timer 0/1 driven) + all 4
  Game Boy PSG channels (sweep pulse, pulse, dual-bank wave RAM, LFSR noise)
  mixed at 44.1 kHz stereo.
- **Cartridge & Peripherals:** Automatic save-type detection and persistence
  for **SRAM (32 KB)**, **Flash (64 KB & banked 128 KB)**, and **EEPROM
  (512 B & 8 KB)** with `.sav` import/export, plus GPIO **Seiko S-3511A
  Real-Time Clock (RTC)**, solar sensor, 4-channel DMA, 4 cascading timers,
  and EWRAM multiboot (`.mb`) support.
- **Browser UI:** Drag-and-drop ROMs/saves/states, IndexedDB save states
  (4 slots + `.gbastate` export) and automatic per-game `.sav` storage,
  Continue banner, fast-forward (`Tab` / `⏩`), remappable keyboard,
  gamepads, and responsive on-screen touch controls with phone landscape
  handheld layout.

## Legal

- Not affiliated with or endorsed by Nintendo. “Game Boy” and “Game Boy
  Advance” are trademarks of Nintendo.
- No Nintendo BIOS, no Nintendo logo data, and no commercial games are
  included anywhere in this repository. If you use a BIOS dump or commercial
  games, use only ones you own.
- Written from public hardware documentation (GBATEK and Tonc); no code was
  copied from other emulators.

Licensed under the [MIT licence](LICENSE).
