//! ARM7TDMI CPU: full 32-bit ARM and 16-bit Thumb instruction sets, 7 processor
//! modes, banked registers, 3-stage fetch pipeline, and exception handling.

use crate::bios::{dispatch_swi, BIOS_IRQ_AFTER_LATCH, BIOS_IRQ_DURING_LATCH, BIOS_SWI_LATCH, HLE_TRAP_ADDR};
use crate::bus::Bus;
use crate::state::Snap;

pub const MODE_USR: u32 = 0x10;
pub const MODE_FIQ: u32 = 0x11;
pub const MODE_IRQ: u32 = 0x12;
pub const MODE_SVC: u32 = 0x13;
pub const MODE_ABT: u32 = 0x17;
pub const MODE_UND: u32 = 0x1B;
pub const MODE_SYS: u32 = 0x1F;

pub const FLAG_N: u32 = 1 << 31;
pub const FLAG_Z: u32 = 1 << 30;
pub const FLAG_C: u32 = 1 << 29;
pub const FLAG_V: u32 = 1 << 28;
pub const FLAG_I: u32 = 1 << 7;
pub const FLAG_F: u32 = 1 << 6;
pub const FLAG_T: u32 = 1 << 5;

#[derive(Debug, Clone)]
pub struct Cpu {
    pub gpr: [u32; 16],
    pub cpsr: u32,
    pub spsr: u32,

    usr_r8_12: [u32; 5],
    fiq_r8_12: [u32; 5],
    usr_r13_14: [u32; 2],
    fiq_r13_14: [u32; 2],
    irq_r13_14: [u32; 2],
    svc_r13_14: [u32; 2],
    abt_r13_14: [u32; 2],
    und_r13_14: [u32; 2],
    spsr_bank: [u32; 5], // fiq, irq, svc, abt, und

    pub pipeline: [u32; 2],
    pub current_pc: u32,
    pub instructions: u64,
    pub last_swi: u8,
    branched: bool,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    pub fn new() -> Self {
        Cpu {
            gpr: [0; 16],
            cpsr: MODE_SYS,
            spsr: MODE_SYS,
            usr_r8_12: [0; 5],
            fiq_r8_12: [0; 5],
            usr_r13_14: [0x0300_7F00, 0],
            fiq_r13_14: [0x0300_7F00, 0],
            irq_r13_14: [0x0300_7FA0, 0],
            svc_r13_14: [0x0300_7FE0, 0],
            abt_r13_14: [0x0300_7F00, 0],
            und_r13_14: [0x0300_7F00, 0],
            spsr_bank: [MODE_SYS; 5],
            pipeline: [0; 2],
            current_pc: 0,
            instructions: 0,
            last_swi: 0,
            branched: false,
        }
    }

    /// Initialize registers for direct cartridge boot (`entry` = `0x08000000` or `0x02000000`),
    /// matching the state left by the GBA BIOS after its boot animation.
    pub fn init_direct_boot(&mut self, entry: u32, bus: &mut Bus) {
        *self = Cpu::new();
        self.gpr[13] = 0x0300_7F00;
        self.gpr[14] = entry;
        self.cpsr = MODE_SYS;
        bus.irq.postflg = 1;
        bus.ppu.dispcnt = 0x0080;
        self.branch_arm(entry, bus);
    }

    /// Cold reset to `0x00000000` (boots through BIOS).
    pub fn init_bios_boot(&mut self, bus: &mut Bus) {
        *self = Cpu::new();
        self.cpsr = MODE_SVC | FLAG_I | FLAG_F;
        self.gpr[13] = 0x0300_7FE0;
        self.branch_arm(0x0000_0000, bus);
    }

    #[inline]
    pub fn thumb(&self) -> bool {
        (self.cpsr & FLAG_T) != 0
    }

    #[inline]
    pub fn mode(&self) -> u32 {
        self.cpsr & 0x1F
    }

    /// Address of the next instruction that will execute.
    #[inline]
    pub fn next_exec_pc(&self) -> u32 {
        self.gpr[15].wrapping_sub(if self.thumb() { 4 } else { 8 })
    }

    pub fn switch_mode(&mut self, new_mode: u32) {
        let old = self.mode();
        let next = new_mode & 0x1F;
        if old == next {
            return;
        }
        // Save current active regs into old mode's bank
        if old == MODE_FIQ {
            self.fiq_r8_12.copy_from_slice(&self.gpr[8..13]);
        } else {
            self.usr_r8_12.copy_from_slice(&self.gpr[8..13]);
        }
        match old {
            MODE_FIQ => {
                self.fiq_r13_14 = [self.gpr[13], self.gpr[14]];
                self.spsr_bank[0] = self.spsr;
            }
            MODE_IRQ => {
                self.irq_r13_14 = [self.gpr[13], self.gpr[14]];
                self.spsr_bank[1] = self.spsr;
            }
            MODE_SVC => {
                self.svc_r13_14 = [self.gpr[13], self.gpr[14]];
                self.spsr_bank[2] = self.spsr;
            }
            MODE_ABT => {
                self.abt_r13_14 = [self.gpr[13], self.gpr[14]];
                self.spsr_bank[3] = self.spsr;
            }
            MODE_UND => {
                self.und_r13_14 = [self.gpr[13], self.gpr[14]];
                self.spsr_bank[4] = self.spsr;
            }
            _ => {
                self.usr_r13_14 = [self.gpr[13], self.gpr[14]];
            }
        }

        // Load new mode's bank
        if next == MODE_FIQ {
            self.gpr[8..13].copy_from_slice(&self.fiq_r8_12);
        } else {
            self.gpr[8..13].copy_from_slice(&self.usr_r8_12);
        }
        match next {
            MODE_FIQ => {
                [self.gpr[13], self.gpr[14]] = self.fiq_r13_14;
                self.spsr = self.spsr_bank[0];
            }
            MODE_IRQ => {
                [self.gpr[13], self.gpr[14]] = self.irq_r13_14;
                self.spsr = self.spsr_bank[1];
            }
            MODE_SVC => {
                [self.gpr[13], self.gpr[14]] = self.svc_r13_14;
                self.spsr = self.spsr_bank[2];
            }
            MODE_ABT => {
                [self.gpr[13], self.gpr[14]] = self.abt_r13_14;
                self.spsr = self.spsr_bank[3];
            }
            MODE_UND => {
                [self.gpr[13], self.gpr[14]] = self.und_r13_14;
                self.spsr = self.spsr_bank[4];
            }
            _ => {
                [self.gpr[13], self.gpr[14]] = self.usr_r13_14;
            }
        }
        self.cpsr = (self.cpsr & !0x1F) | next;
    }

    fn has_spsr(&self) -> bool {
        !matches!(self.mode(), MODE_USR | MODE_SYS)
    }

