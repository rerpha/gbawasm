//! Skyward Drift — Mode-7 pseudo-3D island glider & time-trial racer for gbawasm.
//!
//! Uses Mode 1:
//! - BG0: 4bpp HUD + sky gradient + clouds + title/lap overlays
//! - BG2: 8bpp 512x512 affine island/track map with per-scanline HBlank perspective
//! - OAM: hardware affine banking glider sprite, shadow, and 3D projected ring gates
//! - APU: 4-channel PSG chiptune + DirectSound stereo turbine/wind synth
//! - SRAM: saves best 3-lap time per course (`GWSD` magic)
#![no_std]
#![no_main]

use core::ptr::{read_volatile, write_volatile};
use gba_rt::*;

const HORIZON_Y: usize = 52;
const SAVE_MAGIC: u32 = 0x4453_5747; // "GWSD"

// Precomputed perspective scale table for scanlines HORIZON_Y..160 (8.8 fixed-point distance)
const DIST_TABLE: [i32; 160] = {
    let mut t = [256i32; 160];
    let mut y = 0;
    while y < 160 {
        if y >= HORIZON_Y {
            let dy = (y - HORIZON_Y + 6) as i32;
            t[y] = (48 * 256) / dy;
        }
        y += 1;
    }
    t
};

struct Cam {
    x: i32, // 16.8 world coords (0..512*256)
    y: i32,
    cos: i32,
    sin: i32,
    alt_scale: i32,
}

static mut ACTIVE_CAM: Cam = Cam { x: 256 * 256, y: 380 * 256, cos: 256, sin: 0, alt_scale: 256 };

fn hblank_mode7(flags: u16) {
    if (flags & IRQ_HBLANK) == 0 {
        return;
    }
    let vc = mmio_read16(VCOUNT) as usize;
    let next_y = (vc + 1) % 228;
    if !(HORIZON_Y..160).contains(&next_y) {
        // Sky region above horizon: turn off BG2 so BG1 sky gradient + clouds shine through!
        mmio_write16(DISPCNT, 1 | (1 << 6) | (1 << 8) | (1 << 9) | (1 << 12));
        mmio_write16(BLDCNT, 0);
        return;
    }
    mmio_write16(DISPCNT, 1 | (1 << 6) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 12));
    // Soft atmospheric haze near the horizon (lines HORIZON_Y..HORIZON_Y+14)
    if next_y < HORIZON_Y + 14 {
        let haze = (14 - (next_y - HORIZON_Y)) as u16;
        mmio_write16(BLDCNT, (1 << 2) | (2 << 6)); // Brighten BG2 toward horizon sky
        mmio_write16(BLDY, haze);
    } else {
        mmio_write16(BLDCNT, 0);
    }

    let cam = unsafe { read_volatile(&raw const ACTIVE_CAM) };
    let dist = (DIST_TABLE[next_y] * cam.alt_scale) >> 8;
    // Forward vector = (sin, -cos); Right vector = (cos, sin)
    let step = (dist * 180) >> 8;
    let pa = ((cam.cos * step) >> 8) as i16;
    let pc = ((cam.sin * step) >> 8) as i16;

    // Center of scanline is 120 pixels wide; project forward by `dist * 72`
    let fwd_x = (cam.sin * dist * 56) >> 8;
    let fwd_y = (-cam.cos * dist * 56) >> 8;
    let rx = cam.x + fwd_x - (pa as i32) * 120;
    let ry = cam.y + fwd_y - (pc as i32) * 120;

    mmio_write16(BG2PA, pa as u16);
    mmio_write16(BG2PB, 0);
    mmio_write16(BG2PC, pc as u16);
    mmio_write16(BG2PD, 0);
    mmio_write32(BG2X, rx as u32);
    mmio_write32(BG2Y, ry as u32);
}

const COURSES: [(&str, u16, u16, u16); 3] = [
    ("EMERALD ATOLL", rgb15(4, 15, 28), rgb15(6, 24, 10), rgb15(28, 26, 16)),
    ("AMBER CANYON",  rgb15(20, 9, 4),  rgb15(24, 14, 6), rgb15(30, 22, 12)),
    ("STARLIGHT BAY", rgb15(4, 4, 16),  rgb15(10, 8, 24), rgb15(20, 24, 31)),
];

const WAYPOINTS: [(i32, i32); 8] = [
    (256, 380),
    (390, 340),
    (420, 210),
    (350, 100),
    (200, 90),
    (100, 160),
    (95, 300),
    (165, 390),
];

