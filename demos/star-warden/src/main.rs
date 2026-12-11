//! Star Warden — Mode 0 4-layer parallax action game + Sound Deck synth for gbawasm.
#![no_std]
#![no_main]

use core::ptr::write_volatile;
use gba_rt::*;

const SAVE_MAGIC: u32 = 0x5753_5747; // "GWSW"

#[repr(align(4))]
struct PcmBuf([i8; 64]);
static mut SYNTH_A: PcmBuf = PcmBuf([0; 64]);
static mut SYNTH_B: PcmBuf = PcmBuf([0; 64]);

#[derive(Clone, Copy)]
struct Bolt {
    active: bool,
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
}

#[derive(Clone, Copy)]
struct Foe {
    active: bool,
    kind: u8,
    hp: i32,
    x: i32,
    y: i32,
    phase: u8,
    spawn_wait: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Title,
    Play,
    SoundDeck,
}

const ARP_NOTES: [u16; 16] = [
    1379, 1546, 1650, 1797, 1650, 1546, 1379, 1253,
    1318, 1493, 1650, 1756, 1837, 1756, 1650, 1493,
];
const LEAD_NOTES: [u16; 16] = [
    1797, 0, 1714, 1650, 1797, 1860, 1837, 0,
    1756, 0, 1650, 1546, 1650, 1756, 1797, 0,
];

fn write_bg_nibble(tile: usize, px: usize, py: usize, nib: u16) {
    let addr = VRAM + tile * 32 + py * 4 + ((px >> 1) & !1);
    let cur = mmio_read16(addr);
    let shift = (px & 3) * 4;
    mmio_write16(addr, (cur & !(0xF << shift)) | ((nib & 0xF) << shift));
}

fn write_obj_nibble(tile: usize, px: usize, py: usize, nib: u16) {
    let addr = VRAM_OBJ + tile * 32 + py * 4 + ((px >> 1) & !1);
    let cur = mmio_read16(addr);
    let shift = (px & 3) * 4;
    mmio_write16(addr, (cur & !(0xF << shift)) | ((nib & 0xF) << shift));
}