    fn read_usr_reg(&self, r: usize) -> u32 {
        match r {
            0..=7 | 15 => self.gpr[r],
            8..=12 => {
                if self.mode() == MODE_FIQ { self.usr_r8_12[r - 8] } else { self.gpr[r] }
            }
            13 | 14 => {
                if matches!(self.mode(), MODE_USR | MODE_SYS) { self.gpr[r] } else { self.usr_r13_14[r - 13] }
            }
            _ => 0,
        }
    }

    fn write_usr_reg(&mut self, r: usize, val: u32) {
        match r {
            0..=7 => self.gpr[r] = val,
            8..=12 => {
                if self.mode() == MODE_FIQ {
                    self.usr_r8_12[r - 8] = val;
                } else {
                    self.gpr[r] = val;
                }
            }
            13 | 14 => {
                if matches!(self.mode(), MODE_USR | MODE_SYS) {
                    self.gpr[r] = val;
                } else {
                    self.usr_r13_14[r - 13] = val;
                }
            }
            _ => {}
        }
    }

    pub fn flush_pipeline(&mut self, bus: &mut Bus) {
        if self.thumb() {
            let a = self.gpr[15] & !1;
            bus.cpu_pc = a;
            let i0 = bus.read16(a) as u32;
            let i1 = bus.read16(a.wrapping_add(2)) as u32;
            self.pipeline = [i0, i1];
            self.gpr[15] = a.wrapping_add(4);
            bus.open_bus = i1 | (i1 << 16);
        } else {
            let a = self.gpr[15] & !3;
            bus.cpu_pc = a;
            let i0 = bus.read32(a);
            let i1 = bus.read32(a.wrapping_add(4));
            self.pipeline = [i0, i1];
            self.gpr[15] = a.wrapping_add(8);
            bus.open_bus = i1;
        }
        self.branched = true;
    }

    pub fn branch_arm(&mut self, addr: u32, bus: &mut Bus) {
        self.cpsr &= !FLAG_T;
        self.gpr[15] = addr & !3;
        self.flush_pipeline(bus);
    }

    pub fn branch_thumb(&mut self, addr: u32, bus: &mut Bus) {
        self.cpsr |= FLAG_T;
        self.gpr[15] = addr & !1;
        self.flush_pipeline(bus);
    }

    fn bx(&mut self, target: u32, bus: &mut Bus) {
        if (target & 1) != 0 {
            self.branch_thumb(target, bus);
        } else {
            self.branch_arm(target, bus);
        }
    }

    fn restore_cpsr_from_spsr(&mut self) {
        if self.has_spsr() {
            let saved = self.spsr;
            self.switch_mode(saved & 0x1F);
            self.cpsr = saved;
        }
    }

    fn take_exception(&mut self, mode: u32, vector: u32, lr_val: u32, bus: &mut Bus) {
        let old_cpsr = self.cpsr;
        self.switch_mode(mode);
        self.spsr = old_cpsr;
        self.gpr[14] = lr_val;
        self.cpsr = (self.cpsr & !FLAG_T) | FLAG_I;
        self.branch_arm(vector, bus);
    }

    // --------------------------------------------------------- Main step
    pub fn step(&mut self, bus: &mut Bus) -> u32 {
        if bus.dma.any_pending() {
            return bus.step_dma().max(1);
        }

        if (self.cpsr & FLAG_I) == 0 && bus.irq.pending() {
            bus.irq.halted = false;
            bus.irq.stopped = false;
            let ret = self.next_exec_pc().wrapping_add(4);
            self.take_exception(MODE_IRQ, 0x0000_0018, ret, bus);
            return 3;
        }

        if bus.irq.halted {
            let rem_draw = if !bus.ppu.render_done {
                crate::ppu::CYCLES_DRAW.saturating_sub(bus.ppu.line_cycles)
            } else {
                u32::MAX
            };
            let rem_hbl = if !bus.ppu.hblank_done {
                crate::ppu::CYCLES_HBLANK.saturating_sub(bus.ppu.line_cycles)
            } else {
                u32::MAX
            };
            let rem_line = crate::ppu::CYCLES_PER_LINE.saturating_sub(bus.ppu.line_cycles);
            return rem_draw.min(rem_hbl).min(rem_line).clamp(1, 64);
        }

        self.branched = false;
        let exec_pc = self.next_exec_pc();
        self.current_pc = exec_pc;
        bus.cpu_pc = exec_pc;

        if !bus.custom_bios && !self.thumb() && exec_pc == HLE_TRAP_ADDR {
            let op = self.pipeline[0];
            let _ = op;
            dispatch_swi(self.last_swi, self, bus);
            bus.bios_latch = BIOS_SWI_LATCH;
            if !self.branched {
                self.advance_arm_pipeline(bus);
            }
            self.instructions += 1;
            return 4;
        }

        let cycles = if self.thumb() {
            let op = self.pipeline[0] as u16;
            let mut c = self.exec_thumb(op, bus);
            if !self.branched {
                c += self.advance_thumb_pipeline(bus);
            } else {
                c += bus.seq_cycles(self.next_exec_pc(), false).saturating_sub(1);
            }
            c
        } else {
            let op = self.pipeline[0];
            let mut c = if self.cond_ok(op >> 28) { self.exec_arm(op, bus) } else { 1 };
            if !self.branched {
                c += self.advance_arm_pipeline(bus);
            } else {
                c += bus.seq_cycles(self.next_exec_pc(), true).saturating_sub(1);
            }
            if !bus.custom_bios {
                match exec_pc {
                    0x0000_0140 => bus.bios_latch = BIOS_IRQ_DURING_LATCH,
                    0x0000_0148 => bus.bios_latch = BIOS_IRQ_AFTER_LATCH,
                    0x0000_011C | 0x0000_01CC => bus.bios_latch = BIOS_SWI_LATCH,
                    _ => {}
                }
            }
            c
        };

        self.instructions += 1;
        cycles
    }

    #[inline]
    fn advance_arm_pipeline(&mut self, bus: &mut Bus) -> u32 {
        let fetch_addr = self.gpr[15] & !3;
        bus.cpu_pc = fetch_addr;
        let next = bus.read32(fetch_addr);
        self.pipeline[0] = self.pipeline[1];
        self.pipeline[1] = next;
        self.gpr[15] = fetch_addr.wrapping_add(4);
        bus.open_bus = next;
        bus.seq_cycles(fetch_addr, true).saturating_sub(1)
    }

    #[inline]
    fn advance_thumb_pipeline(&mut self, bus: &mut Bus) -> u32 {
        let fetch_addr = self.gpr[15] & !1;
        bus.cpu_pc = fetch_addr;
        let next = bus.read16(fetch_addr) as u32;
        self.pipeline[0] = self.pipeline[1];
        self.pipeline[1] = next;
        self.gpr[15] = fetch_addr.wrapping_add(2);
        bus.open_bus = next | (next << 16);
        bus.seq_cycles(fetch_addr, false).saturating_sub(1)
    }

