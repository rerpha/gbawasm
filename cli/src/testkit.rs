//! Self-made GBA test programs and tiny ARM assembler.
//! Zero copyrighted bytes: the header logo area (`0x04..0x9F`) is left zeroed.
#![allow(clippy::too_many_arguments)]

use std::collections::HashMap;

pub mod asm {
    use super::HashMap;

    pub const R0: u32 = 0;
    pub const R1: u32 = 1;
    pub const R2: u32 = 2;
    pub const R3: u32 = 3;
    pub const R4: u32 = 4;
    pub const R5: u32 = 5;
    pub const R6: u32 = 6;
    pub const R7: u32 = 7;
    pub const R8: u32 = 8;
    pub const R9: u32 = 9;
    pub const R10: u32 = 10;
    pub const R11: u32 = 11;
    pub const R12: u32 = 12;
    pub const SP: u32 = 13;
    pub const LR: u32 = 14;
    pub const PC: u32 = 15;

    pub const COND_EQ: u32 = 0x0;
    pub const COND_NE: u32 = 0x1;
    pub const COND_CS: u32 = 0x2;
    pub const COND_CC: u32 = 0x3;
    pub const COND_LT: u32 = 0xB;
    pub const COND_GE: u32 = 0xA;
    pub const COND_AL: u32 = 0xE;

    pub struct Asm {
        pub code: Vec<u32>,
        labels: HashMap<String, usize>,
        fixups: Vec<(usize, String, u32, bool)>,
    }

    impl Default for Asm {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Asm {
        pub fn new() -> Self {
            Asm { code: vec![], labels: HashMap::new(), fixups: vec![] }
        }

        pub fn label(&mut self, name: &str) {
            assert!(self.labels.insert(name.to_string(), self.code.len()).is_none(), "duplicate label {}", name);
        }

        pub fn emit(&mut self, w: u32) {
            self.code.push(w);
        }

        fn dp_imm(&mut self, cond: u32, op: u32, s: bool, rn: u32, rd: u32, imm8: u8, rot_half: u32) {
            self.emit((cond << 28) | (1 << 25) | (op << 21) | ((s as u32) << 20) | (rn << 16) | (rd << 12) | ((rot_half & 0xF) << 8) | imm8 as u32);
        }

        fn dp_reg(&mut self, cond: u32, op: u32, s: bool, rn: u32, rd: u32, rm: u32, shift: u32) {
            self.emit((cond << 28) | (op << 21) | ((s as u32) << 20) | (rn << 16) | (rd << 12) | ((shift & 0xFF) << 4) | rm);
        }

        pub fn mov_imm(&mut self, rd: u32, imm8: u8) {
            self.dp_imm(COND_AL, 0xD, false, 0, rd, imm8, 0);
        }

        /// Load any 32-bit constant into `rd` in up to 4 immediate instructions.
        pub fn li(&mut self, rd: u32, val: u32) {
            self.mov_imm(rd, (val & 0xFF) as u8);
            for byte_idx in 1..4u32 {
                let b = ((val >> (byte_idx * 8)) & 0xFF) as u8;
                if b != 0 {
                    // ROR by (32 - byte_idx*8) == rot_half = (16 - byte_idx*4) & 0xF
                    let rot = (16 - byte_idx * 4) & 0xF;
                    self.dp_imm(COND_AL, 0xC, false, rd, rd, b, rot); // ORR
                }
            }
        }

        pub fn add_imm(&mut self, rd: u32, rn: u32, imm8: u8) {
            self.dp_imm(COND_AL, 0x4, false, rn, rd, imm8, 0);
        }

        pub fn sub_imm(&mut self, rd: u32, rn: u32, imm8: u8) {
            self.dp_imm(COND_AL, 0x2, false, rn, rd, imm8, 0);
        }

        pub fn subs_imm(&mut self, rd: u32, rn: u32, imm8: u8) {
            self.dp_imm(COND_AL, 0x2, true, rn, rd, imm8, 0);
        }

        pub fn cmp_imm(&mut self, rn: u32, imm8: u8) {
            self.dp_imm(COND_AL, 0xA, true, rn, 0, imm8, 0);
        }

