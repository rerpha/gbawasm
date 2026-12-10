//! Free built-in GBA BIOS (ARM7 vectors + IRQ/IntrWait stub) and HLE SWI implementations.
//!
//! Contains zero Nintendo code or data. When a user supplies their own 16 KiB
//! GBA BIOS dump, the CPU runs that image directly instead.

use crate::bus::Bus;
use crate::cpu::Cpu;

pub const BIOS_SIZE: usize = 16 * 1024;
/// Address inside our free BIOS where `Cpu` dispatches non-blocking HLE SWIs.
pub const HLE_TRAP_ADDR: u32 = 0x0000_0114;
/// BIOS open-bus latch while inside a user IRQ handler (`SUBS PC, LR, #4` prefetched).
pub const BIOS_IRQ_DURING_LATCH: u32 = 0xE25E_F004;
/// BIOS open-bus latch after returning from the BIOS IRQ wrapper (`LDRB R12, [LR, #-2]`).
pub const BIOS_IRQ_AFTER_LATCH: u32 = 0xE55E_C002;
/// Address fetched right after a BIOS SWI finishes (`MOV R2, #4`).
pub const BIOS_SWI_LATCH: u32 = 0xE3A0_2004;

/// Assemble a clean, copyright-free 16 KiB ARM7 BIOS ROM.
pub fn make_free_bios() -> Vec<u8> {
    let mut rom = vec![0u8; BIOS_SIZE];
    let mut put = |addr: usize, inst: u32| {
        rom[addr..addr + 4].copy_from_slice(&inst.to_le_bytes());
    };
    let b_to = |from: u32, to: u32| -> u32 {
        let off = ((to as i32 - (from as i32 + 8)) >> 2) as u32 & 0x00FF_FFFF;
        0xEA00_0000 | off
    };

    // Exception vectors
    put(0x00, b_to(0x00, 0x80)); // Reset
    put(0x04, 0xE1B0_F00E);      // Undefined: MOVS PC, LR
    put(0x08, b_to(0x08, 0x110)); // SWI
    put(0x18, b_to(0x18, 0x128)); // IRQ

    // 0x0080: Reset handler — set SVC/IRQ/SYS stacks and jump to 0x08000000
    let reset: &[u32] = &[
        0xE3A0_00D3, // MOV R0, #0xD3 (SVC, IRQ+FIQ masked)
        0xE129_F000, // MSR CPSR_fc, R0
        0xE3A0_D303, // MOV SP, #0x0C000000 -> wait: build 0x03007FE0 cleanly:
        0xE3A0_D403, // MOV SP, #0x03000000
        0xE28D_D901, // ADD SP, SP, #0x4000
        0xE28D_DA03, // ADD SP, SP, #0x3000
        0xE28D_DC0F, // ADD SP, SP, #0x0F00
        0xE28D_D0E0, // ADD SP, SP, #0x00E0 -> SP_svc = 0x03007FE0
        0xE3A0_00D2, // MOV R0, #0xD2 (IRQ mode)
        0xE129_F000, // MSR CPSR_fc, R0
        0xE3A0_D403, // MOV SP, #0x03000000
        0xE28D_D901, // ADD SP, SP, #0x4000
        0xE28D_DA03, // ADD SP, SP, #0x3000
        0xE28D_DC0F, // ADD SP, SP, #0x0F00
        0xE28D_D0A0, // ADD SP, SP, #0x00A0 -> SP_irq = 0x03007FA0
        0xE3A0_001F, // MOV R0, #0x1F (SYS mode, IRQs enabled)
        0xE129_F000, // MSR CPSR_fc, R0
        0xE3A0_D403, // MOV SP, #0x03000000
        0xE28D_D901, // ADD SP, SP, #0x4000
        0xE28D_DA03, // ADD SP, SP, #0x3000
        0xE28D_DC0F, // ADD SP, SP, #0x0F00 -> SP_sys = 0x03007F00
        0xE3A0_0000, // MOV R0, #0
        0xE3A0_E302, // MOV LR, #0x08000000
        0xE12F_FF1E, // BX LR
    ];
    for (i, &w) in reset.iter().enumerate() {
        put(0x80 + i * 4, w);
    }

    // 0x0110: SWI entry
    //   0x0110: STMDB SP!, {R11, R12, LR}
    //   0x0114: NOP (intercepted by Cpu when custom_bios == false; may branch to 0x0160 for IntrWait)
    //   0x0118: LDMIA SP!, {R11, R12, LR}
    //   0x011C: MOVS PC, LR
    //   0x0120: MOV R2, #4 (post-SWI prefetch word -> BIOS_SWI_LATCH)
    put(0x110, 0xE92D_5800);
    put(0x114, 0xE1A0_0000);
    put(0x118, 0xE8BD_5800);
    put(0x11C, 0xE1B0_F00E);
    put(0x120, BIOS_SWI_LATCH);

    // 0x0128: Hardware IRQ dispatcher (exact GBA ABI)
    //   0x0128: STMDB SP!, {R0-R3, R12, LR}
    //   0x012C: MOV R0, #0x04000000
    //   0x0130: LDR R1, [R0, #-4]          ; user ISR at [0x03FFFFFC] (= 0x03007FFC)
    //   0x0134: CMP R1, #0
    //   0x0138: BEQ default_isr (0x014C)
    //   0x013C: ADD LR, PC, #0             ; LR = 0x0144
    //   0x0140: BX R1                      ; supports ARM or Thumb ISR!
    //   0x0144: LDMIA SP!, {R0-R3, R12, LR}
    //   0x0148: SUBS PC, LR, #4
    //   0x014C: default_isr (when no user ISR is installed: ack IF into [0x03FFFFF8])
    put(0x128, 0xE92D_500F);
    put(0x12C, 0xE3A0_0301);
    put(0x130, 0xE510_1004);
    put(0x134, 0xE351_0000);
    put(0x138, 0x0A00_0003); // BEQ 0x14C
    put(0x13C, 0xE28F_E000);
    put(0x140, 0xE12F_FF11); // BX R1
    put(0x144, 0xE8BD_500F);
    put(0x148, BIOS_IRQ_DURING_LATCH); // SUBS PC, LR, #4

    // 0x014C: default_isr: R1 = [0x04000202] (IF), [0x04000202] = R1, [0x03FFFFF8] |= R1, B 0x0144
    put(0x14C, 0xE280_2C02); // ADD R2, R0, #0x200
    put(0x150, 0xE1D2_10B2); // LDRH R1, [R2, #2]
    put(0x154, 0xE1C2_10B2); // STRH R1, [R2, #2]
    put(0x158, 0xE150_30B8); // LDRH R3, [R0, #-8]
    put(0x15C, 0xE183_3001); // ORR R3, R3, R1
    put(0x160, 0xE140_30B8); // STRH R3, [R0, #-8]
    put(0x164, b_to(0x164, 0x144));

    // 0x0170: Native ARM7 IntrWait(R0 = discard, R1 = mask)
    let intr_wait: &[u32] = &[
        0xE3A0_2301, // 0x170: MOV R2, #0x04000000
        0xE350_0000, // 0x174: CMP R0, #0
        0x1152_30B8, // 0x178: LDRNEH R3, [R2, #-8]
        0x11C3_3001, // 0x17C: BICNE R3, R3, R1
        0x1142_30B8, // 0x180: STRNEH R3, [R2, #-8]
        0xE282_C208, // 0x184: ADD R12, R2, #0x80000000 -> wait, use ADD R12, R2, #0x200!
        0xE282_CC02, // 0x188: ADD R12, R2, #0x200
        0xE3A0_3001, // 0x18C: MOV R3, #1
        0xE1CC_30B8, // 0x190: STRH R3, [R12, #8]        ; IME = 1 (0x04000208)
        // loop (0x194):
        0xE10F_B000, // 0x194: MRS R11, CPSR
        0xE3C0_30FF, // 0x198: BIC R3, R0, #0xFF (zero low byte -> use MOV R3, #0x1F!)
        0xE3A0_301F, // 0x19C: MOV R3, #0x1F             ; SYS mode, IRQs enabled!
        0xE129_F003, // 0x1A0: MSR CPSR_fc, R3
        0xE282_3C03, // 0x1A4: ADD R3, R2, #0x300
        0xE3A0_0000, // 0x1A8: MOV R0, #0
        0xE5C3_0001, // 0x1AC: STRB R0, [R3, #1]         ; HALTCNT = 0 (Halt until IRQ!)
        0xE129_F00B, // 0x1B0: MSR CPSR_fc, R11          ; back to SVC (IRQs disabled)
        0xE152_30B8, // 0x1B4: LDRH R3, [R2, #-8]        ; check [0x03FFFFF8]
        0xE010_0003, // 0x1B8: ANDS R0, R0, R3 -> wait: ANDS R0, R3, R1!
        0x11C3_3001, // 0x1BC: BICNE R3, R3, R1
        0x1142_30B8, // 0x1C0: STRNEH R3, [R2, #-8]
        0x0A00_0000, // 0x1C4: BEQ loop (patched below)
        0xE8BD_5800, // 0x1C8: LDMIA SP!, {R11, R12, LR}
        0xE1B0_F00E, // 0x1CC: MOVS PC, LR
    ];
    for (i, &w) in intr_wait.iter().enumerate() {
        put(0x170 + i * 4, w);
    }
    // Fix the two placeholder instructions in intr_wait cleanly:
    put(0x184, 0xE1A0_0000); // NOP
    put(0x198, 0xE1A0_0000); // NOP
    put(0x1B8, 0xE013_0001); // ANDS R0, R3, R1
    put(0x1C4, b_to(0x1C4, 0x194) & 0x0FFF_FFFF); // BEQ 0x194

    rom
}