// DirectSound 64-byte looping turbine waveform in EWRAM/IWRAM
#[repr(align(4))]
struct WaveBuf([i8; 64]);
static mut TURBINE_WAVE: WaveBuf = WaveBuf([0; 64]);

const MELODY: [u16; 16] = [
    1546, 1650, 1714, 1797, 1714, 1650, 1546, 1379,
    1546, 1714, 1797, 1860, 1837, 1797, 1714, 1650,
];
const BASS: [u16; 8] = [1048, 1048, 1253, 1253, 1379, 1379, 1253, 1155];

fn setup_audio() {
    mmio_write16(SOUNDCNT_X, 0x0080);
    mmio_write16(SOUNDCNT_L, 0xFF77);
    // PSG 100% + DirectSound A 50% L+R on Timer 0 + FIFO A reset
    mmio_write16(SOUNDCNT_H, 0x0B02);

    // Fill soft warm triangle/chorus drone into TURBINE_WAVE
    unsafe {
        let mut i = 0;
        while i < 64 {
            let tri = if i < 32 { -24 + (i as i8) * 3 / 2 } else { 24 - ((i - 32) as i8) * 3 / 2 };
            write_volatile(&raw mut TURBINE_WAVE.0[i], tri);
            i += 1;
        }
        mmio_write32(DMA1SAD, (&raw const TURBINE_WAVE.0) as usize as u32);
    }
    mmio_write32(DMA1DAD, FIFO_A as u32);
    mmio_write16(DMA1CNT_H, (1 << 15) | (3 << 12) | (1 << 9) | (1 << 10));
    mmio_write16(TM0CNT_L, 0xFC80);
    mmio_write16(TM0CNT_H, 0x0080);

    // Load Wave RAM for Ch3 bass
    mmio_write16(SOUND3CNT_L, 0x0000);
    for i in 0..8 {
        let v: u16 = if i < 4 { 0xDFEC } else { 0x3212 };
        mmio_write16(WAVE_RAM + i * 2, v);
    }
    mmio_write16(SOUND3CNT_L, 0x00C0);
    mmio_write16(SOUND3CNT_H, 0x2000);
}

fn tick_music(frame: u32, speed: i32) {
    // Modulate turbine pitch with glider speed!
    let period = (1100 - (speed * 2)).clamp(380, 1200) as u16;
    mmio_write16(TM0CNT_L, 0u16.wrapping_sub(period));
    // Re-point DMA1SAD every 2 frames so the 64-byte loop repeats cleanly
    if (frame & 1) == 0 {
        mmio_write16(DMA1CNT_H, 0);
        unsafe {
            mmio_write32(DMA1SAD, (&raw const TURBINE_WAVE.0) as usize as u32);
        }
        mmio_write16(DMA1CNT_H, (1 << 15) | (3 << 12) | (1 << 9) | (1 << 10));
    }

    if (frame % 10) == 0 {
        let step = ((frame / 10) as usize) & 15;
        let note = MELODY[step];
        mmio_write16(SOUND1CNT_L, 0x0000);
        mmio_write16(SOUND1CNT_H, 0x8380); // 50% duty, gentle decay
        mmio_write16(SOUND1CNT_X, 0x8000 | note);

        if (step & 1) == 0 {
            let b = BASS[(step / 2) & 7];
            mmio_write16(SOUND3CNT_X, 0x8000 | b);
        }
        if (step & 3) == 2 {
            // Soft hi-hat tick on Ch4
            mmio_write16(SOUND4CNT_L, 0x5100);
            mmio_write16(SOUND4CNT_H, 0xC012);
        }
    }
}

