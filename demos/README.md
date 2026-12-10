# Demos

Standalone GBA homebrew programs written in `no_std` Rust (`thumbv4t-none-eabi`) to showcase `gbawasm`.
They are separate programs, not part of the emulator, and contain zero copyrighted data (the GBA header logo area `0x04..0x9F` is left zeroed).

- **`skyward-drift/`** — *Skyward Drift*: Mode-7 pseudo-3D island sky-glider & 3-course time-trial racer (Mode 1 affine BG2 with per-scanline HBlank perspective, hardware affine banking glider & 3D ring gates, PSG + DirectSound turbine synth, SRAM best times).
- **`star-warden/`** — *Star Warden*: Mode-0 4-layer parallax orbital temple action game + built-in **Sound Deck** 6-channel audio synthesizer & VU visualizer, with SRAM high scores.

Prebuilt `.gba` binaries are committed so `npm run build` needs only stable Rust. To rebuild them from source (needs Rust nightly + `rust-src`):

```sh
node demos/build.mjs
```
