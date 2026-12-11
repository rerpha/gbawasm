//! GBA system bus: memory map, I/O dispatch, waitstates, DMA execution, open bus.

use crate::apu::Apu;
use crate::bios::{make_free_bios, BIOS_SIZE};
use crate::cart::Cart;
use crate::dma::{Dma, TIMING_IMMEDIATE, TIMING_SPECIAL};
use crate::irq::{Irq, IRQ_DMA0, IRQ_SERIAL};
use crate::keypad::Keypad;
use crate::ppu::{Ppu, OAM_SIZE, PRAM_SIZE, VRAM_SIZE};
use crate::state::Snap;
use crate::timers::Timers;

pub const EWRAM_SIZE: usize = 256 * 1024;
pub const IWRAM_SIZE: usize = 32 * 1024;

const WS_NONSEQ: [u32; 4] = [4, 3, 2, 8];

#[derive(Debug)]
pub struct Bus {
    pub bios: Vec<u8>,
    pub custom_bios: bool,
    pub bios_latch: u32,
    pub ewram: Vec<u8>,
    pub iwram: Vec<u8>,

    pub ppu: Ppu,
    pub apu: Apu,
    pub dma: Dma,
    pub timers: Timers,
    pub keypad: Keypad,
    pub irq: Irq,
    pub cart: Cart,

    pub waitcnt: u16,
    pub rcnt: u16,
    pub siocnt: u16,
    pub siodata: [u16; 4],
    pub siomlt_send: u16,
    pub joycnt: u16,
    pub memcnt_lo: u16,
    pub memcnt_hi: u16,

    pub cpu_pc: u32,
    pub open_bus: u32,
    pub cycles: u64,
    pub unhandled_io: u64,

    // mGBA debug logger (0x04FFF600..0x04FFF780)
    mgba_buf: [u8; 256],
    mgba_enabled: bool,
    pub tty: String,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Self {
        Bus {
            bios: make_free_bios(),
            custom_bios: false,
            bios_latch: 0xE129_F000,
            ewram: vec![0; EWRAM_SIZE],
            iwram: vec![0; IWRAM_SIZE],
            ppu: Ppu::new(),
            apu: Apu::new(),
            dma: Dma::default(),
            timers: Timers::default(),
            keypad: Keypad::default(),
            irq: Irq::default(),
            cart: Cart::new(),
            waitcnt: 0,
            rcnt: 0x8000,
            siocnt: 0,
            siodata: [0xFFFF; 4],
            siomlt_send: 0,
            joycnt: 0,
            memcnt_lo: 0x0020,
            memcnt_hi: 0x0D00,
            cpu_pc: 0,
            open_bus: 0,
            cycles: 0,
            unhandled_io: 0,
            mgba_buf: [0; 256],
            mgba_enabled: false,
            tty: String::new(),
        }
    }

    pub fn load_bios(&mut self, data: &[u8]) -> Result<(), String> {
        if data.len() != BIOS_SIZE {
            return Err(format!("invalid GBA BIOS size: {} bytes (expected 16384)", data.len()));
        }
        self.bios = data.to_vec();
        self.custom_bios = true;
        Ok(())
    }

    pub fn use_free_bios(&mut self) {
        self.bios = make_free_bios();
        self.custom_bios = false;
    }

    #[inline]
    pub fn wait_cycles(&self, addr: u32, is_32: bool) -> u32 {
        match (addr >> 24) & 0xFF {
            0x02 => {
                if is_32 { 6 } else { 3 }
            }
            0x05 | 0x06 => {
                if is_32 { 2 } else { 1 }
            }
            0x08 | 0x09 => self.rom_cycles(0, is_32),
            0x0A | 0x0B => self.rom_cycles(1, is_32),
            0x0C | 0x0D => self.rom_cycles(2, is_32),
            0x0E | 0x0F => 1 + WS_NONSEQ[(self.waitcnt & 3) as usize],
            _ => 1,
        }
    }

    #[inline]
    fn rom_cycles(&self, ws: usize, is_32: bool) -> u32 {
        let prefetch = (self.waitcnt & (1 << 14)) != 0;
        if prefetch && (self.cpu_pc >> 24) >= 0x08 && (self.cpu_pc >> 24) == (self.open_bus >> 24) {
            return if is_32 { 2 } else { 1 };
        }
        let n_idx = match ws {
            0 => (self.waitcnt >> 2) & 3,
            1 => (self.waitcnt >> 5) & 3,
            _ => (self.waitcnt >> 8) & 3,
        } as usize;
        let s_bit = match ws {
            0 => (self.waitcnt >> 4) & 1,
            1 => (self.waitcnt >> 7) & 1,
            _ => (self.waitcnt >> 10) & 1,
        };
        let n = 1 + WS_NONSEQ[n_idx];
        if !is_32 {
            return n;
        }
        let s = match (ws, s_bit) {
            (0, 0) => 3,
            (0, _) => 2,
            (1, 0) => 5,
            (1, _) => 2,
            (_, 0) => 9,
            (_, _) => 2,
        };
        n + s
    }