    #[inline]
    fn cond_ok(&self, cond: u32) -> bool {
        let n = (self.cpsr & FLAG_N) != 0;
        let z = (self.cpsr & FLAG_Z) != 0;
        let c = (self.cpsr & FLAG_C) != 0;
        let v = (self.cpsr & FLAG_V) != 0;
        match cond {
            0x0 => z,
            0x1 => !z,
            0x2 => c,
            0x3 => !c,
            0x4 => n,
            0x5 => !n,
            0x6 => v,
            0x7 => !v,
            0x8 => c && !z,
            0x9 => !c || z,
            0xA => n == v,
            0xB => n != v,
            0xC => !z && (n == v),
            0xD => z || (n != v),
            0xE => true,
            _ => false,
        }
    }

    // --------------------------------------------------------- Flags & Shifter
    #[inline]
    fn set_nz(&mut self, res: u32) {
        self.cpsr &= !(FLAG_N | FLAG_Z);
        if (res as i32) < 0 {
            self.cpsr |= FLAG_N;
        }
        if res == 0 {
            self.cpsr |= FLAG_Z;
        }
    }

    #[inline]
    fn set_nzc(&mut self, res: u32, carry: bool) {
        self.set_nz(res);
        if carry {
            self.cpsr |= FLAG_C;
        } else {
            self.cpsr &= !FLAG_C;
        }
    }

    #[inline]
    fn set_add_flags(&mut self, a: u32, b: u32, res: u32, carry: bool) {
        self.set_nzc(res, carry);
        let ovf = ((!(a ^ b)) & (a ^ res) & 0x8000_0000) != 0;
        if ovf {
            self.cpsr |= FLAG_V;
        } else {
            self.cpsr &= !FLAG_V;
        }
    }

    #[inline]
    fn set_sub_flags(&mut self, a: u32, b: u32, res: u32, carry: bool) {
        self.set_nzc(res, carry);
        let ovf = ((a ^ b) & (a ^ res) & 0x8000_0000) != 0;
        if ovf {
            self.cpsr |= FLAG_V;
        } else {
            self.cpsr &= !FLAG_V;
        }
    }

    fn shift_imm(&self, val: u32, stype: u32, amt: u32, c_in: bool) -> (u32, bool) {
        match stype {
            0 => {
                if amt == 0 {
                    (val, c_in)
                } else {
                    (val << amt, ((val >> (32 - amt)) & 1) != 0)
                }
            }
            1 => {
                if amt == 0 {
                    (0, (val & 0x8000_0000) != 0)
                } else {
                    (val >> amt, ((val >> (amt - 1)) & 1) != 0)
                }
            }
            2 => {
                if amt == 0 {
                    let neg = (val & 0x8000_0000) != 0;
                    (if neg { u32::MAX } else { 0 }, neg)
                } else {
                    (((val as i32) >> amt) as u32, ((val >> (amt - 1)) & 1) != 0)
                }
            }
            _ => {
                if amt == 0 {
                    // RRX
                    (((c_in as u32) << 31) | (val >> 1), (val & 1) != 0)
                } else {
                    let r = val.rotate_right(amt);
                    (r, (r & 0x8000_0000) != 0)
                }
            }
        }
    }

    fn shift_reg(&self, val: u32, stype: u32, amt: u32, c_in: bool) -> (u32, bool) {
        if amt == 0 {
            return (val, c_in);
        }
        match stype {
            0 => {
                if amt < 32 {
                    (val << amt, ((val >> (32 - amt)) & 1) != 0)
                } else if amt == 32 {
                    (0, (val & 1) != 0)
                } else {
                    (0, false)
                }
            }
            1 => {
                if amt < 32 {
                    (val >> amt, ((val >> (amt - 1)) & 1) != 0)
                } else if amt == 32 {
                    (0, (val & 0x8000_0000) != 0)
                } else {
                    (0, false)
                }
            }
            2 => {
                if amt < 32 {
                    (((val as i32) >> amt) as u32, ((val >> (amt - 1)) & 1) != 0)
                } else {
                    let neg = (val & 0x8000_0000) != 0;
                    (if neg { u32::MAX } else { 0 }, neg)
                }
            }
            _ => {
                let eff = amt & 31;
                if eff == 0 {
                    (val, (val & 0x8000_0000) != 0)
                } else {
                    let r = val.rotate_right(eff);
                    (r, (r & 0x8000_0000) != 0)
                }
            }
        }
    }

    // --------------------------------------------------------- ARM execution
    fn exec_arm(&mut self, op: u32, bus: &mut Bus) -> u32 {
        let top = (op >> 25) & 7;
        match top {
            0b000 => {
                if (op & 0x0FC0_00F0) == 0x0000_0090 {
                    return self.arm_mul(op);
                }
                if (op & 0x0F80_00F0) == 0x0080_0090 {
                    return self.arm_mull(op);
                }
                if (op & 0x0FB0_0FF0) == 0x0100_0090 {
                    return self.arm_swp(op, bus);
                }
                if (op & 0x0FFF_FFF0) == 0x012F_FF10 {
                    let target = self.gpr[(op & 0xF) as usize];
                    self.bx(target, bus);
                    return 3;
                }
                if (op & 0x0E00_0090) == 0x0000_0090 && (op & 0x60) != 0 {
                    return self.arm_half_signed(op, bus);
                }
                let alu = (op >> 21) & 0xF;
                if (8..=11).contains(&alu) && (op & (1 << 20)) == 0 {
                    return self.arm_psr(op, false, bus);
                }
                self.arm_dp(op, false, bus)
            }
            0b001 => {
                let alu = (op >> 21) & 0xF;
                if (8..=11).contains(&alu) && (op & (1 << 20)) == 0 {
                    return self.arm_psr(op, true, bus);
                }
                self.arm_dp(op, true, bus)
            }
            0b010 => self.arm_sdt(op, false, bus),
            0b011 => {
                if (op & 0x10) != 0 {
                    let ret = self.current_pc.wrapping_add(4);
                    self.take_exception(MODE_UND, 0x0000_0004, ret, bus);
                    3
                } else {
                    self.arm_sdt(op, true, bus)
                }
            }
            0b100 => self.arm_bdt(op, bus),
            0b101 => {
                let link = (op & (1 << 24)) != 0;
                let off = (((op & 0x00FF_FFFF) << 8) as i32) >> 6;
                if link {
                    self.gpr[14] = self.current_pc.wrapping_add(4);
                }
                let dst = self.gpr[15].wrapping_add(off as u32);
                self.branch_arm(dst, bus);
                3
            }
            0b111 if (op & (1 << 24)) != 0 => {
                self.last_swi = ((op >> 16) & 0xFF) as u8;
                let ret = self.current_pc.wrapping_add(4);
                self.take_exception(MODE_SVC, 0x0000_0008, ret, bus);
                3
            }
            _ => {
                let ret = self.current_pc.wrapping_add(4);
                self.take_exception(MODE_UND, 0x0000_0004, ret, bus);
                3
            }
        }
    }