fn setup_graphics(course: usize) {
    let (_, water_col, land_col, sand_col) = COURSES[course];

    // BG Palettes:
    // Pal 0 (4bpp HUD white): 1=white, 2=dark shadow
    // Pal 1 (4bpp HUD gold):  1=gold,  2=dark shadow
    // Pal 2 (4bpp sky bands): 1..15 sky gradient!
    mmio_write16(PRAM_BG, rgb15(9, 15, 29));
    mmio_write16(PRAM_BG + 2, rgb15(31, 31, 31));
    mmio_write16(PRAM_BG + 4, rgb15(2, 3, 6));

    mmio_write16(PRAM_BG + 32 + 2, rgb15(31, 27, 6));
    mmio_write16(PRAM_BG + 32 + 4, rgb15(4, 2, 1));

    for i in 1..16u16 {
        let r = 4 + (i * 18) / 15;
        let g = 9 + (i * 18) / 15;
        let b = (22 + (i * 9) / 15).min(31);
        mmio_write16(PRAM_BG + 64 + (i as usize) * 2, rgb15(r, g, b));
    }

    // 8bpp Affine BG2 palette entries (indices 64..128)
    mmio_write16(PRAM_BG + 64 * 2, water_col);
    mmio_write16(PRAM_BG + 65 * 2, water_col ^ rgb15(2, 3, 2));
    mmio_write16(PRAM_BG + 66 * 2, sand_col);
    mmio_write16(PRAM_BG + 67 * 2, land_col);
    mmio_write16(PRAM_BG + 68 * 2, land_col ^ rgb15(2, 4, 2));
    mmio_write16(PRAM_BG + 69 * 2, rgb15(12, 12, 15)); // Track asphalt
    mmio_write16(PRAM_BG + 70 * 2, rgb15(31, 9, 9));   // Red curb
    mmio_write16(PRAM_BG + 71 * 2, rgb15(31, 31, 31)); // White curb / finish
    mmio_write16(PRAM_BG + 72 * 2, rgb15(6, 29, 31));  // Cyan boost pad

    // Charblock 0 (0x0600_0000): 4bpp tiles for BG0 & BG1
    // Tile 0: empty; Tiles 1..15: solid sky gradient tiles; Tiles 32..91: 8x8 font
    mmio_write32(VRAM, 0);
    for t in 1..16usize {
        let nib = t as u32;
        let row = nib * 0x1111_1111;
        for r in 0..8 {
            mmio_write32(VRAM + t * 32 + r * 4, row);
        }
    }
    upload_font_4bpp(VRAM, 32);

    // Charblock 1 (0x0600_4000): 8bpp tiles for Affine BG2 (tiles 1..=8)
    for r in 0..64 {
        mmio_write16(VRAM + 0x4000 + r, 0);
    }
    // Tile 1: water ripple; Tile 2: sand; Tile 3: grass/canyon; Tile 4: asphalt; Tile 5: curb; Tile 6: boost; Tile 7: finish checker
    for t in 1..=7usize {
        let base = VRAM + 0x4000 + t * 64;
        for py in 0..8usize {
            for px in (0..8usize).step_by(2) {
                let c0 = tile_pixel_8bpp(t, px, py);
                let c1 = tile_pixel_8bpp(t, px + 1, py);
                mmio_write16(base + py * 8 + px, (c0 as u16) | ((c1 as u16) << 8));
            }
        }
    }

    // Screenblock 24 (0x0600_C000): BG1 sky backdrop above horizon + distant mountains
    let sb_sky = VRAM + 24 * 0x800;
    for ty in 0..32usize {
        for tx in 0..32usize {
            let band = if ty < 8 { (ty * 2 + 1).min(15) as u16 } else { 15 };
            mmio_write16(sb_sky + (ty * 32 + tx) * 2, band | (2 << 12));
        }
    }

    // Screenblock 25 (0x0600_C800): BG0 transparent HUD text layer
    let sb_hud = VRAM + 25 * 0x800;
    for i in 0..1024 {
        mmio_write16(sb_hud + i * 2, 0);
    }

    // Screenblocks 16..20 (0x0600_8000, 4 KiB = 64x64 tiles = 512x512 px): Affine BG2 island & track!
    let sb_aff = VRAM + 16 * 0x800;
    for ty in 0..64i32 {
        for tx in (0..64i32).step_by(2) {
            let t0 = map_tile(tx, ty);
            let t1 = map_tile(tx + 1, ty);
            let off = ((ty as usize) * 64 + (tx as usize)) & !1;
            mmio_write16(sb_aff + off, (t0 as u16) | ((t1 as u16) << 8));
        }
    }

    // OBJ Palette & Sprite Tiles (0x0601_0000):
    // Pal 0: Glider (crimson/white/cyan jet); Pal 1: Gold Ring Gate; Pal 2: Shadow
    mmio_write16(PRAM_OBJ + 2, rgb15(30, 30, 31)); // 1: fuselage white
    mmio_write16(PRAM_OBJ + 4, rgb15(29, 6, 8));   // 2: wing crimson
    mmio_write16(PRAM_OBJ + 6, rgb15(6, 26, 31));  // 3: canopy/thruster cyan
    mmio_write16(PRAM_OBJ + 8, rgb15(31, 22, 4));  // 4: afterburner flame

    mmio_write16(PRAM_OBJ + 32 + 2, rgb15(31, 26, 4));
    mmio_write16(PRAM_OBJ + 32 + 4, rgb15(31, 14, 2));

    mmio_write16(PRAM_OBJ + 64 + 2, rgb15(2, 4, 6));

    build_sprites_vram();

    // Configure Mode 1: BG0 (prio 0, HUD), BG1 (prio 3, Sky), BG2 (prio 1, Affine 512x512 wrap), OBJ 1D
    mmio_write16(BG0CNT, 25 << 8);
    mmio_write16(BG1CNT, 3 | (24 << 8));
    mmio_write16(BG2CNT, 1 | (1 << 2) | (16 << 8) | (1 << 13) | (2 << 14));
    mmio_write16(DISPCNT, 1 | (1 << 6) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 12));
}

