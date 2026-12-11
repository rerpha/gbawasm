//! System, save-state determinism, controller demo, and hostile-input fuzz tests.

use gbawasm_cli::testkit::{alu_bench_rom, controller_demo_rom, controller_layout, demo_rom, DEMO_PIXELS};
use gbawasm_core::keypad::buttons;
use gbawasm_core::Gba;

#[test]
fn demo_rom_renders_expected_pixels() {
    let mut g = Gba::new();
    g.load_rom(&demo_rom(), false, false).unwrap();
    for _ in 0..12 {
        g.run_frame();
    }
    let mut rgba = vec![];
    let (w, h) = g.render(&mut rgba);
    assert_eq!((w, h), (240, 160));
    for &(x, y, rgb) in DEMO_PIXELS {
        let i = ((y * w + x) * 4) as usize;
        let got = ((rgba[i] as u32) << 16) | ((rgba[i + 1] as u32) << 8) | rgba[i + 2] as u32;
        assert_eq!(got, rgb, "mismatch at ({}, {}): {:06x} != {:06x}", x, y, got, rgb);
    }
}

#[test]
fn controller_demo_lights_every_button_and_plays_sound() {
    let mut g = Gba::new();
    g.load_rom(&controller_demo_rom(), false, false).unwrap();
    for _ in 0..16 {
        g.run_frame();
    }
    let px = |g: &Gba, x: u32, y: u32| g.bus.ppu.fb[(y * 240 + x) as usize];
    for &(cx, cy) in &controller_layout::BTN_COORDS {
        assert_eq!(px(&g, cx, cy), controller_layout::COLOR_OFF_BGR555);
    }

    for (bit, &(cx, cy)) in controller_layout::BTN_COORDS.iter().enumerate() {
        g.set_buttons(1 << bit);
        g.run_frame();
        g.run_frame();
        assert_eq!(px(&g, cx, cy), controller_layout::COLOR_ON_BGR555, "button {} did not light", bit);
    }
    let mut audio = vec![];
    g.take_audio(&mut audio);
    assert!(audio.iter().any(|&s| s != 0), "pressing buttons produces audio");

    g.set_buttons(0);
    g.run_frame();
    g.run_frame();
    assert_eq!(px(&g, controller_layout::BTN_COORDS[0].0, controller_layout::BTN_COORDS[0].1), controller_layout::COLOR_OFF_BGR555);
}

#[test]
fn save_state_roundtrip_is_bit_exact_and_rejects_corruption() {
    let mut a = Gba::new();
    a.load_rom(&controller_demo_rom(), false, false).unwrap();
    a.set_buttons(buttons::A | buttons::RIGHT);
    for _ in 0..6 {
        a.run_frame();
    }
    a.bus.apu.output.clear();

    let snap = a.save_state();

    // Advance `a` 5 more frames with changing inputs
    a.set_buttons(buttons::B | buttons::L);
    for _ in 0..5 {
        a.run_frame();
    }
    let mut audio_a = vec![];
    a.take_audio(&mut audio_a);

    // Load `snap` into a fresh machine `b` with the same ROM and advance identically
    let mut b = Gba::new();
    b.load_rom(&controller_demo_rom(), false, false).unwrap();
    b.load_state(&snap).unwrap();
    b.set_buttons(buttons::B | buttons::L);
    for _ in 0..5 {
        b.run_frame();
    }
    let mut audio_b = vec![];
    b.take_audio(&mut audio_b);

    assert_eq!(a.cpu.gpr, b.cpu.gpr);
    assert_eq!(a.bus.cycles, b.bus.cycles);
    assert_eq!(a.bus.ppu.fb, b.bus.ppu.fb);
    assert_eq!(audio_a, audio_b);

    // Truncated / damaged save states fail cleanly without mutating `b`
    let pc_before = b.cpu.gpr[15];
    assert!(b.load_state(&snap[..snap.len() / 2]).is_err());
    let mut corrupt = snap.clone();
    corrupt[16] ^= 0xFF;
    assert!(b.load_state(&corrupt).is_err());
    assert_eq!(b.cpu.gpr[15], pc_before);
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn chaos_fuzz_mmio_opcodes_and_save_files_never_panic() {
    let mut rng = Rng(0xC0FF_EE42_1234_5678);
    let mut g = Gba::new();
    g.load_rom(&alu_bench_rom(), false, false).unwrap();

    // 1. Random reads/writes across every MMIO, VRAM, OAM, PRAM, Backup, and ROM address
    for _ in 0..10_000 {
        let region = (rng.next() % 10) as u32;
        let addr = match region {
            0 => 0x0400_0000 + (rng.next() as u32 & 0x3FF),
            1 => 0x04FF_F600 + (rng.next() as u32 & 0x1FF),
            2 => 0x0500_0000 + (rng.next() as u32 & 0x7FF),
            3 => 0x0600_0000 + (rng.next() as u32 & 0x1FFFF),
            4 => 0x0700_0000 + (rng.next() as u32 & 0x7FF),
            5 => 0x0800_00C0 + (rng.next() as u32 & 0xFF),
            6 => 0x0D00_0000 + (rng.next() as u32 & 0xFF),
            7 => 0x0E00_0000 + (rng.next() as u32 & 0xFFFF),
            _ => rng.next() as u32,
        };
        let v = rng.next() as u32;
        match rng.next() % 6 {
            0 => g.bus.write8(addr, v as u8),
            1 => g.bus.write16(addr, v as u16),
            2 => g.bus.write32(addr, v),
            3 => {
                let _ = g.bus.read8(addr);
            }
            4 => {
                let _ = g.bus.read16(addr);
            }
            _ => {
                let _ = g.bus.read32(addr);
            }
        }
        if rng.next().is_multiple_of(32) {
            g.step();
        }
    }

    // 2. Random ARM & Thumb instruction execution
    for i in 0..512u32 {
        g.bus.write32(0x0200_0000 + i * 4, rng.next() as u32);
    }
    g.cpu.branch_arm(0x0200_0000, &mut g.bus);
    for _ in 0..2_000 {
        g.step();
    }
    g.cpu.branch_thumb(0x0200_0000, &mut g.bus);
    for _ in 0..2_000 {
        g.step();
    }

    // 3. Mutated save states
    let base = g.save_state();
    for _ in 0..100 {
        let mut m = base.clone();
        let idx = (rng.next() as usize) % m.len();
        m[idx] ^= (rng.next() as u8).max(1);
        let _ = g.load_state(&m);
    }
}