    #[inline]
    pub fn seq_cycles(&self, addr: u32, is_32: bool) -> u32 {
        match (addr >> 24) & 0xFF {
            0x02 => {
                if is_32 { 6 } else { 3 }
            }
            0x05 | 0x06 => {
                if is_32 { 2 } else { 1 }
            }
            0x08 | 0x09 => {
                let s = if (self.waitcnt & (1 << 4)) != 0 { 2 } else { 3 };
                if is_32 { s * 2 } else { s }
            }
            0x0A | 0x0B => {
                let s = if (self.waitcnt & (1 << 7)) != 0 { 2 } else { 5 };
                if is_32 { s * 2 } else { s }
            }
            0x0C | 0x0D => {
                let s = if (self.waitcnt & (1 << 10)) != 0 { 2 } else { 9 };
                if is_32 { s * 2 } else { s }
            }
            0x0E | 0x0F => 1 + WS_NONSEQ[(self.waitcnt & 3) as usize],
            _ => 1,
        }
    }

    pub fn add_cycles(&mut self, mut cycles: u32) {
        while cycles > 0 {
            let rem_draw = if !self.ppu.render_done {
                crate::ppu::CYCLES_DRAW.saturating_sub(self.ppu.line_cycles)
            } else {
                u32::MAX
            };
            let rem_hbl = if !self.ppu.hblank_done {
                crate::ppu::CYCLES_HBLANK.saturating_sub(self.ppu.line_cycles)
            } else {
                u32::MAX
            };
            let rem_line = crate::ppu::CYCLES_PER_LINE.saturating_sub(self.ppu.line_cycles);
            let step = cycles.min(rem_draw.max(1)).min(rem_hbl.max(1)).min(rem_line.max(1));

            self.cycles += step as u64;
            let tm_ovf = self.timers.tick(step, &mut self.irq);
            self.apu.on_timer_overflows(tm_ovf, &mut self.dma);
            self.apu.tick(step);
            self.ppu.tick(step, &mut self.irq, &mut self.dma);
            cycles -= step;
        }
    }