fn tile_pixel_8bpp(t: usize, px: usize, py: usize) -> u8 {
    match t {
        1 => if ((px + py) & 3) == 0 { 65 } else { 64 }, // Water
        2 => 66,                                         // Sand
        3 => if ((px ^ py) & 3) == 0 { 68 } else { 67 }, // Grass/rock
        4 => 69,                                         // Track
        5 => if ((px + py) & 4) == 0 { 70 } else { 71 }, // Red/white curb
        6 => if ((px + py) & 2) == 0 { 72 } else { 69 }, // Cyan boost
        _ => if ((px >> 1) ^ (py >> 1)) & 1 == 0 { 71 } else { 69 }, // Finish checker
    }
}

fn map_tile(tx: i32, ty: i32) -> u8 {
    // Oval/figure-ish island loop around center (32, 30)
    let dx = tx - 32;
    let dy = ty - 30;
    let r2 = dx * dx + (dy * dy * 5) / 4;
    // Finish line at bottom straight (tx in 30..34, ty in 44..51)
    if (31..=33).contains(&tx) && (44..=51).contains(&ty) {
        return 7;
    }
    // Track ring: r2 in 160..290
    if (165..=285).contains(&r2) {
        if r2 <= 178 || r2 >= 272 {
            return 5; // Curb
        }
        if (tx + ty) % 19 == 0 {
            return 6; // Boost pad
        }
        return 4; // Asphalt
    }
    // Island interior & outer beach
    if r2 < 460 {
        if !(45..=390).contains(&r2) { 2 } else { 3 }
    } else {
        1 // Ocean
    }
}

fn build_sprites_vram() {
    // Tile 0..16 (32x32 4bpp = 16 tiles in 1D): Delta-wing Sky Glider!
    for py in 0..32i32 {
        for px in 0..32i32 {
            let ty = (py / 8) as usize;
            let tx = (px / 8) as usize;
            let tile = ty * 4 + tx;
            let dx = (px - 16).abs();
            let wing_span = (py - 4) * 3 / 4;
            let col = if (5..=26).contains(&py) && dx <= wing_span {
                if dx <= 2 && py < 18 {
                    3 // Canopy
                } else if dx <= 3 {
                    1 // Fuselage
                } else if py >= 24 && dx <= 5 {
                    4 // Thrusters
                } else {
                    2 // Crimson delta wings
                }
            } else {
                0
            };
            write_obj_nibble(tile, (px & 7) as usize, (py & 7) as usize, col);
        }
    }

    // Tile 16..20 (16x16 4bpp = 4 tiles): Floating Gold Gate Ring!
    for py in 0..16i32 {
        for px in 0..16i32 {
            let tile = 16 + ((py / 8) * 2 + (px / 8)) as usize;
            let dx = px - 8;
            let dy = py - 8;
            let d2 = dx * dx + dy * dy;
            let col = if (24..=58).contains(&d2) {
                if d2 < 38 { 1 } else { 2 }
            } else {
                0
            };
            write_obj_nibble(tile, (px & 7) as usize, (py & 7) as usize, col);
        }
    }
}

fn write_obj_nibble(tile: usize, px: usize, py: usize, nib: u16) {
    let addr = VRAM_OBJ + tile * 32 + py * 4 + ((px >> 1) & !1);
    let cur = mmio_read16(addr);
    let shift = (px & 3) * 4;
    let next = (cur & !(0xF << shift)) | ((nib & 0xF) << shift);
    mmio_write16(addr, next);
}

fn load_best_frames(course: usize) -> u32 {
    if sram_read32(0) != SAVE_MAGIC {
        return 99 * 60;
    }
    let v = sram_read32(4 + course * 4);
    if v == 0 || v > 99 * 60 { 99 * 60 } else { v }
}