/// Execute BIOS SWI `num` in HLE mode (called at `HLE_TRAP_ADDR` when using the free BIOS).
pub fn dispatch_swi(num: u8, cpu: &mut Cpu, bus: &mut Bus) {
    match num {
        0x00 => swi_soft_reset(cpu, bus),
        0x01 => swi_register_ram_reset(cpu.gpr[0], bus),
        0x02 => bus.irq.halted = true,
        0x03 => {
            bus.irq.stopped = true;
            bus.irq.halted = true;
        }
        0x04 => {
            // Redirect into native ARM7 IntrWait at 0x0170
            cpu.branch_arm(0x0000_0170, bus);
        }
        0x05 => {
            // VBlankIntrWait == IntrWait(1, 1)
            cpu.gpr[0] = 1;
            cpu.gpr[1] = 1;
            cpu.branch_arm(0x0000_0170, bus);
        }
        0x06 => {
            let (q, r, abs_q) = bios_div(cpu.gpr[0] as i32, cpu.gpr[1] as i32);
            cpu.gpr[0] = q as u32;
            cpu.gpr[1] = r as u32;
            cpu.gpr[3] = abs_q;
        }
        0x07 => {
            let (q, r, abs_q) = bios_div(cpu.gpr[1] as i32, cpu.gpr[0] as i32);
            cpu.gpr[0] = q as u32;
            cpu.gpr[1] = r as u32;
            cpu.gpr[3] = abs_q;
        }
        0x08 => {
            cpu.gpr[0] = cpu.gpr[0].isqrt();
        }
        0x09 => {
            cpu.gpr[0] = bios_atan(cpu.gpr[0] as i32) as u32;
        }
        0x0A => {
            cpu.gpr[0] = bios_atan2(cpu.gpr[0] as i32, cpu.gpr[1] as i32) as u32;
        }
        0x0B => swi_cpu_set(cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], bus),
        0x0C => swi_cpu_fast_set(cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], bus),
        0x0D => cpu.gpr[0] = 0xBAAE_187F,
        0x0E => swi_bg_affine_set(cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], bus),
        0x0F => swi_obj_affine_set(cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], cpu.gpr[3], bus),
        0x10 => swi_bit_unpack(cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], bus),
        0x11 => swi_lz77(cpu.gpr[0], cpu.gpr[1], false, bus),
        0x12 => swi_lz77(cpu.gpr[0], cpu.gpr[1], true, bus),
        0x13 => swi_huffman(cpu.gpr[0], cpu.gpr[1], bus),
        0x14 => swi_rl(cpu.gpr[0], cpu.gpr[1], false, bus),
        0x15 => swi_rl(cpu.gpr[0], cpu.gpr[1], true, bus),
        0x16 => swi_diff8(cpu.gpr[0], cpu.gpr[1], false, bus),
        0x17 => swi_diff8(cpu.gpr[0], cpu.gpr[1], true, bus),
        0x18 => swi_diff16(cpu.gpr[0], cpu.gpr[1], bus),
        0x19 => {
            bus.apu.soundbias = if cpu.gpr[0] == 0 { 0 } else { 0x0200 };
        }
        0x1F => {
            let wave = bus.read32(cpu.gpr[0].wrapping_add(4));
            let mk = (cpu.gpr[1] & 0xFF) as f64;
            let fp = (cpu.gpr[2] & 0xFF) as f64;
            let freq = (wave as f64) * 2.0f64.powf((mk + fp / 256.0 - 180.0) / 12.0);
            cpu.gpr[0] = freq.round().clamp(0.0, u32::MAX as f64) as u32;
        }
        _ => {}
    }
}