    /// Run any pending DMA channels in priority order (0..4), allowing higher-priority
    /// preemption and mid-transfer self-disable. Returns elapsed cycles.
    pub fn step_dma(&mut self) -> u32 {
        if !self.dma.any_pending() {
            return 0;
        }
        let mut total_cycles = 0u32;
        let mut safety = 0u32;

        while let Some(i) = (0..4).find(|&c| self.dma.ch[c].pending) {
            safety += 1;
            if safety > 0x4_0000 {
                for c in &mut self.dma.ch {
                    c.pending = false;
                }
                break;
            }

            let timing = self.dma.ch[i].timing();
            let is_fifo = (i == 1 || i == 2) && timing == TIMING_SPECIAL;
            let is_32 = if is_fifo { true } else { self.dma.ch[i].is_32bit() };
            if is_fifo && self.dma.ch[i].cur_count > 4 {
                self.dma.ch[i].cur_count = 4;
            }
            let step = if is_32 { 4i32 } else { 2i32 };

            let src_delta = match self.dma.ch[i].src_ctrl() {
                0 => step,
                1 => -step,
                2 => 0,
                _ => step,
            };
            let dst_delta = if is_fifo {
                0
            } else {
                match self.dma.ch[i].dst_ctrl() {
                    0 | 3 => step,
                    1 => -step,
                    _ => 0,
                }
            };

            let eeprom_write = i == 3 && !is_32 && self.cart.is_eeprom_addr(self.dma.ch[i].cur_dst);
            let eeprom_read = i == 3 && !is_32 && self.cart.is_eeprom_addr(self.dma.ch[i].cur_src);
            let is_rom = |a: u32| (0x0800_0000..0x0E00_0000).contains(&a);
            let mut rom_burst: Option<u32> = None;

            let mut preempted = false;
            while self.dma.ch[i].cur_count > 0 {
                self.dma.ch[i].cur_count -= 1;
                let rem = self.dma.ch[i].cur_count;
                let saddr = self.dma.ch[i].cur_src;
                let daddr = self.dma.ch[i].cur_dst;
                // Game Pak ROM addresses (0x08000000..0x0DFFFFFF) always increment on a burst
                let eff_src_delta = if is_rom(saddr) { step } else { src_delta };
                self.dma.ch[i].cur_src = saddr.wrapping_add(eff_src_delta as u32);
                self.dma.ch[i].cur_dst = daddr.wrapping_add(dst_delta as u32);

                if !eeprom_write && !eeprom_read && !is_rom(saddr) && !is_rom(daddr) {
                    rom_burst = None;
                }

                if is_32 {
                    let eff_s = if is_rom(saddr) {
                        let r = *rom_burst.get_or_insert(saddr & !3);
                        rom_burst = Some(r.wrapping_add(4));
                        r
                    } else {
                        saddr & !3
                    };
                    if eff_s >= 0x0200_0000 {
                        self.dma.ch[i].latch = self.read32(eff_s);
                    }
                    let v = self.dma.ch[i].latch;
                    self.open_bus = v;
                    let eff_d = if is_rom(daddr) {
                        let r = *rom_burst.get_or_insert(daddr & !3);
                        rom_burst = Some(r.wrapping_add(4));
                        r
                    } else {
                        daddr & !3
                    };
                    self.write32(eff_d, v);
                    total_cycles = total_cycles.saturating_add(self.seq_cycles(eff_s, true) + self.seq_cycles(eff_d, true));
                } else if eeprom_write {
                    let v = self.read16(saddr & !1);
                    self.dma.ch[i].latch = (v as u32) | ((v as u32) << 16);
                    self.cart.eeprom_push_bit((v & 1) as u8, rem);
                    total_cycles = total_cycles.saturating_add(2);
                } else if eeprom_read {
                    let v = self.cart.eeprom_read_bit();
                    self.dma.ch[i].latch = (v as u32) | ((v as u32) << 16);
                    self.write16(daddr & !1, v);
                    total_cycles = total_cycles.saturating_add(2);
                } else {
                    let eff_s = if is_rom(saddr) {
                        let r = *rom_burst.get_or_insert(saddr & !1);
                        rom_burst = Some(r.wrapping_add(2));
                        r
                    } else {
                        saddr & !1
                    };
                    if eff_s >= 0x0200_0000 {
                        let v = self.read16(eff_s) as u32;
                        self.dma.ch[i].latch = v | (v << 16);
                    }
                    let eff_d = if is_rom(daddr) {
                        let r = *rom_burst.get_or_insert(daddr & !1);
                        rom_burst = Some(r.wrapping_add(2));
                        r
                    } else {
                        daddr & !1
                    };
                    let v = (self.dma.ch[i].latch >> ((eff_d & 2) * 8)) as u16;
                    self.open_bus = self.dma.ch[i].latch;
                    self.write16(eff_d, v);
                    total_cycles = total_cycles.saturating_add(self.seq_cycles(eff_s, false) + self.seq_cycles(eff_d, false));
                }

                // Self-disable mid-transfer stops immediately without completion IRQ
                if !self.dma.ch[i].enabled() {
                    self.dma.ch[i].pending = false;
                    preempted = true;
                    break;
                }
                // Preempt if a higher-priority DMA channel just became pending
                if (0..i).any(|hi| self.dma.ch[hi].pending) {
                    preempted = true;
                    break;
                }
            }

            if preempted {
                total_cycles = total_cycles.saturating_add(2);
                continue;
            }

            self.dma.ch[i].pending = false;
            if self.dma.ch[i].irq_enabled() {
                self.irq.raise(IRQ_DMA0 << i);
            }

            if self.dma.ch[i].repeat() && timing != TIMING_IMMEDIATE {
                self.dma.ch[i].cur_count = if is_fifo { 4 } else { Dma::reload_count(i, self.dma.ch[i].cnt_l) };
                if !is_fifo && self.dma.ch[i].dst_ctrl() == 3 {
                    self.dma.ch[i].cur_dst = self.dma.ch[i].dad;
                }
            } else {
                self.dma.ch[i].cnt_h &= !(1 << 15);
            }
            total_cycles = total_cycles.saturating_add(2);
        }
        total_cycles
    }