fn save_best_frames(course: usize, frames: u32) {
    if sram_read32(0) != SAVE_MAGIC {
        sram_write32(0, SAVE_MAGIC);
        for c in 0..3 {
            sram_write32(4 + c * 4, 99 * 60);
        }
    }
    sram_write32(4 + course * 4, frames);
}

#[no_mangle]
pub extern "C" fn __gba_main() -> ! {
    hide_all_sprites();
    setup_audio();

    let mut course = 0usize;
    setup_graphics(course);

    set_irq_handler(Some(hblank_mode7));
    mmio_write16(DISPSTAT, (1 << 3) | (1 << 4)); // VBlank + HBlank IRQs
    mmio_write16(IE, IRQ_VBLANK | IRQ_HBLANK);
    mmio_write16(IME, 1);

    let sb_hud = VRAM + 25 * 0x800;

    // State
    let mut in_race = false;
    let mut x = 256 * 256i32;
    let mut y = 384 * 256i32;
    let mut angle: u8 = 64; // Facing right along bottom straight
    let mut speed: i32 = 160;
    let mut bank: i32 = 0;
    let mut wp_idx = 1usize;
    let mut lap = 1u32;
    let mut race_frames = 0u32;
    let mut best_frames = load_best_frames(course);
    let mut frame = 0u32;
    let mut prev_keys = keys_held();

    loop {
        vblank_wait();
        frame = frame.wrapping_add(1);
        let held = keys_held();
        let pressed = held & !prev_keys;
        prev_keys = held;

        // Animate ocean shimmer in BG2 palette
        let wave_pulse = ((frame >> 4) & 3) as u16;
        let (_, base_water, _, _) = COURSES[course];
        mmio_write16(PRAM_BG + 65 * 2, base_water.wrapping_add(wave_pulse << 5));

        if !in_race {
            // Attract mode camera orbits the island smoothly!
            angle = angle.wrapping_add(1);
            x = (256 + ((cos256(angle) * 145) >> 8)) * 256;
            y = (240 + ((sin256(angle) * 145) >> 8)) * 256;
            speed = 180;

            if (pressed & (KEY_LEFT | KEY_RIGHT)) != 0 {
                course = if (pressed & KEY_RIGHT) != 0 { (course + 1) % 3 } else { (course + 2) % 3 };
                setup_graphics(course);
                best_frames = load_best_frames(course);
            }
            if (pressed & (KEY_START | KEY_A)) != 0 {
                in_race = true;
                x = 256 * 256;
                y = 384 * 256;
                angle = 64;
                speed = 0;
                wp_idx = 1;
                lap = 1;
                race_frames = 0;
                for i in 0..1024 {
                    mmio_write16(sb_hud + i * 2, 0);
                }
            }

            draw_text(sb_hud, 7, 2, "SKYWARD DRIFT", 32, 1);
            draw_text(sb_hud, 4, 4, "< ", 32, 0);
            draw_text(sb_hud, 6, 4, COURSES[course].0, 32, 1);
            draw_text(sb_hud, 20, 4, " >", 32, 0);
            draw_text(sb_hud, 6, 6, "BEST:", 32, 0);
            draw_u32(sb_hud, 12, 6, best_frames / 60, 2, 32, 1);
            draw_text(sb_hud, 14, 6, ".", 32, 1);
            draw_u32(sb_hud, 15, 6, ((best_frames % 60) * 100) / 60, 2, 32, 1);
            draw_text(sb_hud, 4, 17, "PRESS START OR A TO FLY", 32, 1);
        } else {
            race_frames = race_frames.saturating_add(1);

            // Steering & banking
            let turn = if (held & (KEY_L | KEY_R)) != 0 { 3 } else { 2 };
            if (held & KEY_LEFT) != 0 {
                angle = angle.wrapping_sub(turn);
                bank = (bank - 3).max(-22);
            } else if (held & KEY_RIGHT) != 0 {
                angle = angle.wrapping_add(turn);
                bank = (bank + 3).min(22);
            } else if bank > 0 {
                bank -= 2;
            } else if bank < 0 {
                bank += 2;
            }

            if (held & KEY_L) != 0 {
                x -= cos256(angle) * 2;
                y -= sin256(angle) * 2;
            }
            if (held & KEY_R) != 0 {
                x += cos256(angle) * 2;
                y += sin256(angle) * 2;
            }

            // Check terrain under glider for boost pad or off-track drag
            let tx = (x >> 11) & 63;
            let ty = (y >> 11) & 63;
            let terrain = map_tile(tx, ty);
            let max_spd = match terrain {
                6 => 420,          // Boost pad!
                4 | 5 | 7 => 300,  // Track
                _ => 190,          // Off-track sand/grass/water
            };

            if (held & KEY_A) != 0 {
                speed = (speed + 8).min(max_spd);
            } else if (held & KEY_B) != 0 {
                speed = (speed - 12).max(40);
            } else {
                speed = (speed - 3).max(0);
            }
            if terrain == 6 {
                speed = 420;
            }

            x = (x + ((sin256(angle) * speed) >> 7)) & (512 * 256 - 1);
            y = (y - ((cos256(angle) * speed) >> 7)) & (512 * 256 - 1);

            // Waypoint progression around the island
            let (wx, wy) = WAYPOINTS[wp_idx];
            let dx = (x >> 8) - wx;
            let dy = (y >> 8) - wy;
            if dx * dx + dy * dy < 65 * 65 {
                wp_idx = (wp_idx + 1) % WAYPOINTS.len();
                if wp_idx == 1 {
                    if lap == 3 {
                        if race_frames < best_frames {
                            best_frames = race_frames;
                            save_best_frames(course, best_frames);
                        }
                        in_race = false;
                        for i in 0..1024 {
                            mmio_write16(sb_hud + i * 2, 0);
                        }
                        continue;
                    }
                    lap += 1;
                }
            }

            if (pressed & KEY_SELECT) != 0 {
                in_race = false;
                for i in 0..1024 {
                    mmio_write16(sb_hud + i * 2, 0);
                }
                continue;
            }

            draw_text(sb_hud, 1, 1, "LAP", 32, 0);
            draw_u32(sb_hud, 5, 1, lap, 1, 32, 1);
            draw_text(sb_hud, 6, 1, "/3", 32, 0);

            draw_text(sb_hud, 10, 1, "TIME", 32, 0);
            draw_u32(sb_hud, 15, 1, race_frames / 60, 2, 32, 1);
            draw_text(sb_hud, 17, 1, ".", 32, 1);
            draw_u32(sb_hud, 18, 1, ((race_frames % 60) * 100) / 60, 2, 32, 1);

            draw_text(sb_hud, 22, 1, "KT", 32, 0);
            draw_u32(sb_hud, 25, 1, (speed as u32) * 2, 3, 32, 1);
        }

        // Update active Mode-7 camera for next frame's HBlank interrupts
        let cam_back_x = x - sin256(angle) * 28;
        let cam_back_y = y + cos256(angle) * 28;
        unsafe {
            write_volatile(
                &raw mut ACTIVE_CAM,
                Cam {
                    x: cam_back_x,
                    y: cam_back_y,
                    cos: cos256(angle),
                    sin: sin256(angle),
                    alt_scale: 240 + ((speed >> 3) & 0x3F),
                },
            );
        }
        mmio_write16(BG1HOFS, (angle as u16) * 2);

        // Player affine glider sprite (32x32, double-size affine at center bottom)
        let roll = (bank as u8).wrapping_mul(1);
        let ca = cos256(roll) as i16;
        let sa = sin256(roll) as i16;
        set_obj_affine(0, ca, -sa, sa, ca);
        let bob = (sin256((frame as u8).wrapping_mul(4)) >> 6) as i32;
        set_sprite(0, 120 - 32, 98 + bob, 3 << 8, 2 << 14, 0, 0, 0);

        // Project next waypoint ring gate in 3D!
        let (wx, wy) = WAYPOINTS[wp_idx];
        let rel_x = wx - (cam_back_x >> 8);
        let rel_y = wy - (cam_back_y >> 8);
        let fwd = (rel_x * sin256(angle) - rel_y * cos256(angle)) >> 8;
        let side = (rel_x * cos256(angle) + rel_y * sin256(angle)) >> 8;
        if (18..260).contains(&fwd) {
            let sx = 120 + div_i32(side * 96, fwd) - 16;
            let sy = HORIZON_Y as i32 + div_i32(44 * 48, fwd) - 16;
            let inv_scale = ((fwd * 3).clamp(140, 640)) as i16;
            set_obj_affine(1, inv_scale, 0, 0, inv_scale);
            set_sprite(1, sx, sy, 3 << 8, (1 << 9) | (1 << 14), 16, 1, 1);
        } else {
            mmio_write16(OAM + 8, 2 << 8);
        }

        tick_music(frame, speed);
    }
}