    fn arm_psr(&mut self, op: u32, imm: bool, bus: &mut Bus) -> u32 {
        let use_spsr = (op & (1 << 22)) != 0;
        if (op & (1 << 21)) == 0 {
            // MRS
            let rd = ((op >> 12) & 0xF) as usize;
            self.gpr[rd] = if use_spsr && self.has_spsr() { self.spsr } else { self.cpsr };
        } else {
            // MSR
            let val = if imm {
                let imm8 = op & 0xFF;
                let rot = ((op >> 8) & 0xF) * 2;
                imm8.rotate_right(rot)
            } else {
                self.gpr[(op & 0xF) as usize]
            };
            let mut mask = 0u32;
            if (op & (1 << 19)) != 0 {
                mask |= 0xFF00_0000;
            }
            if (op & (1 << 16)) != 0 && (use_spsr || self.mode() != MODE_USR) {
                mask |= 0x0000_00FF;
            }
            if use_spsr {
                if self.has_spsr() {
                    self.spsr = (self.spsr & !mask) | (val & mask);
                }
            } else {
                let was_thumb = self.thumb();
                let new_cpsr = (self.cpsr & !mask) | (val & mask);
                if (mask & 0x1F) != 0 {
                    self.switch_mode((new_cpsr & 0x1F) | 0x10);
                }
                self.cpsr = (self.cpsr & !mask) | (val & mask) | 0x10;
                if self.thumb() != was_thumb {
                    let next_pc = self.current_pc.wrapping_add(4);
                    if self.thumb() {
                        self.branch_thumb(next_pc, bus);
                    } else {
                        self.branch_arm(next_pc, bus);
                    }
                    return 3;
                }
            }
        }
        1
    }

    fn arm_dp(&mut self, op: u32, imm: bool, bus: &mut Bus) -> u32 {
        let alu = (op >> 21) & 0xF;
        let set_s = (op & (1 << 20)) != 0;
        let rn_idx = ((op >> 16) & 0xF) as usize;
        let rd_idx = ((op >> 12) & 0xF) as usize;
        let c_in = (self.cpsr & FLAG_C) != 0;

        let reg_shift = !imm && (op & 0x10) != 0;
        let mut rn = self.gpr[rn_idx];
        if reg_shift && rn_idx == 15 {
            rn = rn.wrapping_add(4);
        }

        let (op2, shift_c) = if imm {
            let imm8 = op & 0xFF;
            let rot = ((op >> 8) & 0xF) * 2;
            if rot == 0 {
                (imm8, c_in)
            } else {
                let r = imm8.rotate_right(rot);
                (r, (r & 0x8000_0000) != 0)
            }
        } else {
            let rm_idx = (op & 0xF) as usize;
            let mut rm = self.gpr[rm_idx];
            if reg_shift && rm_idx == 15 {
                rm = rm.wrapping_add(4);
            }
            let stype = (op >> 5) & 3;
            if reg_shift {
                let rs = self.gpr[((op >> 8) & 0xF) as usize] & 0xFF;
                self.shift_reg(rm, stype, rs, c_in)
            } else {
                let amt = (op >> 7) & 0x1F;
                self.shift_imm(rm, stype, amt, c_in)
            }
        };

        let mut write_rd = true;
        let res = match alu {
            0x0 => {
                let r = rn & op2;
                if set_s && rd_idx != 15 {
                    self.set_nzc(r, shift_c);
                }
                r
            }
            0x1 => {
                let r = rn ^ op2;
                if set_s && rd_idx != 15 {
                    self.set_nzc(r, shift_c);
                }
                r
            }
            0x2 => {
                let (r, b) = rn.overflowing_sub(op2);
                if set_s && rd_idx != 15 {
                    self.set_sub_flags(rn, op2, r, !b);
                }
                r
            }
            0x3 => {
                let (r, b) = op2.overflowing_sub(rn);
                if set_s && rd_idx != 15 {
                    self.set_sub_flags(op2, rn, r, !b);
                }
                r
            }
            0x4 => {
                let (r, c) = rn.overflowing_add(op2);
                if set_s && rd_idx != 15 {
                    self.set_add_flags(rn, op2, r, c);
                }
                r
            }
            0x5 => {
                let full = (rn as u64) + (op2 as u64) + (c_in as u64);
                let r = full as u32;
                if set_s && rd_idx != 15 {
                    self.set_add_flags(rn, op2, r, full > 0xFFFF_FFFF);
                }
                r
            }
            0x6 => {
                let borrow = (!c_in) as u64;
                let full = (rn as u64).wrapping_sub(op2 as u64).wrapping_sub(borrow);
                let r = full as u32;
                if set_s && rd_idx != 15 {
                    self.set_sub_flags(rn, op2, r, (rn as u64) >= (op2 as u64) + borrow);
                }
                r
            }
            0x7 => {
                let borrow = (!c_in) as u64;
                let full = (op2 as u64).wrapping_sub(rn as u64).wrapping_sub(borrow);
                let r = full as u32;
                if set_s && rd_idx != 15 {
                    self.set_sub_flags(op2, rn, r, (op2 as u64) >= (rn as u64) + borrow);
                }
                r
            }
            0x8 => {
                write_rd = false;
                let r = rn & op2;
                self.set_nzc(r, shift_c);
                r
            }
            0x9 => {
                write_rd = false;
                let r = rn ^ op2;
                self.set_nzc(r, shift_c);
                r
            }
            0xA => {
                write_rd = false;
                let (r, b) = rn.overflowing_sub(op2);
                self.set_sub_flags(rn, op2, r, !b);
                r
            }
            0xB => {
                write_rd = false;
                let (r, c) = rn.overflowing_add(op2);
                self.set_add_flags(rn, op2, r, c);
                r
            }
            0xC => {
                let r = rn | op2;
                if set_s && rd_idx != 15 {
                    self.set_nzc(r, shift_c);
                }
                r
            }
            0xD => {
                if set_s && rd_idx != 15 {
                    self.set_nzc(op2, shift_c);
                }
                op2
            }
            0xE => {
                let r = rn & !op2;
                if set_s && rd_idx != 15 {
                    self.set_nzc(r, shift_c);
                }
                r
            }
            _ => {
                let r = !op2;
                if set_s && rd_idx != 15 {
                    self.set_nzc(r, shift_c);
                }
                r
            }
        };

        if write_rd {
            if rd_idx == 15 {
                if set_s {
                    self.restore_cpsr_from_spsr();
                }
                if self.thumb() {
                    self.branch_thumb(res, bus);
                } else {
                    self.branch_arm(res, bus);
                }
                return 3;
            } else {
                self.gpr[rd_idx] = res;
            }
        } else if set_s && rd_idx == 15 {
            let was_thumb = self.thumb();
            self.restore_cpsr_from_spsr();
            if self.thumb() != was_thumb {
                let next_pc = self.current_pc.wrapping_add(4);
                if self.thumb() {
                    self.branch_thumb(next_pc, bus);
                } else {
                    self.branch_arm(next_pc, bus);
                }
                return 3;
            }
        }

        if reg_shift { 2 } else { 1 }
    }