    // --------------------------------------------------------- Memory reads
    pub fn read8(&mut self, addr: u32) -> u8 {
        match (addr >> 24) & 0xFF {
            0x00 => {
                if addr < BIOS_SIZE as u32 {
                    if self.cpu_pc < BIOS_SIZE as u32 {
                        self.bios[addr as usize]
                    } else {
                        ((self.bios_latch >> ((addr & 3) * 8)) & 0xFF) as u8
                    }
                } else {
                    ((self.open_bus >> ((addr & 3) * 8)) & 0xFF) as u8
                }
            }
            0x02 => self.ewram[(addr as usize) & (EWRAM_SIZE - 1)],
            0x03 => self.iwram[(addr as usize) & (IWRAM_SIZE - 1)],
            0x04 => {
                let v = self.read_io16(addr & !1);
                ((v >> ((addr & 1) * 8)) & 0xFF) as u8
            }
            0x05 => self.ppu.pram[(addr as usize) & (PRAM_SIZE - 1)],
            0x06 => match self.ppu.vram_addr(addr) {
                Some(off) if off < VRAM_SIZE => self.ppu.vram[off],
                _ => 0,
            },
            0x07 => self.ppu.oam[(addr as usize) & (OAM_SIZE - 1)],
            0x08..=0x0D => {
                let h = self.read16(addr & !1);
                ((h >> ((addr & 1) * 8)) & 0xFF) as u8
            }
            0x0E | 0x0F => self.cart.read_backup8(addr),
            _ => ((self.open_bus >> ((addr & 3) * 8)) & 0xFF) as u8,
        }
    }

    pub fn read16(&mut self, addr: u32) -> u16 {
        let a = addr & !1;
        match (a >> 24) & 0xFF {
            0x00 => {
                if a < BIOS_SIZE as u32 {
                    if self.cpu_pc < BIOS_SIZE as u32 {
                        let o = a as usize;
                        u16::from_le_bytes([self.bios[o], self.bios[o + 1]])
                    } else {
                        ((self.bios_latch >> ((a & 2) * 8)) & 0xFFFF) as u16
                    }
                } else {
                    ((self.open_bus >> ((a & 2) * 8)) & 0xFFFF) as u16
                }
            }
            0x02 => {
                let o = (a as usize) & (EWRAM_SIZE - 1);
                u16::from_le_bytes([self.ewram[o], self.ewram[o + 1]])
            }
            0x03 => {
                let o = (a as usize) & (IWRAM_SIZE - 1);
                u16::from_le_bytes([self.iwram[o], self.iwram[o + 1]])
            }
            0x04 => self.read_io16(a),
            0x05 => {
                let o = (a as usize) & (PRAM_SIZE - 1);
                u16::from_le_bytes([self.ppu.pram[o], self.ppu.pram[o + 1]])
            }
            0x06 => match self.ppu.vram_addr(a) {
                Some(o) if o + 1 < VRAM_SIZE => u16::from_le_bytes([self.ppu.vram[o], self.ppu.vram[o + 1]]),
                _ => 0,
            },
            0x07 => {
                let o = (a as usize) & (OAM_SIZE - 1);
                u16::from_le_bytes([self.ppu.oam[o], self.ppu.oam[o + 1]])
            }
            0x08..=0x0C => self.cart.read_rom16(a),
            0x0D => {
                if self.cart.is_eeprom_addr(a) {
                    self.cart.eeprom_read_bit()
                } else {
                    self.cart.read_rom16(a)
                }
            }
            0x0E | 0x0F => {
                let b = self.cart.read_backup8(addr) as u16;
                b | (b << 8)
            }
            _ => ((self.open_bus >> ((a & 2) * 8)) & 0xFFFF) as u16,
        }
    }

    pub fn read32(&mut self, addr: u32) -> u32 {
        let a = addr & !3;
        match (a >> 24) & 0xFF {
            0x00 => {
                if a < BIOS_SIZE as u32 {
                    if self.cpu_pc < BIOS_SIZE as u32 {
                        let o = a as usize;
                        let v = u32::from_le_bytes([self.bios[o], self.bios[o + 1], self.bios[o + 2], self.bios[o + 3]]);
                        self.bios_latch = v;
                        v
                    } else {
                        self.bios_latch
                    }
                } else {
                    self.open_bus
                }
            }
            0x02 => {
                let o = (a as usize) & (EWRAM_SIZE - 1);
                u32::from_le_bytes(self.ewram[o..o + 4].try_into().unwrap())
            }
            0x03 => {
                let o = (a as usize) & (IWRAM_SIZE - 1);
                u32::from_le_bytes(self.iwram[o..o + 4].try_into().unwrap())
            }
            0x0E | 0x0F => {
                let b = self.cart.read_backup8(addr) as u32;
                b * 0x0101_0101
            }
            0x01 | 0x10..=0xFF => self.open_bus,
            _ => {
                let lo = self.read16(a) as u32;
                let hi = self.read16(a.wrapping_add(2)) as u32;
                lo | (hi << 16)
            }
        }
    }

