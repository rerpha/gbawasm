//! Integration tests running the standalone Rust GBA homebrew demos (`demos/`).

use std::collections::HashSet;
use std::path::PathBuf;

use gbawasm_core::cart::SaveType;
use gbawasm_core::keypad::buttons;
use gbawasm_core::Gba;

fn demo_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("demos").join(name).join(format!("{}.gba", name))
}

fn distinct_colors(g: &Gba) -> usize {
    g.bus.ppu.fb.iter().copied().collect::<HashSet<u16>>().len()
}

#[test]
fn skyward_drift_boots_flies_plays_audio_and_roundtrips_state() {
    let rom = std::fs::read(demo_path("skyward-drift")).expect("read skyward-drift.gba");
    assert!(rom[0x04..0xA0].iter().all(|&b| b == 0), "no copyrighted logo bytes in header");

    let mut g = Gba::new();
    g.load_rom(&rom, false, false).unwrap();
    assert_eq!(g.bus.cart.header.title, "SKYWARDDRIFT");
    assert_eq!(g.bus.cart.save_type, SaveType::Sram32K);

    // Attract mode on title screen
    for _ in 0..10 {
        g.run_frame();
    }
    let title_fb = g.bus.ppu.fb.clone();
    assert!(distinct_colors(&g) >= 20, "Mode-7 island + sky gradient + glider + HUD rendered");

    // Start race and fly forward with A + Right steering
    g.set_buttons(buttons::START);
    g.run_frame();
    g.run_frame();
    g.set_buttons(buttons::A | buttons::RIGHT);
    for _ in 0..20 {
        g.run_frame();
    }
    assert_ne!(g.bus.ppu.fb, title_fb, "camera & HUD update during flight");
    let mut audio = vec![];
    g.take_audio(&mut audio);
    assert!(audio.iter().any(|&s| s != 0), "PSG + DirectSound turbine produces audio");

    // Save/load state mid-flight
    let snap = g.save_state();
    g.run_frame();
    let expected_fb = g.bus.ppu.fb.clone();
    let mut g2 = Gba::new();
    g2.load_rom(&rom, false, false).unwrap();
    g2.set_buttons(buttons::A | buttons::RIGHT);
    g2.load_state(&snap).unwrap();
    g2.run_frame();
    assert_eq!(g2.bus.ppu.fb, expected_fb);
}

#[test]
fn star_warden_gameplay_and_sound_deck_work() {
    let rom = std::fs::read(demo_path("star-warden")).expect("read star-warden.gba");
    assert!(rom[0x04..0xA0].iter().all(|&b| b == 0), "no copyrighted logo bytes in header");

    let mut g = Gba::new();
    g.load_rom(&rom, false, false).unwrap();
    assert_eq!(g.bus.cart.header.title, "STAR WARDEN");
    assert_eq!(g.bus.cart.save_type, SaveType::Sram32K);

    for _ in 0..8 {
        g.run_frame();
    }
    assert!(distinct_colors(&g) >= 10, "title screen with semi-transparent aura rendered");

    // Enter Sound Deck via SELECT
    g.set_buttons(buttons::SELECT);
    g.run_frame();
    g.run_frame();
    g.set_buttons(0);
    for _ in 0..10 {
        g.run_frame();
    }
    let deck_fb = g.bus.ppu.fb.clone();
    let mut audio = vec![];
    g.take_audio(&mut audio);
    assert!(audio.iter().any(|&s| s != 0), "Sound Deck plays 6-channel synth");

    // Return to title via B, then start gameplay via A and fire plasma bolts!
    g.set_buttons(buttons::B);
    g.run_frame();
    g.run_frame();
    g.set_buttons(buttons::A);
    for _ in 0..15 {
        g.run_frame();
    }
    assert_ne!(g.bus.ppu.fb, deck_fb, "switched from Sound Deck into active gameplay");
}
