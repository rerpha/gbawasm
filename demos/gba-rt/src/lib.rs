//! Minimal `no_std` runtime for standalone GBA homebrew demos (`thumbv4t-none-eabi`).
#![no_std]
#![allow(clippy::identity_op, clippy::too_many_arguments)]

use core::arch::{asm, global_asm};
use core::ptr::{read_volatile, write_volatile};

// SDK-style save tag (4-byte aligned) so emulators & flashcarts allocate 32 KiB SRAM
#[repr(align(4))]
pub struct SaveTag(pub [u8; 12]);
#[used]
pub static SAVE_TAG: SaveTag = SaveTag(*b"SRAM_V113\0\0\0");

global_asm!(
    r#"
    .section .header, "ax"
    .arm
    .global _header
_header:
    b _start
    .space 0xBC

    .section .boot, "ax"
    .arm
    .global _start
_start:
    mov r0, #0x12
    msr cpsr_c, r0
    ldr sp, =0x03007FA0
    mov r0, #0x1F
    msr cpsr_c, r0
    ldr sp, =0x03007F00

    ldr r0, =0x04000204
    ldr r1, =0x4317
    strh r1, [r0]

    ldr r0, =__sidata
    ldr r1, =__sdata
    ldr r2, =__edata
1:
    cmp r1, r2
    bhs 2f
    ldr r3, [r0], #4
    str r3, [r1], #4
    b 1b
2:
    ldr r1, =__sbss
    ldr r2, =__ebss
    mov r3, #0
3:
    cmp r1, r2
    bhs 4f
    str r3, [r1], #4
    b 3b
4:
    ldr r0, =0x03007FFC
    ldr r1, =_irq_trampoline
    str r1, [r0]

    ldr r0, =__gba_main
    orr r0, r0, #1
    bx r0

    .section .iwram, "ax"
    .arm
    .global _irq_trampoline
_irq_trampoline:
    mov r0, #0x04000000
    add r2, r0, #0x200
    ldrh r1, [r2, #0]
    ldrh r3, [r2, #2]
    and r1, r1, r3
    strh r1, [r2, #2]
    ldrh r3, [r0, #-8]
    orr r3, r3, r1
    strh r3, [r0, #-8]
    push {{r0, lr}}
    mov r0, r1
    ldr r2, =__gba_irq
    orr r2, r2, #1
    mov lr, pc
    bx r2
    pop {{r0, lr}}
    bx lr
"#
);

static mut IRQ_CB: Option<fn(u16)> = None;

#[no_mangle]
pub extern "C" fn __gba_irq(flags: u16) {
    unsafe {
        if let Some(cb) = read_volatile(&raw const IRQ_CB) {
            cb(flags);
        }
    }
}

pub fn set_irq_handler(cb: Option<fn(u16)>) {
    unsafe {
        write_volatile(&raw mut IRQ_CB, cb);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

// ------------------------------------------------------------------ MMIO
pub const DISPCNT: usize = 0x0400_0000;
pub const DISPSTAT: usize = 0x0400_0004;
pub const VCOUNT: usize = 0x0400_0006;
pub const BG0CNT: usize = 0x0400_0008;
pub const BG1CNT: usize = 0x0400_000A;
pub const BG2CNT: usize = 0x0400_000C;
pub const BG3CNT: usize = 0x0400_000E;
pub const BG0HOFS: usize = 0x0400_0010;
pub const BG0VOFS: usize = 0x0400_0012;
pub const BG1HOFS: usize = 0x0400_0014;
pub const BG1VOFS: usize = 0x0400_0016;
pub const BG2HOFS: usize = 0x0400_0018;
pub const BG2VOFS: usize = 0x0400_001A;
pub const BG3HOFS: usize = 0x0400_001C;
pub const BG3VOFS: usize = 0x0400_001E;
pub const BG2PA: usize = 0x0400_0020;
pub const BG2PB: usize = 0x0400_0022;
pub const BG2PC: usize = 0x0400_0024;
pub const BG2PD: usize = 0x0400_0026;
pub const BG2X: usize = 0x0400_0028;
pub const BG2Y: usize = 0x0400_002C;
pub const WIN0H: usize = 0x0400_0040;
pub const WIN0V: usize = 0x0400_0044;
pub const WININ: usize = 0x0400_0048;
pub const WINOUT: usize = 0x0400_004A;
pub const BLDCNT: usize = 0x0400_0050;
pub const BLDALPHA: usize = 0x0400_0052;
pub const BLDY: usize = 0x0400_0054;

pub const SOUND1CNT_L: usize = 0x0400_0060;
pub const SOUND1CNT_H: usize = 0x0400_0062;
pub const SOUND1CNT_X: usize = 0x0400_0064;
pub const SOUND2CNT_L: usize = 0x0400_0068;
pub const SOUND2CNT_H: usize = 0x0400_006C;
pub const SOUND3CNT_L: usize = 0x0400_0070;
pub const SOUND3CNT_H: usize = 0x0400_0072;
pub const SOUND3CNT_X: usize = 0x0400_0074;
pub const SOUND4CNT_L: usize = 0x0400_0078;
pub const SOUND4CNT_H: usize = 0x0400_007C;
pub const SOUNDCNT_L: usize = 0x0400_0080;
pub const SOUNDCNT_H: usize = 0x0400_0082;
pub const SOUNDCNT_X: usize = 0x0400_0084;
pub const WAVE_RAM: usize = 0x0400_0090;
pub const FIFO_A: usize = 0x0400_00A0;
pub const FIFO_B: usize = 0x0400_00A4;

pub const DMA1SAD: usize = 0x0400_00BC;
pub const DMA1DAD: usize = 0x0400_00C0;
pub const DMA1CNT_H: usize = 0x0400_00C6;
pub const DMA2SAD: usize = 0x0400_00C8;
pub const DMA2DAD: usize = 0x0400_00CC;
pub const DMA2CNT_H: usize = 0x0400_00D2;

pub const TM0CNT_L: usize = 0x0400_0100;
pub const TM0CNT_H: usize = 0x0400_0102;
pub const KEYINPUT: usize = 0x0400_0130;
pub const IE: usize = 0x0400_0200;
pub const IME: usize = 0x0400_0208;

pub const PRAM_BG: usize = 0x0500_0000;
pub const PRAM_OBJ: usize = 0x0500_0200;
pub const VRAM: usize = 0x0600_0000;
pub const VRAM_OBJ: usize = 0x0601_0000;
pub const OAM: usize = 0x0700_0000;
pub const SRAM: usize = 0x0E00_0000;

pub const KEY_A: u16 = 1 << 0;
pub const KEY_B: u16 = 1 << 1;
pub const KEY_SELECT: u16 = 1 << 2;
pub const KEY_START: u16 = 1 << 3;
pub const KEY_RIGHT: u16 = 1 << 4;
pub const KEY_LEFT: u16 = 1 << 5;
pub const KEY_UP: u16 = 1 << 6;
pub const KEY_DOWN: u16 = 1 << 7;
pub const KEY_R: u16 = 1 << 8;
pub const KEY_L: u16 = 1 << 9;

pub const IRQ_VBLANK: u16 = 1 << 0;
pub const IRQ_HBLANK: u16 = 1 << 1;

#[inline]
pub fn mmio_write16(addr: usize, val: u16) {
    unsafe { write_volatile(addr as *mut u16, val) }
}

#[inline]
pub fn mmio_read16(addr: usize) -> u16 {
    unsafe { read_volatile(addr as *const u16) }
}

#[inline]
pub fn mmio_write32(addr: usize, val: u32) {
    unsafe { write_volatile(addr as *mut u32, val) }
}

#[inline]
pub fn sram_read8(off: usize) -> u8 {
    unsafe { read_volatile((SRAM + off) as *const u8) }
}

#[inline]
pub fn sram_write8(off: usize, val: u8) {
    unsafe { write_volatile((SRAM + off) as *mut u8, val) }
}

pub fn sram_read32(off: usize) -> u32 {
    u32::from_le_bytes([sram_read8(off), sram_read8(off + 1), sram_read8(off + 2), sram_read8(off + 3)])
}

pub fn sram_write32(off: usize, val: u32) {
    for (i, b) in val.to_le_bytes().into_iter().enumerate() {
        sram_write8(off + i, b);
    }
}

#[inline]
pub const fn rgb15(r: u16, g: u16, b: u16) -> u16 {
    (r & 31) | ((g & 31) << 5) | ((b & 31) << 10)
}

#[inline]
pub fn keys_held() -> u16 {
    !mmio_read16(KEYINPUT) & 0x03FF
}

#[inline]
pub fn vblank_wait() {
    unsafe {
        asm!("swi #5", out("r0") _, out("r1") _, out("r2") _, out("r3") _, options(nostack));
    }
}

#[inline]
pub fn div_i32(num: i32, den: i32) -> i32 {
    let q: i32;
    unsafe {
        asm!(
            "swi #6",
            inout("r0") num => q,
            inout("r1") den => _,
            out("r3") _,
            options(pure, nomem, nostack)
        );
    }
    q
}

pub fn hide_all_sprites() {
    for i in 0..128 {
        mmio_write16(OAM + i * 8, 2 << 8);
    }
}

pub fn set_sprite(idx: usize, x: i32, y: i32, attr0_extra: u16, attr1_extra: u16, tile: u16, prio: u16, pal: u16) {
    let base = OAM + idx * 8;
    let y8 = (y as u16) & 0xFF;
    let x9 = (x as u16) & 0x1FF;
    mmio_write16(base, y8 | attr0_extra);
    mmio_write16(base + 2, x9 | attr1_extra);
    mmio_write16(base + 4, (tile & 0x3FF) | ((prio & 3) << 10) | ((pal & 0xF) << 12));
}

pub fn set_obj_affine(mat: usize, pa: i16, pb: i16, pc: i16, pd: i16) {
    let base = OAM + mat * 32;
    mmio_write16(base + 6, pa as u16);
    mmio_write16(base + 14, pb as u16);
    mmio_write16(base + 22, pc as u16);
    mmio_write16(base + 30, pd as u16);
}

// Quarter-wave 64-entry sine table (0..64 -> 0..=256 in 8.8 fixed point)
const SIN_Q: [i16; 65] = [
    0, 6, 13, 19, 25, 31, 38, 44, 50, 56, 62, 68, 74, 80, 86, 92,
    98, 104, 109, 115, 121, 126, 132, 137, 142, 147, 152, 157, 162, 167, 172, 177,
    181, 185, 190, 194, 198, 202, 206, 209, 213, 216, 220, 223, 226, 229, 231, 234,
    237, 239, 241, 243, 245, 247, 248, 250, 251, 252, 253, 254, 255, 255, 256, 256, 256,
];

#[inline]
pub fn sin256(angle: u8) -> i32 {
    let q = angle >> 6;
    let i = (angle & 63) as usize;
    match q {
        0 => SIN_Q[i] as i32,
        1 => SIN_Q[64 - i] as i32,
        2 => -(SIN_Q[i] as i32),
        _ => -(SIN_Q[64 - i] as i32),
    }
}

#[inline]
pub fn cos256(angle: u8) -> i32 {
    sin256(angle.wrapping_add(64))
}

// ------------------------------------------------------------------ 8x8 pixel font
// Compact 1bpp glyphs for ASCII 32..=90 (' '..='Z'), 8 bytes per glyph (MSB = leftmost pixel).
pub const FONT_8X8: [[u8; 8]; 59] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x18, 0x00], // '!'
    [0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00], // '"'
    [0x6C, 0xFE, 0x6C, 0x6C, 0xFE, 0x6C, 0x00, 0x00], // '#'
    [0x18, 0x7E, 0x58, 0x3C, 0x1A, 0x7E, 0x18, 0x00], // '$'
    [0x62, 0x66, 0x0C, 0x18, 0x30, 0x66, 0x46, 0x00], // '%'
    [0x38, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0x76, 0x00], // '&'
    [0x18, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00], // '\''
    [0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00], // '('
    [0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00], // ')'
    [0x00, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0x00, 0x00], // '*'
    [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00], // '+'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30], // ','
    [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00], // '-'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00], // '.'
    [0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0, 0x00, 0x00], // '/'
    [0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x3C, 0x00], // '0'
    [0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00], // '1'
    [0x3C, 0x66, 0x06, 0x1C, 0x30, 0x66, 0x7E, 0x00], // '2'
    [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00], // '3'
    [0x0C, 0x1C, 0x3C, 0x6C, 0x7E, 0x0C, 0x0C, 0x00], // '4'
    [0x7E, 0x60, 0x7C, 0x06, 0x06, 0x66, 0x3C, 0x00], // '5'
    [0x3C, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x3C, 0x00], // '6'
    [0x7E, 0x66, 0x06, 0x0C, 0x18, 0x18, 0x18, 0x00], // '7'
    [0x3C, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x3C, 0x00], // '8'
    [0x3C, 0x66, 0x66, 0x3E, 0x06, 0x0C, 0x38, 0x00], // '9'
    [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00], // ':'
    [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x30, 0x00], // ';'
    [0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x00], // '<'
    [0x00, 0x00, 0x7E, 0x00, 0x7E, 0x00, 0x00, 0x00], // '='
    [0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x00], // '>'
    [0x3C, 0x66, 0x0C, 0x18, 0x18, 0x00, 0x18, 0x00], // '?'
    [0x3C, 0x66, 0x6E, 0x6E, 0x60, 0x62, 0x3C, 0x00], // '@'
    [0x18, 0x3C, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x00], // 'A'
    [0x7C, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x7C, 0x00], // 'B'
    [0x3C, 0x66, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00], // 'C'
    [0x78, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0x78, 0x00], // 'D'
    [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x7E, 0x00], // 'E'
    [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x60, 0x00], // 'F'
    [0x3C, 0x66, 0x60, 0x6E, 0x66, 0x66, 0x3E, 0x00], // 'G'
    [0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00], // 'H'
    [0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00], // 'I'
    [0x1E, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0x00], // 'J'
    [0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x00], // 'K'
    [0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00], // 'L'
    [0xC6, 0xEE, 0xFE, 0xD6, 0xC6, 0xC6, 0xC6, 0x00], // 'M'
    [0x66, 0x76, 0x7E, 0x7E, 0x6E, 0x66, 0x66, 0x00], // 'N'
    [0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00], // 'O'
    [0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x00], // 'P'
    [0x3C, 0x66, 0x66, 0x66, 0x6A, 0x6C, 0x36, 0x00], // 'Q'
    [0x7C, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x00], // 'R'
    [0x3C, 0x66, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0x00], // 'S'
    [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00], // 'T'
    [0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00], // 'U'
    [0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00], // 'V'
    [0xC6, 0xC6, 0xC6, 0xD6, 0xFE, 0xEE, 0xC6, 0x00], // 'W'
    [0x66, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x66, 0x00], // 'X'
    [0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x00], // 'Y'
    [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0x00], // 'Z'
];

/// Upload the 59-glyph 4bpp font (fg = index 1, shadow = index 2) into `char_base_addr` starting at `first_tile`.
pub fn upload_font_4bpp(char_base_addr: usize, first_tile: usize) {
    for (gi, glyph) in FONT_8X8.iter().enumerate() {
        let tile_addr = char_base_addr + (first_tile + gi) * 32;
        for (ry, &bits) in glyph.iter().enumerate() {
            let mut row = 0u32;
            for rx in 0..8 {
                let on = ((bits >> (7 - rx)) & 1) != 0;
                let shadow = !on && rx > 0 && ry > 0 && ((glyph[ry - 1] >> (7 - (rx - 1))) & 1) != 0;
                let nib = if on { 1u32 } else if shadow { 2 } else { 0 };
                row |= nib << (rx * 4);
            }
            mmio_write32(tile_addr + ry * 4, row);
        }
    }
}

pub fn draw_text(screen_base_addr: usize, tx: usize, ty: usize, text: &str, first_tile: u16, pal_bank: u16) {
    for (i, b) in text.bytes().enumerate() {
        if tx + i >= 32 || ty >= 32 {
            break;
        }
        let ch = b.to_ascii_uppercase();
        let idx = if (b' '..=b'Z').contains(&ch) { (ch - b' ') as u16 } else { 0 };
        let entry = (first_tile + idx) | ((pal_bank & 0xF) << 12);
        mmio_write16(screen_base_addr + (ty * 32 + tx + i) * 2, entry);
    }
}

pub fn draw_u32(screen_base_addr: usize, tx: usize, ty: usize, mut val: u32, digits: usize, first_tile: u16, pal_bank: u16) {
    for d in (0..digits).rev() {
        let c = (val % 10) as u16;
        val /= 10;
        let entry = (first_tile + (b'0' - b' ') as u16 + c) | ((pal_bank & 0xF) << 12);
        if tx + d < 32 {
            mmio_write16(screen_base_addr + (ty * 32 + tx + d) * 2, entry);
        }
    }
}