    // --------------------------------------------------------- Memory writes
    pub fn write8(&mut self, addr: u32, val: u8) {
        match (addr >> 24) & 0xFF {
            0x02 => self.ewram[(addr as usize) & (EWRAM_SIZE - 1)] = val,
            0x03 => self.iwram[(addr as usize) & (IWRAM_SIZE - 1)] = val,
            0x04 => self.write_io8(addr, val),
            0x05 => {
                // 8-bit writes to Palette RAM duplicate the byte across the halfword
                let o = (addr as usize & !1) & (PRAM_SIZE - 1);
                self.ppu.pram[o] = val;
                self.ppu.pram[o + 1] = val;
            }
            0x06 => {
                // 8-bit writes to BG VRAM duplicate the byte; OBJ VRAM ignores 8-bit writes
                if let Some(o) = self.ppu.vram_addr(addr & !1) {
                    let obj_start = if self.ppu.is_bitmap_mode() { 0x14000 } else { 0x10000 };
                    if o < obj_start {
                        self.ppu.vram[o] = val;
                        self.ppu.vram[o + 1] = val;
                    }
                }
            }
            0x07 => {} // OAM ignores 8-bit writes
            0x0E | 0x0F => self.cart.write_backup8(addr, val),
            _ => {}
        }
    }

    pub fn write16(&mut self, addr: u32, val: u16) {
        let a = addr & !1;
        let [lo, hi] = val.to_le_bytes();
        match (a >> 24) & 0xFF {
            0x02 => {
                let o = (a as usize) & (EWRAM_SIZE - 1);
                self.ewram[o] = lo;
                self.ewram[o + 1] = hi;
            }
            0x03 => {
                let o = (a as usize) & (IWRAM_SIZE - 1);
                self.iwram[o] = lo;
                self.iwram[o + 1] = hi;
            }
            0x04 => self.write_io16(a, val),
            0x05 => {
                let o = (a as usize) & (PRAM_SIZE - 1);
                self.ppu.pram[o] = lo;
                self.ppu.pram[o + 1] = hi;
            }
            0x06 => {
                if let Some(o) = self.ppu.vram_addr(a) {
                    if o + 1 < VRAM_SIZE {
                        self.ppu.vram[o] = lo;
                        self.ppu.vram[o + 1] = hi;
                    }
                }
            }
            0x07 => {
                let o = (a as usize) & (OAM_SIZE - 1);
                self.ppu.oam[o] = lo;
                self.ppu.oam[o + 1] = hi;
            }
            0x08..=0x0D => self.cart.write_rom16(a, val),
            0x0E | 0x0F => {
                let b = ((val >> ((addr & 1) * 8)) & 0xFF) as u8;
                self.cart.write_backup8(addr, b);
            }
            _ => {}
        }
    }

    pub fn write32(&mut self, addr: u32, val: u32) {
        let a = addr & !3;
        match (a >> 24) & 0xFF {
            0x02 => {
                let o = (a as usize) & (EWRAM_SIZE - 1);
                self.ewram[o..o + 4].copy_from_slice(&val.to_le_bytes());
            }
            0x03 => {
                let o = (a as usize) & (IWRAM_SIZE - 1);
                self.iwram[o..o + 4].copy_from_slice(&val.to_le_bytes());
            }
            0x04 => {
                if a == 0x0400_00A0 {
                    self.apu.fifo_a.push_word(val);
                } else if a == 0x0400_00A4 {
                    self.apu.fifo_b.push_word(val);
                } else {
                    self.write_io16(a, val as u16);
                    self.write_io16(a + 2, (val >> 16) as u16);
                }
            }
            0x0E | 0x0F => {
                let b = ((val >> ((addr & 3) * 8)) & 0xFF) as u8;
                self.cart.write_backup8(addr, b);
            }
            _ => {
                self.write16(a, val as u16);
                self.write16(a + 2, (val >> 16) as u16);
            }
        }
    }