fn setup_vram_and_palettes() {
    // Backdrop: deep space midnight
    mmio_write16(PRAM_BG, rgb15(2, 2, 7));
    // Pal 0: crisp white HUD text
    mmio_write16(PRAM_BG + 2, rgb15(31, 31, 31));
    mmio_write16(PRAM_BG + 4, rgb15(2, 3, 8));
    // Pal 1: cyan/gold accent text
    mmio_write16(PRAM_BG + 32 + 2, rgb15(8, 29, 31));
    mmio_write16(PRAM_BG + 32 + 4, rgb15(2, 4, 9));
    // Pal 2: Temple arena tiles (indigo stone, neon teal circuit, magenta trim)
    mmio_write16(PRAM_BG + 64 + 2, rgb15(6, 7, 16));
    mmio_write16(PRAM_BG + 64 + 4, rgb15(9, 11, 22));
    mmio_write16(PRAM_BG + 64 + 6, rgb15(4, 24, 28));
    mmio_write16(PRAM_BG + 64 + 8, rgb15(26, 8, 24));
    // Pal 3: Parallax nebula & starfield
    mmio_write16(PRAM_BG + 96 + 2, rgb15(18, 20, 31));
    mmio_write16(PRAM_BG + 96 + 4, rgb15(28, 16, 29));
    mmio_write16(PRAM_BG + 96 + 6, rgb15(6, 12, 24));
    // Pal 4: Sound Deck VU meter bars (emerald -> amber -> crimson)
    mmio_write16(PRAM_BG + 128 + 2, rgb15(6, 29, 14));
    mmio_write16(PRAM_BG + 128 + 4, rgb15(31, 24, 5));
    mmio_write16(PRAM_BG + 128 + 6, rgb15(31, 7, 10));

    // Clear tile 0
    for r in 0..8 {
        mmio_write32(VRAM + r * 4, 0);
    }

    // Tile 1: temple stone tile; Tile 2: neon circuit tile; Tile 3: pillar; Tile 4: starfield; Tile 5: nebula grid; Tiles 6..9: VU meter blocks
    for py in 0..8usize {
        for px in 0..8usize {
            let border = px == 0 || py == 0 || px == 7 || py == 7;
            write_bg_nibble(1, px, py, if border { 1 } else { 2 });
            write_bg_nibble(2, px, py, if px == 3 || py == 3 { 3 } else { 1 });
            write_bg_nibble(3, px, py, if border { 4 } else { 3 });
            write_bg_nibble(4, px, py, if (px == 2 && py == 1) || (px == 6 && py == 5) { 1 } else { 0 });
            write_bg_nibble(5, px, py, if px == 0 || py == 0 { 3 } else { 0 });
            write_bg_nibble(6, px, py, if py > 0 && px > 0 && px < 7 { 1 } else { 0 });
            write_bg_nibble(7, px, py, if py > 0 && px > 0 && px < 7 { 2 } else { 0 });
            write_bg_nibble(8, px, py, if py > 0 && px > 0 && px < 7 { 3 } else { 0 });
        }
    }

    upload_font_4bpp(VRAM, 32);

    // Populate BG3 starfield (SB 28), BG2 nebula grid (SB 29), BG1 temple floor (SB 30), BG0 HUD (SB 31)
    let sb_stars = VRAM + 28 * 0x800;
    let sb_neb = VRAM + 29 * 0x800;
    let sb_floor = VRAM + 30 * 0x800;
    let sb_hud = VRAM + 31 * 0x800;

    for ty in 0..32usize {
        for tx in 0..32usize {
            let i = (ty * 32 + tx) * 2;
            let star_t = if ((tx * 7 + ty * 13) & 3) == 0 { 4 } else { 0 };
            mmio_write16(sb_stars + i, star_t | (3 << 12));
            mmio_write16(sb_neb + i, 5 | (3 << 12));

            let arena_edge = tx == 0 || ty == 0 || tx == 29 || ty == 19;
            let circuit = tx < 30 && ty < 20 && ((tx * 3 + ty * 5) & 7) == 0;
            let ft = if tx >= 30 || ty >= 20 { 0 } else if arena_edge { 3 } else if circuit { 2 } else { 0 };
            mmio_write16(sb_floor + i, ft | (2 << 12));
            mmio_write16(sb_hud + i, 0);
        }
    }

    // OBJ palettes & sprites:
    // Pal 0: Warden (cyan/white/gold); Pal 1: Foe Drone (magenta/orange); Pal 2: Plasma Bolt & Shield (bright cyan); Pal 3: Boss (crimson/gold)
    mmio_write16(PRAM_OBJ + 2, rgb15(31, 31, 31));
    mmio_write16(PRAM_OBJ + 4, rgb15(5, 27, 31));
    mmio_write16(PRAM_OBJ + 6, rgb15(31, 25, 6));

    mmio_write16(PRAM_OBJ + 32 + 2, rgb15(31, 8, 22));
    mmio_write16(PRAM_OBJ + 32 + 4, rgb15(31, 18, 4));
    mmio_write16(PRAM_OBJ + 32 + 6, rgb15(31, 31, 31));

    mmio_write16(PRAM_OBJ + 64 + 2, rgb15(12, 31, 31));
    mmio_write16(PRAM_OBJ + 64 + 4, rgb15(4, 18, 31));

    mmio_write16(PRAM_OBJ + 96 + 2, rgb15(31, 5, 8));
    mmio_write16(PRAM_OBJ + 96 + 4, rgb15(31, 26, 6));
    mmio_write16(PRAM_OBJ + 96 + 6, rgb15(31, 31, 31));

    // Sprite 0..4 (16x16): Star Warden ship/character
    for py in 0..16i32 {
        for px in 0..16i32 {
            let tile = ((py / 8) * 2 + (px / 8)) as usize;
            let dx = (px - 8).abs();
            let dy = (py - 8).abs();
            let col = if dx + dy <= 7 {
                if dx <= 2 && dy <= 2 { 3 } else if dx <= 3 { 1 } else { 2 }
            } else {
                0
            };
            write_obj_nibble(tile, (px & 7) as usize, (py & 7) as usize, col);
        }
    }
    // Sprite 4..8 (16x16): Enemy Drone
    for py in 0..16i32 {
        for px in 0..16i32 {
            let tile = 4 + ((py / 8) * 2 + (px / 8)) as usize;
            let dx = px - 8;
            let dy = py - 8;
            let d2 = dx * dx + dy * dy;
            let col = if d2 <= 42 {
                if d2 <= 8 { 3 } else if (px + py) & 2 == 0 { 1 } else { 2 }
            } else {
                0
            };
            write_obj_nibble(tile, (px & 7) as usize, (py & 7) as usize, col);
        }
    }
    // Sprite 8 (8x8): Plasma bolt
    for py in 0..8i32 {
        for px in 0..8i32 {
            let d2 = (px - 4) * (px - 4) + (py - 4) * (py - 4);
            write_obj_nibble(8, px as usize, py as usize, if d2 <= 9 { 1 } else { 0 });
        }
    }
    // Sprite 12..28 (32x32): Semi-transparent shield aura / Boss core!
    for py in 0..32i32 {
        for px in 0..32i32 {
            let tile = 12 + ((py / 8) * 4 + (px / 8)) as usize;
            let dx = px - 16;
            let dy = py - 16;
            let d2 = dx * dx + dy * dy;
            let col = if (150..=230).contains(&d2) { 1 } else if d2 < 90 { 2 } else { 0 };
            write_obj_nibble(tile, (px & 7) as usize, (py & 7) as usize, col);
        }
    }

    // Mode 0: BG0..BG3 + OBJ 1D, alpha blending ready for semi-transparent shield/boss
    mmio_write16(BG0CNT, 31 << 8);
    mmio_write16(BG1CNT, 1 | (30 << 8));
    mmio_write16(BG2CNT, 2 | (29 << 8));
    mmio_write16(BG3CNT, 3 | (28 << 8));
    mmio_write16(BLDCNT, (1 << 4) | (0x3E << 8)); // 1st=OBJ, 2nd=BG1..3+BD
    mmio_write16(BLDALPHA, 10 | (10 << 8));
    mmio_write16(DISPCNT, (1 << 6) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12));
}