fn bios_div(num: i32, den: i32) -> (i32, i32, u32) {
    if den == 0 {
        let q = if num < 0 { -1 } else { 1 };
        (q, num, 1)
    } else if num == i32::MIN && den == -1 {
        (i32::MIN, 0, i32::MIN as u32)
    } else {
        let q = num / den;
        let r = num % den;
        (q, r, q.unsigned_abs())
    }
}

fn bios_atan(t: i32) -> i32 {
    let a = -(t.wrapping_mul(t) >> 14);
    let mut r = (0xA9i32.wrapping_mul(a) >> 14).wrapping_add(0x390);
    r = (r.wrapping_mul(a) >> 14).wrapping_add(0x91C);
    r = (r.wrapping_mul(a) >> 14).wrapping_add(0xFB6);
    r = (r.wrapping_mul(a) >> 14).wrapping_add(0x16AA);
    r = (r.wrapping_mul(a) >> 14).wrapping_add(0x2081);
    r = (r.wrapping_mul(a) >> 14).wrapping_add(0x3651);
    r = (r.wrapping_mul(a) >> 14).wrapping_add(0xA2F9);
    t.wrapping_mul(r) >> 16
}

fn bios_atan2(x: i32, y: i32) -> u16 {
    if y == 0 {
        return if x >= 0 { 0 } else { 0x8000 };
    }
    if x == 0 {
        return if y >= 0 { 0x4000 } else { 0xC000 };
    }
    if y >= 0 {
        if x >= 0 {
            if x >= y {
                bios_atan(y.wrapping_shl(14).wrapping_div(x)) as u16
            } else {
                0x4000u16.wrapping_sub(bios_atan(x.wrapping_shl(14).wrapping_div(y)) as u16)
            }
        } else if (-x) >= y {
            0x8000u16.wrapping_add(bios_atan(y.wrapping_shl(14).wrapping_div(x)) as u16)
        } else {
            0x4000u16.wrapping_sub(bios_atan(x.wrapping_shl(14).wrapping_div(y)) as u16)
        }
    } else if x <= 0 {
        if (-x) > (-y) {
            0x8000u16.wrapping_add(bios_atan(y.wrapping_shl(14).wrapping_div(x)) as u16)
        } else {
            0xC000u16.wrapping_sub(bios_atan(x.wrapping_shl(14).wrapping_div(y)) as u16)
        }
    } else if x >= (-y) {
        (0x10000i32 + bios_atan(y.wrapping_shl(14).wrapping_div(x))) as u16
    } else {
        0xC000u16.wrapping_sub(bios_atan(x.wrapping_shl(14).wrapping_div(y)) as u16)
    }
}