    // --------------------------------------------------------- I/O 0x04xxxxxx
    fn read_io16(&mut self, addr: u32) -> u16 {
        let off = addr & 0x00FF_FFFF;
        match off {
            0x000 => self.ppu.dispcnt,
            0x002 => self.ppu.greenswap,
            0x004 => self.ppu.dispstat,
            0x006 => self.ppu.vcount,
            0x008..=0x00E => self.ppu.bgcnt[((off - 0x008) / 2) as usize],
            0x048 => self.ppu.winin,
            0x04A => self.ppu.winout,
            0x050 => self.ppu.bldcnt,
            0x052 => self.ppu.bldalpha,
            0x060..=0x09E => self.apu.read16(off),
            0x0B8 => 0,
            0x0BA => self.dma.read_cnt_h(0),
            0x0C4 => 0,
            0x0C6 => self.dma.read_cnt_h(1),
            0x0D0 => 0,
            0x0D2 => self.dma.read_cnt_h(2),
            0x0DC => 0,
            0x0DE => self.dma.read_cnt_h(3),
            0x100 | 0x104 | 0x108 | 0x10C => self.timers.read_cnt_l(((off - 0x100) / 4) as usize),
            0x102 | 0x106 | 0x10A | 0x10E => self.timers.read_cnt_h(((off - 0x102) / 4) as usize),
            0x120..=0x126 => self.siodata[((off - 0x120) / 2) as usize],
            0x128 => self.siocnt,
            0x12A => self.siomlt_send,
            0x130 => self.keypad.keyinput(),
            0x132 => self.keypad.keycnt,
            0x134 => self.rcnt,
            0x140 => self.joycnt,
            0x150..=0x15A => 0,
            0x200 => self.irq.ie,
            0x202 => self.irq.flags,
            0x204 => self.waitcnt,
            0x208 => self.irq.ime as u16,
            0x300 => self.irq.postflg as u16,
            0x800 => self.memcnt_lo,
            0x802 => self.memcnt_hi,
            0xFFF780 if self.mgba_enabled => 0x1DEA,
            _ => {
                self.unhandled_io += 1;
                ((self.open_bus >> ((addr & 2) * 8)) & 0xFFFF) as u16
            }
        }
    }

    fn write_io8(&mut self, addr: u32, val: u8) {
        let off = addr & 0x00FF_FFFF;
        match off {
            0x0A0..=0x0A3 => self.apu.fifo_a.push_byte(val as i8),
            0x0A4..=0x0A7 => self.apu.fifo_b.push_byte(val as i8),
            0x300 if self.cpu_pc < BIOS_SIZE as u32 => {
                self.irq.postflg |= val & 1;
            }
            0x301 if self.cpu_pc < BIOS_SIZE as u32 => {
                if (val & 0x80) == 0 {
                    self.irq.halted = true;
                } else {
                    self.irq.stopped = true;
                    self.irq.halted = true;
                }
            }
            0x300 | 0x301 => {} // Ignored outside BIOS
            0xFFF600..=0xFFF6FF => {
                self.mgba_buf[(off - 0xFFF600) as usize] = val;
            }
            _ => {
                let base = addr & !1;
                let cur = self.latch_io16_for_byte_write(off & !1, base);
                let next = if (addr & 1) == 0 {
                    (cur & 0xFF00) | val as u16
                } else {
                    (cur & 0x00FF) | ((val as u16) << 8)
                };
                self.write_io16(base, next);
            }
        }
    }

    /// Return the current internal 16-bit register value when updating a single
    /// byte via `STRB` (including write-only PPU/DMA/Timer registers, so the
    /// sibling byte is preserved instead of overwritten with open bus).
    fn latch_io16_for_byte_write(&mut self, aligned_off: u32, base: u32) -> u16 {
        match aligned_off {
            0x202 => 0, // IF is write-1-to-clear
            0x010 | 0x014 | 0x018 | 0x01C => self.ppu.bghofs[((aligned_off - 0x010) / 4) as usize],
            0x012 | 0x016 | 0x01A | 0x01E => self.ppu.bgvofs[((aligned_off - 0x012) / 4) as usize],
            0x020 => self.ppu.bgpa[0] as u16,
            0x022 => self.ppu.bgpb[0] as u16,
            0x024 => self.ppu.bgpc[0] as u16,
            0x026 => self.ppu.bgpd[0] as u16,
            0x028 => self.ppu.bgx[0] as u16,
            0x02A => (self.ppu.bgx[0] >> 16) as u16,
            0x02C => self.ppu.bgy[0] as u16,
            0x02E => (self.ppu.bgy[0] >> 16) as u16,
            0x030 => self.ppu.bgpa[1] as u16,
            0x032 => self.ppu.bgpb[1] as u16,
            0x034 => self.ppu.bgpc[1] as u16,
            0x036 => self.ppu.bgpd[1] as u16,
            0x038 => self.ppu.bgx[1] as u16,
            0x03A => (self.ppu.bgx[1] >> 16) as u16,
            0x03C => self.ppu.bgy[1] as u16,
            0x03E => (self.ppu.bgy[1] >> 16) as u16,
            0x040 => self.ppu.winh[0],
            0x042 => self.ppu.winh[1],
            0x044 => self.ppu.winv[0],
            0x046 => self.ppu.winv[1],
            0x04C => self.ppu.mosaic,
            0x054 => self.ppu.bldy,
            0x0B0 | 0x0BC | 0x0C8 | 0x0D4 => self.dma.ch[((aligned_off - 0x0B0) / 12) as usize].sad as u16,
            0x0B2 | 0x0BE | 0x0CA | 0x0D6 => (self.dma.ch[((aligned_off - 0x0B2) / 12) as usize].sad >> 16) as u16,
            0x0B4 | 0x0C0 | 0x0CC | 0x0D8 => self.dma.ch[((aligned_off - 0x0B4) / 12) as usize].dad as u16,
            0x0B6 | 0x0C2 | 0x0CE | 0x0DA => (self.dma.ch[((aligned_off - 0x0B6) / 12) as usize].dad >> 16) as u16,
            0x0B8 | 0x0C4 | 0x0D0 | 0x0DC => self.dma.ch[((aligned_off - 0x0B8) / 12) as usize].cnt_l,
            0x100 | 0x104 | 0x108 | 0x10C => self.timers.ch[((aligned_off - 0x100) / 4) as usize].reload,
            _ => self.read_io16(base),
        }
    }