fn setup_audio() {
    mmio_write16(SOUNDCNT_X, 0x0080);
    mmio_write16(SOUNDCNT_L, 0xFF77);
    // PSG 100% + DSA (L) + DSB (R) both on Timer 0
    mmio_write16(SOUNDCNT_H, 0x9A0E);

    unsafe {
        let mut i = 0;
        while i < 64 {
            let a = (sin256((i * 4) as u8) / 7) as i8;
            let b = if i < 32 { 28 } else { -28 };
            write_volatile(&raw mut SYNTH_A.0[i], a);
            write_volatile(&raw mut SYNTH_B.0[i], b);
            i += 1;
        }
        mmio_write32(DMA1SAD, (&raw const SYNTH_A.0) as usize as u32);
        mmio_write32(DMA2SAD, (&raw const SYNTH_B.0) as usize as u32);
    }
    mmio_write32(DMA1DAD, FIFO_A as u32);
    mmio_write32(DMA2DAD, FIFO_B as u32);
    mmio_write16(DMA1CNT_H, (1 << 15) | (3 << 12) | (1 << 9) | (1 << 10));
    mmio_write16(DMA2CNT_H, (1 << 15) | (3 << 12) | (1 << 9) | (1 << 10));
    mmio_write16(TM0CNT_L, 0xFD40);
    mmio_write16(TM0CNT_H, 0x0080);

    mmio_write16(SOUND3CNT_L, 0);
    for i in 0..8 {
        mmio_write16(WAVE_RAM + i * 2, if i < 4 { 0xFEDC } else { 0x1234 });
    }
    mmio_write16(SOUND3CNT_L, 0x00C0);
    mmio_write16(SOUND3CNT_H, 0x2000);
}