fn swi_soft_reset(cpu: &mut Cpu, bus: &mut Bus) {
    let boot_ram = bus.iwram[0x7FFA] != 0;
    bus.iwram[0x7E00..0x8000].fill(0);
    let entry = if boot_ram { 0x0200_0000 } else { 0x0800_0000 };
    cpu.init_direct_boot(entry, bus);
}

pub fn swi_register_ram_reset(flags: u32, bus: &mut Bus) {
    if (flags & (1 << 0)) != 0 {
        bus.ewram.fill(0);
    }
    if (flags & (1 << 1)) != 0 {
        bus.iwram[..0x7E00].fill(0);
    }
    if (flags & (1 << 2)) != 0 {
        bus.ppu.pram.fill(0);
    }
    if (flags & (1 << 3)) != 0 {
        bus.ppu.vram.fill(0);
    }
    if (flags & (1 << 4)) != 0 {
        bus.ppu.oam.fill(0);
    }
    if (flags & (1 << 6)) != 0 {
        bus.apu = crate::apu::Apu::new();
    }
    if (flags & (1 << 7)) != 0 {
        let (pram, vram, oam) = (
            std::mem::take(&mut bus.ppu.pram),
            std::mem::take(&mut bus.ppu.vram),
            std::mem::take(&mut bus.ppu.oam),
        );
        bus.ppu = crate::ppu::Ppu::new();
        bus.ppu.pram = pram;
        bus.ppu.vram = vram;
        bus.ppu.oam = oam;
        bus.dma = crate::dma::Dma::default();
        bus.timers = crate::timers::Timers::default();
    }
    bus.ppu.dispcnt = 0x0080;
}