        pub fn cmp_reg(&mut self, rn: u32, rm: u32) {
            self.dp_reg(COND_AL, 0xA, true, rn, 0, rm, 0);
        }

        pub fn tst_imm(&mut self, rn: u32, imm8: u8, rot_half: u32) {
            self.dp_imm(COND_AL, 0x8, true, rn, 0, imm8, rot_half);
        }

        pub fn add_reg(&mut self, rd: u32, rn: u32, rm: u32) {
            self.dp_reg(COND_AL, 0x4, false, rn, rd, rm, 0);
        }

        pub fn orr_reg(&mut self, rd: u32, rn: u32, rm: u32, lsl: u32) {
            self.dp_reg(COND_AL, 0xC, false, rn, rd, rm, (lsl & 0x1F) << 3);
        }

        pub fn eor_reg(&mut self, rd: u32, rn: u32, rm: u32) {
            self.dp_reg(COND_AL, 0x1, false, rn, rd, rm, 0);
        }

        pub fn mul(&mut self, rd: u32, rm: u32, rs: u32) {
            self.emit((COND_AL << 28) | (rd << 16) | (rs << 8) | 0x90 | rm);
        }

        pub fn str32(&mut self, rd: u32, rn: u32, off: u16) {
            self.emit((COND_AL << 28) | (0b0101_1000 << 20) | (rn << 16) | (rd << 12) | (off as u32 & 0xFFF));
        }

        pub fn ldr32(&mut self, rd: u32, rn: u32, off: u16) {
            self.emit((COND_AL << 28) | (0b0101_1001 << 20) | (rn << 16) | (rd << 12) | (off as u32 & 0xFFF));
        }

        pub fn strh(&mut self, rd: u32, rn: u32, off: u8) {
            let hi = ((off >> 4) & 0xF) as u32;
            let lo = (off & 0xF) as u32;
            self.emit((COND_AL << 28) | (0b0001_1100 << 20) | (rn << 16) | (rd << 12) | (hi << 8) | 0xB0 | lo);
        }

        pub fn strh_cond(&mut self, cond: u32, rd: u32, rn: u32, off: u8) {
            let hi = ((off >> 4) & 0xF) as u32;
            let lo = (off & 0xF) as u32;
            self.emit((cond << 28) | (0b0001_1100 << 20) | (rn << 16) | (rd << 12) | (hi << 8) | 0xB0 | lo);
        }

        pub fn ldrh(&mut self, rd: u32, rn: u32, off: u8) {
            let hi = ((off >> 4) & 0xF) as u32;
            let lo = (off & 0xF) as u32;
            self.emit((COND_AL << 28) | (0b0001_1101 << 20) | (rn << 16) | (rd << 12) | (hi << 8) | 0xB0 | lo);
        }

        pub fn bx(&mut self, rm: u32) {
            self.emit(0xE12F_FF10 | rm);
        }

        pub fn swi(&mut self, num: u8) {
            self.emit(0xEF00_0000 | ((num as u32) << 16));
        }

        pub fn b_cond(&mut self, cond: u32, label: &str) {
            self.fixups.push((self.code.len(), label.to_string(), cond, false));
            self.emit(0);
        }

        pub fn b(&mut self, label: &str) {
            self.b_cond(COND_AL, label);
        }

        pub fn bl(&mut self, label: &str) {
            self.fixups.push((self.code.len(), label.to_string(), COND_AL, true));
            self.emit(0);
        }