    fn arm_mul(&mut self, op: u32) -> u32 {
        let acc = (op & (1 << 21)) != 0;
        let set_s = (op & (1 << 20)) != 0;
        let rd = ((op >> 16) & 0xF) as usize;
        let rn = ((op >> 12) & 0xF) as usize;
        let rs = ((op >> 8) & 0xF) as usize;
        let rm = (op & 0xF) as usize;

        let mut res = self.gpr[rm].wrapping_mul(self.gpr[rs]);
        if acc {
            res = res.wrapping_add(self.gpr[rn]);
        }
        if rd != 15 {
            self.gpr[rd] = res;
        }
        if set_s {
            self.set_nz(res);
        }
        2 + (acc as u32)
    }

    fn arm_mull(&mut self, op: u32) -> u32 {
        let signed = (op & (1 << 22)) != 0;
        let acc = (op & (1 << 21)) != 0;
        let set_s = (op & (1 << 20)) != 0;
        let rd_hi = ((op >> 16) & 0xF) as usize;
        let rd_lo = ((op >> 12) & 0xF) as usize;
        let rs = ((op >> 8) & 0xF) as usize;
        let rm = (op & 0xF) as usize;

        let mut prod: u64 = if signed {
            ((self.gpr[rm] as i32 as i64).wrapping_mul(self.gpr[rs] as i32 as i64)) as u64
        } else {
            (self.gpr[rm] as u64).wrapping_mul(self.gpr[rs] as u64)
        };
        if acc {
            let cur = ((self.gpr[rd_hi] as u64) << 32) | (self.gpr[rd_lo] as u64);
            prod = prod.wrapping_add(cur);
        }
        if rd_lo != 15 {
            self.gpr[rd_lo] = prod as u32;
        }
        if rd_hi != 15 {
            self.gpr[rd_hi] = (prod >> 32) as u32;
        }
        if set_s {
            self.cpsr &= !(FLAG_N | FLAG_Z);
            if (prod >> 63) != 0 {
                self.cpsr |= FLAG_N;
            }
            if prod == 0 {
                self.cpsr |= FLAG_Z;
            }
        }
        3 + (acc as u32)
    }

    fn arm_swp(&mut self, op: u32, bus: &mut Bus) -> u32 {
        let byte = (op & (1 << 22)) != 0;
        let rn = ((op >> 16) & 0xF) as usize;
        let rd = ((op >> 12) & 0xF) as usize;
        let rm = (op & 0xF) as usize;
        let addr = self.gpr[rn];
        let src_val = self.gpr[rm];
        if byte {
            let old = bus.read8(addr) as u32;
            bus.write8(addr, src_val as u8);
            self.gpr[rd] = old;
        } else {
            let old = bus.read32(addr).rotate_right((addr & 3) * 8);
            bus.write32(addr, src_val);
            self.gpr[rd] = old;
        }
        1 + 2 * bus.wait_cycles(addr, !byte)
    }

    fn arm_half_signed(&mut self, op: u32, bus: &mut Bus) -> u32 {
        let pre = (op & (1 << 24)) != 0;
        let up = (op & (1 << 23)) != 0;
        let imm_off = (op & (1 << 22)) != 0;
        let wb = (op & (1 << 21)) != 0;
        let load = (op & (1 << 20)) != 0;
        let rn = ((op >> 16) & 0xF) as usize;
        let rd = ((op >> 12) & 0xF) as usize;
        let sh = (op >> 5) & 3;

        let off = if imm_off {
            ((op >> 4) & 0xF0) | (op & 0xF)
        } else {
            self.gpr[(op & 0xF) as usize]
        };
        let base = self.gpr[rn];
        let eff = if up { base.wrapping_add(off) } else { base.wrapping_sub(off) };
        let addr = if pre { eff } else { base };

        if load {
            if (!pre || wb) && rn != 15 && rn != rd {
                self.gpr[rn] = eff;
            }
            let val = match sh {
                1 => {
                    let h = bus.read16(addr) as u32;
                    if (addr & 1) != 0 { h.rotate_right(8) } else { h }
                }
                2 => bus.read8(addr) as i8 as i32 as u32,
                _ => {
                    // Misaligned LDRSH sign-extends only the addressed byte on ARM7TDMI!
                    if (addr & 1) != 0 {
                        bus.read8(addr) as i8 as i32 as u32
                    } else {
                        bus.read16(addr) as i16 as i32 as u32
                    }
                }
            };
            if rd == 15 {
                self.branch_arm(val, bus);
                return 4;
            }
            self.gpr[rd] = val;
        } else {
            if sh == 1 {
                let mut v = self.gpr[rd];
                if rd == 15 {
                    v = v.wrapping_add(4);
                }
                bus.write16(addr, v as u16);
            }
            if (!pre || wb) && rn != 15 {
                self.gpr[rn] = eff;
            }
        }
        1 + bus.wait_cycles(addr, false)
    }

    fn arm_sdt(&mut self, op: u32, reg_off: bool, bus: &mut Bus) -> u32 {
        let pre = (op & (1 << 24)) != 0;
        let up = (op & (1 << 23)) != 0;
        let byte = (op & (1 << 22)) != 0;
        let wb = (op & (1 << 21)) != 0;
        let load = (op & (1 << 20)) != 0;
        let rn = ((op >> 16) & 0xF) as usize;
        let rd = ((op >> 12) & 0xF) as usize;

        let off = if reg_off {
            let rm = self.gpr[(op & 0xF) as usize];
            let stype = (op >> 5) & 3;
            let amt = (op >> 7) & 0x1F;
            self.shift_imm(rm, stype, amt, (self.cpsr & FLAG_C) != 0).0
        } else {
            op & 0xFFF
        };

        let base = self.gpr[rn];
        let eff = if up { base.wrapping_add(off) } else { base.wrapping_sub(off) };
        let addr = if pre { eff } else { base };

        if load {
            if (!pre || wb) && rn != 15 && rn != rd {
                self.gpr[rn] = eff;
            }
            let val = if byte {
                bus.read8(addr) as u32
            } else {
                bus.read32(addr).rotate_right((addr & 3) * 8)
            };
            if rd == 15 {
                self.branch_arm(val, bus);
                return 3 + bus.wait_cycles(addr, !byte);
            }
            self.gpr[rd] = val;
        } else {
            let mut val = self.gpr[rd];
            if rd == 15 {
                val = val.wrapping_add(4);
            }
            if byte {
                bus.write8(addr, val as u8);
            } else {
                bus.write32(addr, val);
            }
            if (!pre || wb) && rn != 15 {
                self.gpr[rn] = eff;
            }
        }
        1 + bus.wait_cycles(addr, !byte)
    }