    fn write_io16(&mut self, addr: u32, val: u16) {
        let off = addr & 0x00FF_FFFF;
        match off {
            0x000 => self.ppu.dispcnt = val,
            0x002 => self.ppu.greenswap = val & 1,
            0x004 => self.ppu.write_dispstat(val, &mut self.irq),
            0x006 => {} // VCOUNT is read-only
            0x008..=0x00E => {
                let i = ((off - 0x008) / 2) as usize;
                let mask = if i < 2 { 0xDFCF } else { 0xFFCF };
                self.ppu.bgcnt[i] = val & mask;
            }
            0x010 | 0x014 | 0x018 | 0x01C => self.ppu.bghofs[((off - 0x010) / 4) as usize] = val & 0x01FF,
            0x012 | 0x016 | 0x01A | 0x01E => self.ppu.bgvofs[((off - 0x012) / 4) as usize] = val & 0x01FF,
            0x020 => self.ppu.bgpa[0] = val as i16,
            0x022 => self.ppu.bgpb[0] = val as i16,
            0x024 => self.ppu.bgpc[0] = val as i16,
            0x026 => self.ppu.bgpd[0] = val as i16,
            0x028 => self.ppu.write_bgx(0, false, val),
            0x02A => self.ppu.write_bgx(0, true, val),
            0x02C => self.ppu.write_bgy(0, false, val),
            0x02E => self.ppu.write_bgy(0, true, val),
            0x030 => self.ppu.bgpa[1] = val as i16,
            0x032 => self.ppu.bgpb[1] = val as i16,
            0x034 => self.ppu.bgpc[1] = val as i16,
            0x036 => self.ppu.bgpd[1] = val as i16,
            0x038 => self.ppu.write_bgx(1, false, val),
            0x03A => self.ppu.write_bgx(1, true, val),
            0x03C => self.ppu.write_bgy(1, false, val),
            0x03E => self.ppu.write_bgy(1, true, val),
            0x040 => self.ppu.winh[0] = val,
            0x042 => self.ppu.winh[1] = val,
            0x044 => self.ppu.winv[0] = val,
            0x046 => self.ppu.winv[1] = val,
            0x048 => self.ppu.winin = val & 0x3F3F,
            0x04A => self.ppu.winout = val & 0x3F3F,
            0x04C => self.ppu.mosaic = val,
            0x050 => self.ppu.bldcnt = val & 0x3FFF,
            0x052 => self.ppu.bldalpha = val & 0x1F1F,
            0x054 => self.ppu.bldy = val & 0x001F,
            0x060..=0x09E => self.apu.write16(off, val),
            0x0A0 | 0x0A2 => {
                let [lo, hi] = val.to_le_bytes();
                self.apu.fifo_a.push_byte(lo as i8);
                self.apu.fifo_a.push_byte(hi as i8);
            }
            0x0A4 | 0x0A6 => {
                let [lo, hi] = val.to_le_bytes();
                self.apu.fifo_b.push_byte(lo as i8);
                self.apu.fifo_b.push_byte(hi as i8);
            }
            // DMA 0..3
            0x0B0 | 0x0BC | 0x0C8 | 0x0D4 => {
                let i = ((off - 0x0B0) / 12) as usize;
                let s = (self.dma.ch[i].sad & 0xFFFF_0000) | val as u32;
                self.dma.write_sad(i, s);
            }
            0x0B2 | 0x0BE | 0x0CA | 0x0D6 => {
                let i = ((off - 0x0B2) / 12) as usize;
                let s = (self.dma.ch[i].sad & 0x0000_FFFF) | ((val as u32) << 16);
                self.dma.write_sad(i, s);
            }
            0x0B4 | 0x0C0 | 0x0CC | 0x0D8 => {
                let i = ((off - 0x0B4) / 12) as usize;
                let d = (self.dma.ch[i].dad & 0xFFFF_0000) | val as u32;
                self.dma.write_dad(i, d);
            }
            0x0B6 | 0x0C2 | 0x0CE | 0x0DA => {
                let i = ((off - 0x0B6) / 12) as usize;
                let d = (self.dma.ch[i].dad & 0x0000_FFFF) | ((val as u32) << 16);
                self.dma.write_dad(i, d);
            }
            0x0B8 | 0x0C4 | 0x0D0 | 0x0DC => self.dma.write_cnt_l(((off - 0x0B8) / 12) as usize, val),
            0x0BA | 0x0C6 | 0x0D2 | 0x0DE => self.dma.write_cnt_h(((off - 0x0BA) / 12) as usize, val),
            // Timers
            0x100 | 0x104 | 0x108 | 0x10C => self.timers.write_cnt_l(((off - 0x100) / 4) as usize, val),
            0x102 | 0x106 | 0x10A | 0x10E => self.timers.write_cnt_h(((off - 0x102) / 4) as usize, val),
            // Serial stub (unplugged cable)
            0x120..=0x126 => self.siodata[((off - 0x120) / 2) as usize] = val,
            0x128 => {
                self.siocnt = val & !0x0080;
                if (val & 0x0080) != 0 && (val & 1) != 0 {
                    // Internal clock master transfer completes with 0xFFFF (unplugged)
                    self.siodata = [0xFFFF; 4];
                    if (val & (1 << 14)) != 0 {
                        self.irq.raise(IRQ_SERIAL);
                    }
                }
            }
            0x12A => self.siomlt_send = val,
            0x132 => self.keypad.write_keycnt(val, &mut self.irq),
            0x134 => self.rcnt = val,
            0x140 => self.joycnt = (self.joycnt & !(val & 7)) | (val & 0x40),
            0x200 => {
                self.irq.ie = val & 0x3FFF;
                self.irq.wake_check();
            }
            0x202 => {
                self.irq.flags &= !val;
            }
            0x204 => self.waitcnt = val & 0x7FFF,
            0x208 => self.irq.ime = (val & 1) != 0,
            0x300 if self.cpu_pc < BIOS_SIZE as u32 => {
                self.irq.postflg |= (val & 1) as u8;
                let haltcnt = (val >> 8) as u8;
                if (haltcnt & 0x80) == 0 {
                    self.irq.halted = true;
                } else {
                    self.irq.stopped = true;
                    self.irq.halted = true;
                }
            }
            0x300 => {} // POSTFLG/HALTCNT ignored outside BIOS
            0x800 => self.memcnt_lo = val,
            0x802 => self.memcnt_hi = val,
            // mGBA debug print interface
            0xFFF600..=0xFFF6FE => {
                let i = (off - 0xFFF600) as usize;
                let [lo, hi] = val.to_le_bytes();
                self.mgba_buf[i] = lo;
                self.mgba_buf[i + 1] = hi;
            }
            0xFFF700 if self.mgba_enabled && (val & 0x100) != 0 => {
                let end = self.mgba_buf.iter().position(|&b| b == 0).unwrap_or(256);
                if self.tty.len() < 1 << 20 {
                    self.tty.push_str(&String::from_utf8_lossy(&self.mgba_buf[..end]));
                    self.tty.push('\n');
                }
                self.mgba_buf.fill(0);
            }
            0xFFF780 => self.mgba_enabled = val == 0xC0DE,
            _ => self.unhandled_io += 1,
        }
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("BUS ");
        s.u32(&mut self.bios_latch);
        s.fixed_u8(&mut self.ewram);
        s.fixed_u8(&mut self.iwram);
        self.ppu.snap(s);
        self.apu.snap(s);
        self.dma.snap(s);
        self.timers.snap(s);
        self.keypad.snap(s);
        self.irq.snap(s);
        self.cart.snap(s);
        s.u16(&mut self.waitcnt);
        s.u16(&mut self.rcnt);
        s.u16(&mut self.siocnt);
        s.arr_u16(&mut self.siodata);
        s.u16(&mut self.siomlt_send);
        s.u16(&mut self.joycnt);
        s.u16(&mut self.memcnt_lo);
        s.u16(&mut self.memcnt_hi);
        s.u32(&mut self.cpu_pc);
        s.u32(&mut self.open_bus);
        s.u64(&mut self.cycles);
    }
}