fn swi_cpu_set(mut src: u32, mut dst: u32, cnt: u32, bus: &mut Bus) {
    if src < 0x0000_4000 {
        return;
    }
    let count = cnt & 0x1F_FFFF;
    let fixed = (cnt & (1 << 24)) != 0;
    let is_32 = (cnt & (1 << 26)) != 0;
    if is_32 {
        src &= !3;
        dst &= !3;
        let first = bus.read32(src);
        for _ in 0..count {
            let v = if fixed { first } else { bus.read32(src) };
            if dst >= 0x0200_0000 {
                bus.write32(dst, v);
            }
            if !fixed {
                src = src.wrapping_add(4);
            }
            dst = dst.wrapping_add(4);
        }
    } else {
        src &= !1;
        dst &= !1;
        let first = bus.read16(src);
        for _ in 0..count {
            let v = if fixed { first } else { bus.read16(src) };
            if dst >= 0x0200_0000 {
                bus.write16(dst, v);
            }
            if !fixed {
                src = src.wrapping_add(2);
            }
            dst = dst.wrapping_add(2);
        }
    }
}

fn swi_cpu_fast_set(mut src: u32, mut dst: u32, cnt: u32, bus: &mut Bus) {
    if src < 0x0000_4000 {
        return;
    }
    src &= !3;
    dst &= !3;
    let count = ((cnt & 0x1F_FFFF) + 7) & !7;
    let fixed = (cnt & (1 << 24)) != 0;
    let first = bus.read32(src);
    for _ in 0..count {
        let v = if fixed { first } else { bus.read32(src) };
        if dst >= 0x0200_0000 {
            bus.write32(dst, v);
        }
        if !fixed {
            src = src.wrapping_add(4);
        }
        dst = dst.wrapping_add(4);
    }
}

#[inline]
fn bios_sin_14(idx: u8) -> i32 {
    let rad = (idx as f64) * std::f64::consts::TAU / 256.0;
    (rad.sin() * 16384.0).round() as i32
}

fn swi_bg_affine_set(mut src: u32, mut dst: u32, count: u32, bus: &mut Bus) {
    for _ in 0..count.min(0x10000) {
        let ox = bus.read32(src) as i32;
        let oy = bus.read32(src.wrapping_add(4)) as i32;
        let dx = bus.read16(src.wrapping_add(8)) as i16 as i32;
        let dy = bus.read16(src.wrapping_add(10)) as i16 as i32;
        let sx = bus.read16(src.wrapping_add(12)) as i16 as i32;
        let sy = bus.read16(src.wrapping_add(14)) as i16 as i32;
        let idx = (bus.read16(src.wrapping_add(16)) >> 8) as u8;
        let sin = bios_sin_14(idx);
        let cos = bios_sin_14(idx.wrapping_add(64));

        let pa = ((sx * cos) >> 14) as i16;
        let pb = (-((sx * sin) >> 14)) as i16;
        let pc = ((sy * sin) >> 14) as i16;
        let pd = ((sy * cos) >> 14) as i16;
        let rx = ox.wrapping_sub((pa as i32) * dx + (pb as i32) * dy);
        let ry = oy.wrapping_sub((pc as i32) * dx + (pd as i32) * dy);

        bus.write16(dst, pa as u16);
        bus.write16(dst.wrapping_add(2), pb as u16);
        bus.write16(dst.wrapping_add(4), pc as u16);
        bus.write16(dst.wrapping_add(6), pd as u16);
        bus.write32(dst.wrapping_add(8), rx as u32);
        bus.write32(dst.wrapping_add(12), ry as u32);

        src = src.wrapping_add(20);
        dst = dst.wrapping_add(16);
    }
}