    fn arm_bdt(&mut self, op: u32, bus: &mut Bus) -> u32 {
        let pre = (op & (1 << 24)) != 0;
        let up = (op & (1 << 23)) != 0;
        let s_bit = (op & (1 << 22)) != 0;
        let wb = (op & (1 << 21)) != 0;
        let load = (op & (1 << 20)) != 0;
        let rn = ((op >> 16) & 0xF) as usize;
        let rlist = (op & 0xFFFF) as u16;

        let old_base = self.gpr[rn];
        if rlist == 0 {
            // ARM7TDMI empty rlist quirk: transfers R15 and adjusts base by ±0x40
            let wb_base = if up { old_base.wrapping_add(0x40) } else { old_base.wrapping_sub(0x40) };
            let addr = match (up, pre) {
                (true, false) => old_base,
                (true, true) => old_base.wrapping_add(4),
                (false, false) => wb_base.wrapping_add(4),
                (false, true) => wb_base,
            };
            if wb && rn != 15 {
                self.gpr[rn] = wb_base;
            }
            if load {
                let v = bus.read32(addr);
                self.branch_arm(v, bus);
            } else {
                bus.write32(addr, self.gpr[15].wrapping_add(4));
            }
            return 4;
        }

        let count = rlist.count_ones();
        let bytes = count * 4;
        let wb_base = if up { old_base.wrapping_add(bytes) } else { old_base.wrapping_sub(bytes) };
        let mut addr = match (up, pre) {
            (true, false) => old_base,
            (true, true) => old_base.wrapping_add(4),
            (false, false) => wb_base.wrapping_add(4),
            (false, true) => wb_base,
        };

        let user_bank = s_bit && (!load || (rlist & 0x8000) == 0);
        let first_reg = rlist.trailing_zeros() as usize;

        if load {
            if wb && rn != 15 {
                self.gpr[rn] = wb_base;
            }
            for r in 0..16 {
                if (rlist & (1 << r)) == 0 {
                    continue;
                }
                let val = bus.read32(addr);
                addr = addr.wrapping_add(4);
                if r == 15 {
                    if s_bit {
                        self.restore_cpsr_from_spsr();
                        if self.thumb() {
                            self.branch_thumb(val, bus);
                        } else {
                            self.branch_arm(val, bus);
                        }
                    } else {
                        self.branch_arm(val, bus);
                    }
                } else if user_bank {
                    self.write_usr_reg(r, val);
                } else {
                    self.gpr[r] = val;
                }
            }
        } else {
            for r in 0..16 {
                if (rlist & (1 << r)) == 0 {
                    continue;
                }
                let mut val = if user_bank {
                    self.read_usr_reg(r)
                } else if r == rn && wb {
                    // ARM7TDMI: first register in rlist stores old base; later stores new base
                    if r == first_reg { old_base } else { wb_base }
                } else {
                    self.gpr[r]
                };
                if r == 15 {
                    val = val.wrapping_add(4);
                }
                bus.write32(addr, val);
                addr = addr.wrapping_add(4);
            }
            if wb && rn != 15 {
                self.gpr[rn] = wb_base;
            }
        }
        1 + count * bus.wait_cycles(old_base, true)
    }