fn step_synth(frame: u32, mute_mask: u8, levels: &mut [u8; 6]) {
    if (frame & 1) == 0 {
        mmio_write16(DMA1CNT_H, 0);
        mmio_write16(DMA2CNT_H, 0);
        unsafe {
            mmio_write32(DMA1SAD, (&raw const SYNTH_A.0) as usize as u32);
            mmio_write32(DMA2SAD, (&raw const SYNTH_B.0) as usize as u32);
        }
        if (mute_mask & (1 << 4)) == 0 {
            mmio_write16(DMA1CNT_H, (1 << 15) | (3 << 12) | (1 << 9) | (1 << 10));
            levels[4] = 10 + ((frame >> 2) as u8 & 3);
        }
        if (mute_mask & (1 << 5)) == 0 {
            mmio_write16(DMA2CNT_H, (1 << 15) | (3 << 12) | (1 << 9) | (1 << 10));
            levels[5] = 8 + (((frame + 8) >> 2) as u8 & 4);
        }
    }

    for lv in &mut levels[..4] {
        *lv = lv.saturating_sub(1);
    }

    if (frame % 8) == 0 {
        let step = ((frame / 8) as usize) & 15;
        if (mute_mask & 1) == 0 && LEAD_NOTES[step] != 0 {
            mmio_write16(SOUND1CNT_L, 0x0000);
            mmio_write16(SOUND1CNT_H, 0xA280);
            mmio_write16(SOUND1CNT_X, 0x8000 | LEAD_NOTES[step]);
            levels[0] = 14;
        }
        if (mute_mask & 2) == 0 {
            mmio_write16(SOUND2CNT_L, 0x7240);
            mmio_write16(SOUND2CNT_H, 0x8000 | ARP_NOTES[step]);
            levels[1] = 11;
        }
        if (mute_mask & 4) == 0 && (step & 1) == 0 {
            mmio_write16(SOUND3CNT_X, 0x8000 | (ARP_NOTES[step] - 240));
            levels[2] = 13;
        }
        if (mute_mask & 8) == 0 && (step & 3) == 0 {
            mmio_write16(SOUND4CNT_L, 0x8100);
            mmio_write16(SOUND4CNT_H, 0xC021);
            levels[3] = 12;
        }
    }
}

fn clear_hud() {
    let sb_hud = VRAM + 31 * 0x800;
    for i in 0..1024 {
        mmio_write16(sb_hud + i * 2, 0);
    }
}

fn load_hi_score() -> u32 {
    if sram_read32(0) == SAVE_MAGIC { sram_read32(4) } else { 0 }
}

fn save_hi_score(score: u32) {
    sram_write32(0, SAVE_MAGIC);
    sram_write32(4, score);
}

fn spawn_wave(wave: u32, px: i32, py: i32, foes: &mut [Foe; 8]) {
    for f in foes.iter_mut() {
        f.active = false;
    }
    if wave.is_multiple_of(3) {
        // Boss wave: spawns at opposite half of arena with a warp-in telegraph
        let by = if py > 80 * 256 { 34 * 256 } else { 126 * 256 };
        foes[0] = Foe {
            active: true,
            kind: 1,
            hp: 10 + wave as i32 * 2,
            x: 120 * 256,
            y: by,
            phase: 0,
            spawn_wait: 40,
        };
    } else {
        let count = (2 + wave as usize).min(7);
        let drone_hp = 1 + (wave as i32 / 3).min(2);
        for (i, f) in foes.iter_mut().enumerate().take(count) {
            let ang = ((i * 256) / count) as u8;
            let mut fx = (120 + ((cos256(ang) * 94) >> 8)).clamp(20, 220) * 256;
            let mut fy = (82 + ((sin256(ang) * 58) >> 8)).clamp(24, 140) * 256;
            // Never spawn on top of the player
            if (fx - px).abs() < 64 * 256 && (fy - py).abs() < 52 * 256 {
                fx = if px < 120 * 256 { 212 * 256 } else { 28 * 256 };
                fy = if py < 82 * 256 { 136 * 256 } else { 28 * 256 };
            }
            f.active = true;
            f.kind = 0;
            f.hp = drone_hp;
            f.x = fx;
            f.y = fy;
            f.phase = ang;
            f.spawn_wait = 36;
        }
    }
}