fn swi_obj_affine_set(mut src: u32, mut dst: u32, count: u32, stride: u32, bus: &mut Bus) {
    for _ in 0..count.min(0x10000) {
        let sx = bus.read16(src) as i16 as i32;
        let sy = bus.read16(src.wrapping_add(2)) as i16 as i32;
        let idx = (bus.read16(src.wrapping_add(4)) >> 8) as u8;
        let sin = bios_sin_14(idx);
        let cos = bios_sin_14(idx.wrapping_add(64));

        let pa = ((sx * cos) >> 14) as i16;
        let pb = (-((sx * sin) >> 14)) as i16;
        let pc = ((sy * sin) >> 14) as i16;
        let pd = ((sy * cos) >> 14) as i16;

        bus.write16(dst, pa as u16);
        bus.write16(dst.wrapping_add(stride), pb as u16);
        bus.write16(dst.wrapping_add(stride.wrapping_mul(2)), pc as u16);
        bus.write16(dst.wrapping_add(stride.wrapping_mul(3)), pd as u16);

        src = src.wrapping_add(8);
        dst = dst.wrapping_add(stride.wrapping_mul(4));
    }
}

fn swi_bit_unpack(mut src: u32, mut dst: u32, info: u32, bus: &mut Bus) {
    let len = bus.read16(info) as u32;
    let src_bpp = bus.read8(info.wrapping_add(2)) as u32;
    let dst_bpp = bus.read8(info.wrapping_add(3)) as u32;
    if !matches!(src_bpp, 1 | 2 | 4 | 8) || !matches!(dst_bpp, 1 | 2 | 4 | 8 | 16 | 32) {
        return;
    }
    let bias_word = bus.read32(info.wrapping_add(4));
    let bias = bias_word & 0x7FFF_FFFF;
    let zero_flag = (bias_word & 0x8000_0000) != 0;
    let mask = (1u32 << src_bpp) - 1;

    let mut out_word = 0u32;
    let mut out_shift = 0u32;
    dst &= !3;

    for _ in 0..len {
        let byte = bus.read8(src) as u32;
        src = src.wrapping_add(1);
        let mut bit = 0u32;
        while bit < 8 {
            let mut val = (byte >> bit) & mask;
            if val != 0 || zero_flag {
                val = val.wrapping_add(bias);
            }
            out_word |= (val & ((1u64 << dst_bpp) - 1) as u32) << out_shift;
            out_shift += dst_bpp;
            if out_shift >= 32 {
                bus.write32(dst, out_word);
                dst = dst.wrapping_add(4);
                out_word = 0;
                out_shift = 0;
            }
            bit += src_bpp;
        }
    }
}

fn write_decomp_bytes(mut dst: u32, data: &[u8], vram_16: bool, bus: &mut Bus) {
    if vram_16 {
        dst &= !1;
        for pair in data.chunks(2) {
            let lo = pair[0];
            let hi = *pair.get(1).unwrap_or(&0);
            bus.write16(dst, u16::from_le_bytes([lo, hi]));
            dst = dst.wrapping_add(2);
        }
    } else {
        for &b in data {
            bus.write8(dst, b);
            dst = dst.wrapping_add(1);
        }
    }
}

fn swi_lz77(mut src: u32, dst: u32, vram_16: bool, bus: &mut Bus) {
    src &= !3;
    let header = bus.read32(src);
    if (header & 0xFF) != 0x10 {
        return;
    }
    let out_len = ((header >> 8) as usize).min(512 * 1024);
    src = src.wrapping_add(4);
    let mut out = Vec::with_capacity(out_len);

    while out.len() < out_len {
        let flags = bus.read8(src);
        src = src.wrapping_add(1);
        for i in (0..8).rev() {
            if out.len() >= out_len {
                break;
            }
            if (flags & (1 << i)) != 0 {
                let b1 = bus.read8(src) as usize;
                let b2 = bus.read8(src.wrapping_add(1)) as usize;
                src = src.wrapping_add(2);
                let count = (b1 >> 4) + 3;
                let disp = (((b1 & 0xF) << 8) | b2) + 1;
                for _ in 0..count {
                    if out.len() >= out_len {
                        break;
                    }
                    let b = if disp <= out.len() { out[out.len() - disp] } else { 0 };
                    out.push(b);
                }
            } else {
                out.push(bus.read8(src));
                src = src.wrapping_add(1);
            }
        }
    }
    write_decomp_bytes(dst, &out, vram_16, bus);
}