    // --------------------------------------------------------- Thumb execution
    fn exec_thumb(&mut self, op: u16, bus: &mut Bus) -> u32 {
        match op >> 13 {
            0b000 => {
                let sub = (op >> 11) & 3;
                if sub == 3 {
                    // Format 2: ADD/SUB Rd, Rs, Rn/#imm3
                    let rd = (op & 7) as usize;
                    let rs = ((op >> 3) & 7) as usize;
                    let a = self.gpr[rs];
                    let b = if (op & (1 << 10)) != 0 {
                        ((op >> 6) & 7) as u32
                    } else {
                        self.gpr[((op >> 6) & 7) as usize]
                    };
                    if (op & (1 << 9)) != 0 {
                        let (r, brw) = a.overflowing_sub(b);
                        self.set_sub_flags(a, b, r, !brw);
                        self.gpr[rd] = r;
                    } else {
                        let (r, cry) = a.overflowing_add(b);
                        self.set_add_flags(a, b, r, cry);
                        self.gpr[rd] = r;
                    }
                } else {
                    // Format 1: LSL/LSR/ASR Rd, Rs, #imm5
                    let rd = (op & 7) as usize;
                    let rs = ((op >> 3) & 7) as usize;
                    let amt = ((op >> 6) & 0x1F) as u32;
                    let (r, c) = self.shift_imm(self.gpr[rs], sub as u32, amt, (self.cpsr & FLAG_C) != 0);
                    self.set_nzc(r, c);
                    self.gpr[rd] = r;
                }
                1
            }
            0b001 => {
                // Format 3: MOV/CMP/ADD/SUB Rd, #imm8
                let sub = (op >> 11) & 3;
                let rd = ((op >> 8) & 7) as usize;
                let imm = (op & 0xFF) as u32;
                let a = self.gpr[rd];
                match sub {
                    0 => {
                        self.gpr[rd] = imm;
                        self.set_nz(imm);
                    }
                    1 => {
                        let (r, b) = a.overflowing_sub(imm);
                        self.set_sub_flags(a, imm, r, !b);
                    }
                    2 => {
                        let (r, c) = a.overflowing_add(imm);
                        self.set_add_flags(a, imm, r, c);
                        self.gpr[rd] = r;
                    }
                    _ => {
                        let (r, b) = a.overflowing_sub(imm);
                        self.set_sub_flags(a, imm, r, !b);
                        self.gpr[rd] = r;
                    }
                }
                1
            }
            0b010 => self.thumb_010(op, bus),
            0b011 => {
                // Format 9: LDR/STR/LDRB/STRB Rd, [Rb, #imm5]
                let byte = (op & (1 << 12)) != 0;
                let load = (op & (1 << 11)) != 0;
                let imm = ((op >> 6) & 0x1F) as u32;
                let rb = ((op >> 3) & 7) as usize;
                let rd = (op & 7) as usize;
                let off = if byte { imm } else { imm << 2 };
                let addr = self.gpr[rb].wrapping_add(off);
                if load {
                    self.gpr[rd] = if byte {
                        bus.read8(addr) as u32
                    } else {
                        bus.read32(addr).rotate_right((addr & 3) * 8)
                    };
                } else if byte {
                    bus.write8(addr, self.gpr[rd] as u8);
                } else {
                    bus.write32(addr, self.gpr[rd]);
                }
                1 + bus.wait_cycles(addr, !byte)
            }
            0b100 => {
                if (op & (1 << 12)) == 0 {
                    // Format 10: LDRH/STRH Rd, [Rb, #imm5*2]
                    let load = (op & (1 << 11)) != 0;
                    let off = (((op >> 6) & 0x1F) as u32) << 1;
                    let rb = ((op >> 3) & 7) as usize;
                    let rd = (op & 7) as usize;
                    let addr = self.gpr[rb].wrapping_add(off);
                    if load {
                        let h = bus.read16(addr) as u32;
                        self.gpr[rd] = if (addr & 1) != 0 { h.rotate_right(8) } else { h };
                    } else {
                        bus.write16(addr, self.gpr[rd] as u16);
                    }
                    1 + bus.wait_cycles(addr, false)
                } else {
                    // Format 11: SP-relative LDR/STR Rd, [SP, #imm8*4]
                    let load = (op & (1 << 11)) != 0;
                    let rd = ((op >> 8) & 7) as usize;
                    let off = ((op & 0xFF) as u32) << 2;
                    let addr = self.gpr[13].wrapping_add(off);
                    if load {
                        self.gpr[rd] = bus.read32(addr).rotate_right((addr & 3) * 8);
                    } else {
                        bus.write32(addr, self.gpr[rd]);
                    }
                    1 + bus.wait_cycles(addr, true)
                }
            }
            0b101 => {
                if (op & (1 << 12)) == 0 {
                    // Format 12: ADD Rd, PC/SP, #imm8*4
                    let rd = ((op >> 8) & 7) as usize;
                    let off = ((op & 0xFF) as u32) << 2;
                    let base = if (op & (1 << 11)) != 0 { self.gpr[13] } else { self.gpr[15] & !2 };
                    self.gpr[rd] = base.wrapping_add(off);
                    1
                } else {
                    self.thumb_misc(op, bus)
                }
            }
            0b110 => {
                if (op & (1 << 12)) == 0 {
                    // Format 15: STMIA / LDMIA Rb!, {rlist}
                    let load = (op & (1 << 11)) != 0;
                    let rb = ((op >> 8) & 7) as usize;
                    let rlist = op & 0xFF;
                    let old_base = self.gpr[rb];
                    if rlist == 0 {
                        let wb_base = old_base.wrapping_add(0x40);
                        self.gpr[rb] = wb_base;
                        if load {
                            let v = bus.read32(old_base);
                            self.branch_thumb(v, bus);
                        } else {
                            bus.write32(old_base, self.gpr[15].wrapping_add(2));
                        }
                        return 4;
                    }
                    let count = rlist.count_ones();
                    let wb_base = old_base.wrapping_add(count * 4);
                    let first = rlist.trailing_zeros() as usize;
                    let mut addr = old_base;
                    if load {
                        self.gpr[rb] = wb_base;
                        for r in 0..8 {
                            if (rlist & (1 << r)) != 0 {
                                self.gpr[r] = bus.read32(addr);
                                addr = addr.wrapping_add(4);
                            }
                        }
                    } else {
                        for r in 0..8 {
                            if (rlist & (1 << r)) != 0 {
                                let v = if r == rb && r != first { wb_base } else { self.gpr[r] };
                                bus.write32(addr, v);
                                addr = addr.wrapping_add(4);
                            }
                        }
                        self.gpr[rb] = wb_base;
                    }
                    1 + count * bus.wait_cycles(old_base, true)
                } else {
                    // Format 16 / 17: B<cond> or SWI
                    let cond = ((op >> 8) & 0xF) as u32;
                    if cond == 0xF {
                        self.last_swi = (op & 0xFF) as u8;
                        let ret = self.current_pc.wrapping_add(2);
                        self.take_exception(MODE_SVC, 0x0000_0008, ret, bus);
                        3
                    } else if cond == 0xE {
                        let ret = self.current_pc.wrapping_add(2);
                        self.take_exception(MODE_UND, 0x0000_0004, ret, bus);
                        3
                    } else if self.cond_ok(cond) {
                        let off = ((op as i8 as i32) << 1) as u32;
                        let dst = self.gpr[15].wrapping_add(off);
                        self.branch_thumb(dst, bus);
                        3
                    } else {
                        1
                    }
                }
            }
            _ => {
                // 0b111: Format 18 (B) and Format 19 (BL prefix / suffix)
                let sub = (op >> 11) & 3;
                let imm11 = (op & 0x7FF) as u32;
                match sub {
                    0 => {
                        let off = (((imm11 << 21) as i32) >> 20) as u32;
                        let dst = self.gpr[15].wrapping_add(off);
                        self.branch_thumb(dst, bus);
                        3
                    }
                    2 => {
                        let off = (((imm11 << 21) as i32) >> 9) as u32;
                        self.gpr[14] = self.gpr[15].wrapping_add(off);
                        1
                    }
                    3 => {
                        let dst = self.gpr[14].wrapping_add(imm11 << 1);
                        self.gpr[14] = self.current_pc.wrapping_add(2) | 1;
                        self.branch_thumb(dst, bus);
                        3
                    }
                    _ => 1,
                }
            }
        }
    }