#[no_mangle]
pub extern "C" fn __gba_main() -> ! {
    hide_all_sprites();
    setup_vram_and_palettes();
    setup_audio();

    mmio_write16(DISPSTAT, 1 << 3);
    mmio_write16(IE, IRQ_VBLANK);
    mmio_write16(IME, 1);

    let sb_hud = VRAM + 31 * 0x800;
    let mut screen = Screen::Title;
    let mut frame = 0u32;
    let mut prev_keys = keys_held();
    let mut hi_score = load_hi_score();
    let mut score = 0u32;
    let mut wave = 1u32;
    let mut hp = 8i32;

    let mut px = 120 * 256i32;
    let mut py = 112 * 256i32;
    let mut aim_dx = 0i32;
    let mut aim_dy = -1i32;
    let mut fire_cd = 0u8;
    let mut dash_timer = 0u8;
    let mut dash_cd = 0u8;
    let mut invuln = 0u8;

    let mut bolts = [Bolt { active: false, x: 0, y: 0, vx: 0, vy: 0 }; 8];
    let mut foes = [Foe { active: false, kind: 0, hp: 0, x: 0, y: 0, phase: 0, spawn_wait: 0 }; 8];
    let mut levels = [0u8; 6];
    let mut mute_mask = 0u8;
    let mut cursor = 0usize;

    loop {
        vblank_wait();
        frame = frame.wrapping_add(1);
        let held = keys_held();
        let pressed = held & !prev_keys;
        prev_keys = held;

        // Parallax scroll background layers
        mmio_write16(BG3HOFS, (frame / 4) as u16);
        mmio_write16(BG3VOFS, (frame / 6) as u16);
        mmio_write16(BG2HOFS, (frame / 2) as u16);
        mmio_write16(BG2VOFS, (frame / 3) as u16);

        step_synth(frame, if screen == Screen::SoundDeck { mute_mask } else { 0x20 }, &mut levels);

        match screen {
            Screen::Title => {
                // Show starfield + nebula + HUD + sprites on title (hide BG1 arena border)
                mmio_write16(DISPCNT, (1 << 6) | (1 << 8) | (1 << 10) | (1 << 11) | (1 << 12));

                // Orbiting demo sprites on title screen
                let a = (frame * 2) as u8;
                set_sprite(0, 112 + (cos256(a) >> 4), 82 + (sin256(a) >> 5), 0, 1 << 14, 0, 1, 0);
                set_sprite(1, 104, 74, 1 << 10, 2 << 14, 12, 1, 2); // Semi-transparent aura!

                draw_text(sb_hud, 9, 3, "STAR WARDEN", 32, 1);
                draw_text(sb_hud, 5, 5, "ORBITAL TEMPLE DEFENCE", 32, 0);
                draw_text(sb_hud, 8, 13, "HI SCORE:", 32, 0);
                draw_u32(sb_hud, 18, 13, hi_score, 5, 32, 1);
                draw_text(sb_hud, 5, 16, "START/A: PLAY GAME", 32, 1);
                draw_text(sb_hud, 5, 18, "SELECT:  SOUND DECK", 32, 0);

                if (pressed & (KEY_START | KEY_A)) != 0 {
                    clear_hud();
                    hide_all_sprites();
                    screen = Screen::Play;
                    score = 0;
                    wave = 1;
                    hp = 8;
                    px = 120 * 256;
                    py = 112 * 256;
                    dash_timer = 0;
                    dash_cd = 0;
                    invuln = 30;
                    bolts = [Bolt { active: false, x: 0, y: 0, vx: 0, vy: 0 }; 8];
                    spawn_wave(wave, px, py, &mut foes);
                } else if (pressed & KEY_SELECT) != 0 {
                    clear_hud();
                    hide_all_sprites();
                    screen = Screen::SoundDeck;
                    mute_mask = 0;
                }
            }

            Screen::SoundDeck => {
                mmio_write16(DISPCNT, (1 << 6) | (1 << 8) | (1 << 10) | (1 << 11) | (1 << 12));
                if (held & (KEY_SELECT | KEY_START)) == (KEY_SELECT | KEY_START) || (pressed & KEY_B) != 0 {
                    clear_hud();
                    screen = Screen::Title;
                    continue;
                }
                if (pressed & KEY_DOWN) != 0 {
                    cursor = (cursor + 1) % 6;
                }
                if (pressed & KEY_UP) != 0 {
                    cursor = (cursor + 5) % 6;
                }
                if (pressed & KEY_A) != 0 {
                    mute_mask ^= 1 << cursor;
                }
                if (pressed & (KEY_LEFT | KEY_RIGHT)) != 0 {
                    let p = if (pressed & KEY_RIGHT) != 0 { 0xFE20 } else { 0xFC80 };
                    mmio_write16(TM0CNT_L, p);
                }

                draw_text(sb_hud, 6, 1, "GBAWASM SOUND DECK", 32, 1);
                draw_text(sb_hud, 2, 3, "A:MUTE  L/R:RATE  B:EXIT", 32, 0);
                const NAMES: [&str; 6] = ["PSG1 PULSE", "PSG2 ARP  ", "PSG3 WAVE ", "PSG4 NOISE", "DSA  SYNTH", "DSB  SUB  "];
                for (ch, name) in NAMES.iter().enumerate() {
                    let row = 5 + ch * 2;
                    draw_text(sb_hud, 1, row, if cursor == ch { ">" } else { " " }, 32, 1);
                    draw_text(sb_hud, 2, row, name, 32, if (mute_mask & (1 << ch)) == 0 { 1 } else { 0 });
                    let bars = if (mute_mask & (1 << ch)) != 0 { 0 } else { levels[ch] as usize };
                    for b in 0..14usize {
                        let t = if b >= bars {
                            0
                        } else if b < 8 {
                            6 | (4 << 12)
                        } else if b < 11 {
                            7 | (4 << 12)
                        } else {
                            8 | (4 << 12)
                        };
                        mmio_write16(sb_hud + (row * 32 + 14 + b) * 2, t);
                    }
                }
            }

            Screen::Play => {
                mmio_write16(DISPCNT, (1 << 6) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12));
                mmio_write16(BG1HOFS, 0);
                mmio_write16(BG1VOFS, 0);
                if (held & (KEY_SELECT | KEY_START)) == (KEY_SELECT | KEY_START) {
                    clear_hud();
                    hide_all_sprites();
                    screen = Screen::Title;
                    continue;
                }

                let spd = if dash_timer > 0 { 560 } else { 320 };
                let mut mx = 0i32;
                let mut my = 0i32;
                if (held & KEY_LEFT) != 0 {
                    mx = -1;
                }
                if (held & KEY_RIGHT) != 0 {
                    mx = 1;
                }
                if (held & KEY_UP) != 0 {
                    my = -1;
                }
                if (held & KEY_DOWN) != 0 {
                    my = 1;
                }
                if (mx != 0 || my != 0) && (held & (KEY_L | KEY_R)) == 0 {
                    aim_dx = mx;
                    aim_dy = my;
                }
                let move_spd = if mx != 0 && my != 0 { (spd * 181) >> 8 } else { spd };
                px = (px + mx * move_spd).clamp(16 * 256, 224 * 256);
                py = (py + my * move_spd).clamp(20 * 256, 144 * 256);

                if (pressed & KEY_B) != 0 && dash_cd == 0 {
                    dash_timer = 30;
                    dash_cd = 42;
                    invuln = invuln.max(36);
                }
                dash_timer = dash_timer.saturating_sub(1);
                dash_cd = dash_cd.saturating_sub(1);
                invuln = invuln.saturating_sub(1);
                fire_cd = fire_cd.saturating_sub(1);

                if (held & KEY_A) != 0 && fire_cd == 0 {
                    // Main shot + subtle spread shot from Wave 2 onward
                    let spreads: &[(i32, i32)] = if wave >= 2 {
                        &[(0, 0), (-aim_dy * 220, aim_dx * 220)]
                    } else {
                        &[(0, 0)]
                    };
                    let mut fired = false;
                    for &(sx_v, sy_v) in spreads {
                        if let Some(b) = bolts.iter_mut().find(|b| !b.active) {
                            b.active = true;
                            b.x = px;
                            b.y = py;
                            b.vx = aim_dx * 1250 + sx_v;
                            b.vy = aim_dy * 1250 + sy_v;
                            fired = true;
                        }
                    }
                    if fired {
                        fire_cd = 5;
                        mmio_write16(SOUND1CNT_L, 0x007B);
                        mmio_write16(SOUND1CNT_H, 0xC180);
                        mmio_write16(SOUND1CNT_X, 0x8740);
                    }
                }

                for b in &mut bolts {
                    if !b.active {
                        continue;
                    }
                    b.x += b.vx;
                    b.y += b.vy;
                    if !(6 * 256..=234 * 256).contains(&b.x) || !(10 * 256..=154 * 256).contains(&b.y) {
                        b.active = false;
                    }
                }

                let mut any_alive = false;
                for f in &mut foes {
                    if !f.active {
                        continue;
                    }
                    any_alive = true;
                    f.phase = f.phase.wrapping_add(2);
                    if f.spawn_wait > 0 {
                        f.spawn_wait -= 1;
                    } else {
                        let dx = (px - f.x).signum();
                        let dy = (py - f.y).signum();
                        let mut fspd = if f.kind == 1 { 55 } else { 62 + (wave as i32 * 5).min(55) };
                        if dx != 0 && dy != 0 {
                            fspd = (fspd * 181) >> 8;
                        }
                        f.x = (f.x + dx * fspd + (cos256(f.phase) >> 3)).clamp(14 * 256, 226 * 256);
                        f.y = (f.y + dy * fspd + (sin256(f.phase) >> 3)).clamp(18 * 256, 146 * 256);
                    }

                    let shot_r = if f.kind == 1 { 24 * 256 } else { 16 * 256 };
                    for b in &mut bolts {
                        if b.active && (b.x - f.x).abs() < shot_r && (b.y - f.y).abs() < shot_r {
                            b.active = false;
                            f.hp -= 1;
                            if f.hp <= 0 {
                                f.active = false;
                                score += if f.kind == 1 { 500 } else { 100 };
                                if score > hi_score {
                                    hi_score = score;
                                    save_hi_score(hi_score);
                                }
                                mmio_write16(SOUND4CNT_L, 0xF200);
                                mmio_write16(SOUND4CNT_H, 0x8035);
                                break;
                            }
                        }
                    }

                    // Active phase-shield zaps drones on contact!
                    if f.active && dash_timer > 0 && f.kind == 0 && (px - f.x).abs() < 18 * 256 && (py - f.y).abs() < 18 * 256 {
                        f.active = false;
                        score += 100;
                        if score > hi_score {
                            hi_score = score;
                            save_hi_score(hi_score);
                        }
                        mmio_write16(SOUND4CNT_L, 0xF200);
                        mmio_write16(SOUND4CNT_H, 0x8035);
                    }

                    let hurt_r = if f.kind == 1 { 14 * 256 } else { 8 * 256 };
                    if f.active && f.spawn_wait == 0 && invuln == 0 && (px - f.x).abs() < hurt_r && (py - f.y).abs() < hurt_r {
                        hp -= 1;
                        invuln = 75;
                        if hp <= 0 {
                            clear_hud();
                            hide_all_sprites();
                            screen = Screen::Title;
                            break;
                        }
                    }
                }

                if screen == Screen::Title {
                    continue;
                }

                if !any_alive {
                    let heal = if wave.is_multiple_of(3) { 2 } else { 1 };
                    hp = (hp + heal).min(8);
                    wave += 1;
                    spawn_wave(wave, px, py, &mut foes);
                }

                // Render player + semi-transparent shield + bolts + foes
                let sx = (px >> 8) - 8;
                let sy = (py >> 8) - 8;
                if (invuln & 2) == 0 {
                    set_sprite(0, sx, sy, 0, 1 << 14, 0, 1, 0);
                } else {
                    mmio_write16(OAM, 2 << 8);
                }
                if dash_timer > 0 {
                    set_sprite(1, sx - 8, sy - 8, 1 << 10, 2 << 14, 12, 1, 2);
                } else {
                    mmio_write16(OAM + 8, 2 << 8);
                }

                for (i, b) in bolts.iter().enumerate() {
                    if b.active {
                        set_sprite(2 + i, (b.x >> 8) - 4, (b.y >> 8) - 4, 0, 0, 8, 1, 2);
                    } else {
                        mmio_write16(OAM + (2 + i) * 8, 2 << 8);
                    }
                }

                for (i, f) in foes.iter().enumerate() {
                    let oam_i = 12 + i;
                    if !f.active || (f.spawn_wait > 0 && (f.spawn_wait & 2) != 0) {
                        mmio_write16(OAM + oam_i * 8, 2 << 8);
                    } else if f.kind == 1 {
                        set_sprite(oam_i, (f.x >> 8) - 16, (f.y >> 8) - 16, 0, 2 << 14, 12, 1, 3);
                    } else {
                        set_sprite(oam_i, (f.x >> 8) - 8, (f.y >> 8) - 8, 0, 1 << 14, 4, 1, 1);
                    }
                }

                draw_text(sb_hud, 1, 1, "HP", 32, 0);
                draw_u32(sb_hud, 4, 1, hp as u32, 1, 32, 1);
                draw_text(sb_hud, 7, 1, "WV", 32, 0);
                draw_u32(sb_hud, 10, 1, wave, 2, 32, 1);
                draw_text(sb_hud, 14, 1, "SC", 32, 0);
                draw_u32(sb_hud, 17, 1, score, 5, 32, 1);
                draw_text(sb_hud, 23, 1, "HI", 32, 0);
                draw_u32(sb_hud, 26, 1, hi_score, 4, 32, 1);
            }
        }
    }
}