        pub fn finish(mut self) -> Vec<u32> {
            for (idx, name, cond, link) in self.fixups {
                let target = *self.labels.get(&name).unwrap_or_else(|| panic!("missing label {}", name));
                let off = (target as i32 - (idx as i32 + 2)) as u32 & 0x00FF_FFFF;
                self.code[idx] = (cond << 28) | (0b101 << 25) | ((link as u32) << 24) | off;
            }
            self.code
        }
    }
}

/// Wrap ARM machine words (starting at `0x080000C0`) in a valid `.gba` header.
/// Bytes `0x04..0x9F` are zeroed so no Nintendo logo data is included.
pub fn make_rom(title: &str, game_code: &[u8; 4], code: &[u32]) -> Vec<u8> {
    let mut rom = vec![0u8; 0xC0 + code.len() * 4];
    // 0x00: B 0xC0 -> offset = (0xC0 - 8) / 4 = 0x2E
    rom[0..4].copy_from_slice(&0xEA00_002Eu32.to_le_bytes());
    let tb = title.as_bytes();
    let n = tb.len().min(12);
    rom[0xA0..0xA0 + n].copy_from_slice(&tb[..n]);
    rom[0xAC..0xB0].copy_from_slice(game_code);
    rom[0xB0..0xB2].copy_from_slice(b"00");
    rom[0xB2] = 0x96;
    rom[0xBD] = rom[0xA0..0xBD].iter().fold(0u8, |acc, &b| acc.wrapping_sub(b)).wrapping_sub(0x19);
    for (i, &w) in code.iter().enumerate() {
        let o = 0xC0 + i * 4;
        rom[o..o + 4].copy_from_slice(&w.to_le_bytes());
    }
    rom
}

/// Expected `(x, y, 0xRRGGBB)` pixels painted by [`demo_rom`] (with `lcd_color == false`).
/// 5-bit `v` expands as `(v << 3) | (v >> 2)`: 31 -> 0xFF, 16 -> 0x84, 4 -> 0x21, 0 -> 0x00.
pub const DEMO_PIXELS: &[(u32, u32, u32)] = &[
    (20, 20, 0xFF2121),   // Top-left quadrant: red (31, 4, 4)
    (200, 20, 0x21FF21),  // Top-right quadrant: green (4, 31, 4)
    (20, 130, 0x2121FF),  // Bottom-left quadrant: blue (4, 4, 31)
    (200, 130, 0xFFFF21), // Bottom-right quadrant: yellow (31, 31, 4)
    (120, 80, 0xFFFFFF),  // Center badge: white (31, 31, 31)
];

const fn bgr555(r: u16, g: u16, b: u16) -> u32 {
    (r | (g << 5) | (b << 10)) as u32
}

/// Self-made Mode 3 test card ROM.
pub fn demo_rom() -> Vec<u8> {
    use asm::*;
    let mut a = Asm::new();
    // DISPCNT = Mode 3 | BG2 (0x0403)
    a.li(R0, 0x0400_0000);
    a.li(R1, 0x0403);
    a.strh(R1, R0, 0);

    // Enable VBlank IRQ so VBlankIntrWait works
    a.li(R1, 1 << 3);
    a.strh(R1, R0, 4); // DISPSTAT VBlank IRQ
    // Enable fast ROM waitstates + prefetch (WAITCNT = 0x4317)
    a.li(R2, 0x0400_0200);
    a.li(R1, 0x4317);
    a.strh(R1, R2, 4);
    a.mov_imm(R1, 1);
    a.strh(R1, R2, 0); // IE = VBlank
    a.strh(R1, R2, 8); // IME = 1

    a.li(R4, 0x0600_0000); // VRAM cursor
    a.mov_imm(R5, 0);      // y = 0

    a.label("y_loop");
    a.mov_imm(R6, 0);      // x = 0
    a.label("x_loop");

    // Center white badge: 104 <= x < 136 && 64 <= y < 96
    a.cmp_imm(R6, 104);
    a.b_cond(COND_CC, "quads");
    a.cmp_imm(R6, 136);
    a.b_cond(COND_CS, "quads");
    a.cmp_imm(R5, 64);
    a.b_cond(COND_CC, "quads");
    a.cmp_imm(R5, 96);
    a.b_cond(COND_CS, "quads");
    a.li(R7, bgr555(31, 31, 31));
    a.b("plot");

    a.label("quads");
    a.cmp_imm(R5, 80);
    a.b_cond(COND_CS, "bot_half");
    a.cmp_imm(R6, 120);
    a.b_cond(COND_CS, "tr");
    a.li(R7, bgr555(31, 4, 4));
    a.b("plot");
    a.label("tr");
    a.li(R7, bgr555(4, 31, 4));
    a.b("plot");

    a.label("bot_half");
    a.cmp_imm(R6, 120);
    a.b_cond(COND_CS, "br");
    a.li(R7, bgr555(4, 4, 31));
    a.b("plot");
    a.label("br");
    a.li(R7, bgr555(31, 31, 4));

    a.label("plot");
    a.strh(R7, R4, 0);
    a.add_imm(R4, R4, 2);
    a.add_imm(R6, R6, 1);
    a.cmp_imm(R6, 240);
    a.b_cond(COND_CC, "x_loop");

    a.add_imm(R5, R5, 1);
    a.cmp_imm(R5, 160);
    a.b_cond(COND_CC, "y_loop");

    a.label("spin");
    a.swi(0x05); // VBlankIntrWait
    a.b("spin");

    make_rom("GBAWASM DEMO", b"GWDM", &a.finish())
}

/// Interactive visual controller test ROM (`controller.gba`):
/// Draws a GBA handheld on screen and lights each of the 10 buttons (`A, B,
/// Select, Start, Right, Left, Up, Down, R, L`) whenever held, plus plays a tone!
pub mod controller_layout {
    // Center coordinates of each indicator rectangle on the 240x160 canvas
    pub const BTN_COORDS: [(u32, u32); 10] = [
        (206, 76),  // 0: A
        (184, 88),  // 1: B
        (96, 132),  // 2: Select
        (132, 132), // 3: Start
        (56, 82),   // 4: Right
        (24, 82),   // 5: Left
        (40, 66),   // 6: Up
        (40, 98),   // 7: Down
        (196, 24),  // 8: R
        (32, 24),   // 9: L
    ];
    pub const COLOR_ON_BGR555: u16 = 31 | (26 << 5) | (6 << 10);  // Bright gold/amber
    pub const COLOR_OFF_BGR555: u16 = 5 | (6 << 5) | (9 << 10);   // Dim slate
}

pub fn controller_demo_rom() -> Vec<u8> {
    use asm::*;
    use controller_layout::*;

    let mut a = Asm::new();
    // Mode 3 | BG2, VBlank IRQ, audio master on
    a.li(R0, 0x0400_0000);
    a.li(R1, 0x0403);
    a.strh(R1, R0, 0);
    a.li(R1, 1 << 3);
    a.strh(R1, R0, 4);
    a.li(R2, 0x0400_0200);
    a.li(R1, 0x4317);
    a.strh(R1, R2, 4);
    a.mov_imm(R1, 1);
    a.strh(R1, R2, 0);
    a.strh(R1, R2, 8);

    // Audio master enable + PSG routing
    a.li(R2, 0x0400_0080);
    a.mov_imm(R1, 0x80);
    a.strh(R1, R2, 4); // SOUNDCNT_X = 0x80
    a.li(R1, 0x1177);
    a.strh(R1, R2, 0); // SOUNDCNT_L = Ch1 L+R
    a.mov_imm(R1, 0x02);
    a.strh(R1, R2, 2); // SOUNDCNT_H = 100% PSG

    // Fill background (240*160 pixels) with dark indigo shell + center screen frame
    a.li(R4, 0x0600_0000);
    a.mov_imm(R5, 0);
    a.label("bg_y");
    a.mov_imm(R6, 0);
    a.label("bg_x");

    // Outer border vs GBA shell (x in 12..228, y in 16..146)
    a.li(R7, bgr555(2, 2, 4));
    a.cmp_imm(R6, 12);
    a.b_cond(COND_CC, "bg_px");
    a.cmp_imm(R6, 228);
    a.b_cond(COND_CS, "bg_px");
    a.cmp_imm(R5, 16);
    a.b_cond(COND_CC, "bg_px");
    a.cmp_imm(R5, 146);
    a.b_cond(COND_CS, "bg_px");
    a.li(R7, bgr555(8, 7, 18)); // Classic indigo GBA shell!

    // Inner miniature screen (x in 76..164, y in 42..116)
    a.cmp_imm(R6, 76);
    a.b_cond(COND_CC, "bg_px");
    a.cmp_imm(R6, 164);
    a.b_cond(COND_CS, "bg_px");
    a.cmp_imm(R5, 42);
    a.b_cond(COND_CC, "bg_px");
    a.cmp_imm(R5, 116);
    a.b_cond(COND_CS, "bg_px");
    a.li(R7, bgr555(3, 8, 10));

    a.label("bg_px");
    a.strh(R7, R4, 0);
    a.add_imm(R4, R4, 2);
    a.add_imm(R6, R6, 1);
    a.cmp_imm(R6, 240);
    a.b_cond(COND_CC, "bg_x");
    a.add_imm(R5, R5, 1);
    a.cmp_imm(R5, 160);
    a.b_cond(COND_CC, "bg_y");

    a.mov_imm(R11, 0); // Previous held mask

    // Frame loop: read KEYINPUT, draw all 10 button boxes, chirp on new button press
    a.label("frame");
    a.swi(0x05);
    a.li(R0, 0x0400_0130);
    a.ldrh(R8, R0, 0);
    // R8 = ~KEYINPUT & 0x3FF -> EOR with 0x3FF
    a.li(R9, 0x03FF);
    a.eor_reg(R8, R8, R9);

    // If a new button was just pressed ((R8 & !R11) != 0 -> R8 != R11 and R8 != 0), play note
    a.cmp_reg(R8, R11);
    a.b_cond(COND_EQ, "draw_btns");
    a.mov_imm(R11, 0);
    a.add_reg(R11, R11, R8);
    a.cmp_imm(R8, 0);
    a.b_cond(COND_EQ, "draw_btns");
    a.li(R0, 0x0400_0062);
    a.li(R1, 0xA280); // Duty 50%, env decay
    a.strh(R1, R0, 0);
    a.li(R1, 0xC680); // Trigger + length
    a.add_reg(R1, R1, R8);
    a.strh(R1, R0, 2);

    a.label("draw_btns");
    for (bit, &(cx, cy)) in BTN_COORDS.iter().enumerate() {
        let label_on = format!("btn_on_{}", bit);
        let label_go = format!("btn_go_{}", bit);
        let label_yl = format!("btn_yl_{}", bit);
        let label_xl = format!("btn_xl_{}", bit);

        if bit < 8 {
            a.tst_imm(R8, 1u8 << bit, 0);
        } else {
            // bit 8..9 -> imm8 = 1<<(bit-8), rotated right by 24 (= rot_half 12)
            a.tst_imm(R8, 1u8 << (bit - 8), 12);
        }
        a.b_cond(COND_NE, &label_on);
        a.li(R7, COLOR_OFF_BGR555 as u32);
        a.b(&label_go);
        a.label(&label_on);
        a.li(R7, COLOR_ON_BGR555 as u32);

        a.label(&label_go);
        // Paint a 12x12 square centered at (cx, cy) -> top-left (cx - 6, cy - 6)
        let x0 = cx - 6;
        let y0 = cy - 6;
        let base_addr = 0x0600_0000 + (y0 * 240 + x0) * 2;
        a.li(R4, base_addr);
        a.mov_imm(R5, 12);
        a.label(&label_yl);
        a.mov_imm(R6, 0);
        a.label(&label_xl);
        a.strh(R7, R4, 0);
        a.add_imm(R4, R4, 2);
        a.add_imm(R6, R6, 1);
        a.cmp_imm(R6, 12);
        a.b_cond(COND_CC, &label_xl);
        // Advance R4 by (240 - 12)*2 = 456 = 228 + 228
        a.add_imm(R4, R4, 228);
        a.add_imm(R4, R4, 228);
        a.subs_imm(R5, R5, 1);
        a.b_cond(COND_NE, &label_yl);
    }

    a.b("frame");

    make_rom("CONTROLLER", b"GWCT", &a.finish())
}

/// CPU/memory benchmark ROM (`alu-bench.gba`).
pub fn alu_bench_rom() -> Vec<u8> {
    use asm::*;
    let mut a = Asm::new();
    a.li(R0, 0x0400_0000);
    a.li(R1, 0x0403);
    a.strh(R1, R0, 0);

    a.li(R4, 0x0300_0000);
    a.mov_imm(R5, 1);
    a.label("outer");
    a.li(R6, 4096);
    a.label("inner");
    a.add_reg(R5, R5, R6);
    a.eor_reg(R5, R5, R6);
    a.mul(R7, R5, R6);
    a.str32(R7, R4, 0);
    a.ldr32(R7, R4, 0);
    a.subs_imm(R6, R6, 1);
    a.b_cond(COND_NE, "inner");
    a.b("outer");

    make_rom("ALU BENCH", b"GWBN", &a.finish())
}