    fn thumb_010(&mut self, op: u16, bus: &mut Bus) -> u32 {
        match (op >> 10) & 7 {
            0b000 => {
                // Format 4: ALU operations
                let alu = (op >> 6) & 0xF;
                let rs = ((op >> 3) & 7) as usize;
                let rd = (op & 7) as usize;
                let a = self.gpr[rd];
                let b = self.gpr[rs];
                let c_in = (self.cpsr & FLAG_C) != 0;
                match alu {
                    0x0 => {
                        let r = a & b;
                        self.gpr[rd] = r;
                        self.set_nz(r);
                    }
                    0x1 => {
                        let r = a ^ b;
                        self.gpr[rd] = r;
                        self.set_nz(r);
                    }
                    0x2 => {
                        let (r, c) = self.shift_reg(a, 0, b & 0xFF, c_in);
                        self.gpr[rd] = r;
                        self.set_nzc(r, c);
                    }
                    0x3 => {
                        let (r, c) = self.shift_reg(a, 1, b & 0xFF, c_in);
                        self.gpr[rd] = r;
                        self.set_nzc(r, c);
                    }
                    0x4 => {
                        let (r, c) = self.shift_reg(a, 2, b & 0xFF, c_in);
                        self.gpr[rd] = r;
                        self.set_nzc(r, c);
                    }
                    0x5 => {
                        let full = (a as u64) + (b as u64) + (c_in as u64);
                        let r = full as u32;
                        self.gpr[rd] = r;
                        self.set_add_flags(a, b, r, full > 0xFFFF_FFFF);
                    }
                    0x6 => {
                        let brw = (!c_in) as u64;
                        let r = (a as u64).wrapping_sub(b as u64).wrapping_sub(brw) as u32;
                        self.gpr[rd] = r;
                        self.set_sub_flags(a, b, r, (a as u64) >= (b as u64) + brw);
                    }
                    0x7 => {
                        let (r, c) = self.shift_reg(a, 3, b & 0xFF, c_in);
                        self.gpr[rd] = r;
                        self.set_nzc(r, c);
                    }
                    0x8 => self.set_nz(a & b),
                    0x9 => {
                        let (r, brw) = 0u32.overflowing_sub(b);
                        self.gpr[rd] = r;
                        self.set_sub_flags(0, b, r, !brw);
                    }
                    0xA => {
                        let (r, brw) = a.overflowing_sub(b);
                        self.set_sub_flags(a, b, r, !brw);
                    }
                    0xB => {
                        let (r, cry) = a.overflowing_add(b);
                        self.set_add_flags(a, b, r, cry);
                    }
                    0xC => {
                        let r = a | b;
                        self.gpr[rd] = r;
                        self.set_nz(r);
                    }
                    0xD => {
                        let r = a.wrapping_mul(b);
                        self.gpr[rd] = r;
                        self.set_nz(r);
                    }
                    0xE => {
                        let r = a & !b;
                        self.gpr[rd] = r;
                        self.set_nz(r);
                    }
                    _ => {
                        let r = !b;
                        self.gpr[rd] = r;
                        self.set_nz(r);
                    }
                }
                1
            }
            0b001 => {
                // Format 5: Hi register ops / BX
                let sub = (op >> 8) & 3;
                let rd = ((op & 7) | ((op >> 4) & 8)) as usize;
                let rs = ((op >> 3) & 0xF) as usize;
                let b = self.gpr[rs];
                match sub {
                    0 => {
                        let r = self.gpr[rd].wrapping_add(b);
                        if rd == 15 {
                            self.branch_thumb(r, bus);
                            return 3;
                        }
                        self.gpr[rd] = r;
                    }
                    1 => {
                        let a = self.gpr[rd];
                        let (r, brw) = a.overflowing_sub(b);
                        self.set_sub_flags(a, b, r, !brw);
                    }
                    2 => {
                        if rd == 15 {
                            self.branch_thumb(b, bus);
                            return 3;
                        }
                        self.gpr[rd] = b;
                    }
                    _ => {
                        self.bx(b, bus);
                        return 3;
                    }
                }
                1
            }
            0b010 | 0b011 => {
                // Format 6: LDR Rd, [PC, #imm8*4]
                let rd = ((op >> 8) & 7) as usize;
                let off = ((op & 0xFF) as u32) << 2;
                let addr = (self.gpr[15] & !2).wrapping_add(off);
                self.gpr[rd] = bus.read32(addr);
                1 + bus.wait_cycles(addr, true)
            }
            _ => {
                // Formats 7 & 8: Register-offset LDR/STR/LDRB/STRB/STRH/LDSB/LDRH/LDSH
                let ro = ((op >> 6) & 7) as usize;
                let rb = ((op >> 3) & 7) as usize;
                let rd = (op & 7) as usize;
                let addr = self.gpr[rb].wrapping_add(self.gpr[ro]);
                if (op & (1 << 9)) == 0 {
                    let byte = (op & (1 << 10)) != 0;
                    let load = (op & (1 << 11)) != 0;
                    if load {
                        self.gpr[rd] = if byte {
                            bus.read8(addr) as u32
                        } else {
                            bus.read32(addr).rotate_right((addr & 3) * 8)
                        };
                    } else if byte {
                        bus.write8(addr, self.gpr[rd] as u8);
                    } else {
                        bus.write32(addr, self.gpr[rd]);
                    }
                    1 + bus.wait_cycles(addr, !byte)
                } else {
                    match (op >> 10) & 3 {
                        0 => bus.write16(addr, self.gpr[rd] as u16),
                        1 => self.gpr[rd] = bus.read8(addr) as i8 as i32 as u32,
                        2 => {
                            let h = bus.read16(addr) as u32;
                            self.gpr[rd] = if (addr & 1) != 0 { h.rotate_right(8) } else { h };
                        }
                        _ => {
                            self.gpr[rd] = if (addr & 1) != 0 {
                                bus.read8(addr) as i8 as i32 as u32
                            } else {
                                bus.read16(addr) as i16 as i32 as u32
                            };
                        }
                    }
                    1 + bus.wait_cycles(addr, false)
                }
            }
        }
    }

    fn thumb_misc(&mut self, op: u16, bus: &mut Bus) -> u32 {
        if (op & 0x0F00) == 0x0000 {
            // Format 13: ADD SP, #+-imm7*4
            let imm = ((op & 0x7F) as u32) << 2;
            if (op & 0x80) != 0 {
                self.gpr[13] = self.gpr[13].wrapping_sub(imm);
            } else {
                self.gpr[13] = self.gpr[13].wrapping_add(imm);
            }
            1
        } else if (op & 0x0600) == 0x0400 {
            // Format 14: PUSH / POP
            let load = (op & (1 << 11)) != 0;
            let pclr = (op & (1 << 8)) != 0;
            let rlist = op & 0xFF;
            if rlist == 0 && !pclr {
                let sp = self.gpr[13];
                if load {
                    let v = bus.read32(sp);
                    self.gpr[13] = sp.wrapping_add(0x40);
                    self.branch_thumb(v, bus);
                } else {
                    let next = sp.wrapping_sub(0x40);
                    self.gpr[13] = next;
                    bus.write32(next, self.gpr[15].wrapping_add(2));
                }
                return 4;
            }
            let count = rlist.count_ones() + (pclr as u32);
            if load {
                let mut addr = self.gpr[13];
                for r in 0..8 {
                    if (rlist & (1 << r)) != 0 {
                        self.gpr[r] = bus.read32(addr);
                        addr = addr.wrapping_add(4);
                    }
                }
                if pclr {
                    let pc = bus.read32(addr);
                    addr = addr.wrapping_add(4);
                    self.gpr[13] = addr;
                    self.branch_thumb(pc, bus);
                    return 3 + count;
                }
                self.gpr[13] = addr;
            } else {
                let start = self.gpr[13].wrapping_sub(count * 4);
                let mut addr = start;
                for r in 0..8 {
                    if (rlist & (1 << r)) != 0 {
                        bus.write32(addr, self.gpr[r]);
                        addr = addr.wrapping_add(4);
                    }
                }
                if pclr {
                    bus.write32(addr, self.gpr[14]);
                }
                self.gpr[13] = start;
            }
            1 + count
        } else {
            1
        }
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("CPU ");
        s.arr_u32(&mut self.gpr);
        s.u32(&mut self.cpsr);
        s.u32(&mut self.spsr);
        s.arr_u32(&mut self.usr_r8_12);
        s.arr_u32(&mut self.fiq_r8_12);
        s.arr_u32(&mut self.usr_r13_14);
        s.arr_u32(&mut self.fiq_r13_14);
        s.arr_u32(&mut self.irq_r13_14);
        s.arr_u32(&mut self.svc_r13_14);
        s.arr_u32(&mut self.abt_r13_14);
        s.arr_u32(&mut self.und_r13_14);
        s.arr_u32(&mut self.spsr_bank);
        s.arr_u32(&mut self.pipeline);
        s.u32(&mut self.current_pc);
        s.u64(&mut self.instructions);
        s.u8(&mut self.last_swi);
        s.bool(&mut self.branched);
        if s.is_loading() {
            self.cpsr |= 0x10;
        }
    }
}