fn swi_rl(mut src: u32, dst: u32, vram_16: bool, bus: &mut Bus) {
    src &= !3;
    let header = bus.read32(src);
    if (header & 0xF0) != 0x30 {
        return;
    }
    let out_len = ((header >> 8) as usize).min(512 * 1024);
    src = src.wrapping_add(4);
    let mut out = Vec::with_capacity(out_len);

    while out.len() < out_len {
        let flag = bus.read8(src);
        src = src.wrapping_add(1);
        if (flag & 0x80) != 0 {
            let n = ((flag & 0x7F) as usize + 3).min(out_len - out.len());
            let b = bus.read8(src);
            src = src.wrapping_add(1);
            out.resize(out.len() + n, b);
        } else {
            let n = ((flag & 0x7F) as usize + 1).min(out_len - out.len());
            for _ in 0..n {
                out.push(bus.read8(src));
                src = src.wrapping_add(1);
            }
        }
    }
    write_decomp_bytes(dst, &out, vram_16, bus);
}

fn swi_huffman(mut src: u32, mut dst: u32, bus: &mut Bus) {
    src &= !3;
    dst &= !3;
    let header = bus.read32(src);
    let bits = header & 0xF;
    if (header & 0xF0) != 0x20 || !matches!(bits, 4 | 8) {
        return;
    }
    let out_len = ((header >> 8) as usize).min(512 * 1024);
    let tree_size = (bus.read8(src.wrapping_add(4)) as u32 + 1) * 2;
    let tree_root = src.wrapping_add(5);
    let mut stream = src.wrapping_add(4 + tree_size) & !3;

    let mut node_addr = tree_root;
    let mut out_word = 0u32;
    let mut shift = 0u32;
    let mut written = 0usize;
    let mut max_words = out_len * 8 + 64;

    while written < out_len && max_words > 0 {
        max_words -= 1;
        let word = bus.read32(stream);
        stream = stream.wrapping_add(4);
        for bit_pos in (0..32).rev() {
            let right = (word >> bit_pos) & 1;
            let node = bus.read8(node_addr);
            let next_base = (node_addr & !1).wrapping_add(((node & 0x3F) as u32 + 1) * 2);
            let leaf = (node & (if right == 0 { 0x80 } else { 0x40 })) != 0;
            node_addr = next_base.wrapping_add(right);

            if leaf {
                let sym = bus.read8(node_addr) as u32;
                node_addr = tree_root;
                out_word |= (sym & ((1 << bits) - 1)) << shift;
                shift += bits;
                if shift >= 32 {
                    bus.write32(dst, out_word);
                    dst = dst.wrapping_add(4);
                    written += 4;
                    out_word = 0;
                    shift = 0;
                    if written >= out_len {
                        break;
                    }
                }
            }
        }
    }
}

fn swi_diff8(mut src: u32, dst: u32, vram_16: bool, bus: &mut Bus) {
    src &= !3;
    let header = bus.read32(src);
    let out_len = ((header >> 8) as usize).min(512 * 1024);
    src = src.wrapping_add(4);
    let mut out = Vec::with_capacity(out_len);
    let mut acc = 0u8;
    for _ in 0..out_len {
        acc = acc.wrapping_add(bus.read8(src));
        src = src.wrapping_add(1);
        out.push(acc);
    }
    write_decomp_bytes(dst, &out, vram_16, bus);
}

fn swi_diff16(mut src: u32, mut dst: u32, bus: &mut Bus) {
    src &= !3;
    dst &= !1;
    let header = bus.read32(src);
    let out_len = ((header >> 8) as usize).min(512 * 1024) / 2;
    src = src.wrapping_add(4);
    let mut acc = 0u16;
    for _ in 0..out_len {
        acc = acc.wrapping_add(bus.read16(src));
        src = src.wrapping_add(2);
        bus.write16(dst, acc);
        dst = dst.wrapping_add(2);
    }
}
