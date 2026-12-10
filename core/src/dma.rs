//! 4-channel DMA controller (`0x040000B0..0x040000DF`).

use crate::state::Snap;

pub const TIMING_IMMEDIATE: u16 = 0;
pub const TIMING_VBLANK: u16 = 1;
pub const TIMING_HBLANK: u16 = 2;
pub const TIMING_SPECIAL: u16 = 3;

#[derive(Debug, Default, Clone)]
pub struct DmaChan {
    pub sad: u32,
    pub dad: u32,
    pub cnt_l: u16,
    pub cnt_h: u16,
    pub cur_src: u32,
    pub cur_dst: u32,
    pub cur_count: u32,
    pub latch: u32,
    pub pending: bool,
}

impl DmaChan {
    #[inline]
    pub fn enabled(&self) -> bool {
        (self.cnt_h & (1 << 15)) != 0
    }
    #[inline]
    pub fn irq_enabled(&self) -> bool {
        (self.cnt_h & (1 << 14)) != 0
    }
    #[inline]
    pub fn timing(&self) -> u16 {
        (self.cnt_h >> 12) & 3
    }
    #[inline]
    pub fn is_32bit(&self) -> bool {
        (self.cnt_h & (1 << 10)) != 0
    }
    #[inline]
    pub fn repeat(&self) -> bool {
        (self.cnt_h & (1 << 9)) != 0
    }
    #[inline]
    pub fn src_ctrl(&self) -> u16 {
        (self.cnt_h >> 7) & 3
    }
    #[inline]
    pub fn dst_ctrl(&self) -> u16 {
        (self.cnt_h >> 5) & 3
    }
}

#[derive(Debug, Default, Clone)]
pub struct Dma {
    pub ch: [DmaChan; 4],
}

impl Dma {
    pub fn write_sad(&mut self, i: usize, val: u32) {
        let mask = if i == 0 { 0x07FF_FFFF } else { 0x0FFF_FFFF };
        self.ch[i].sad = val & mask;
    }

    pub fn write_dad(&mut self, i: usize, val: u32) {
        let mask = if i == 3 { 0x0FFF_FFFF } else { 0x07FF_FFFF };
        self.ch[i].dad = val & mask;
    }

    pub fn write_cnt_l(&mut self, i: usize, val: u16) {
        let mask = if i == 3 { 0xFFFF } else { 0x3FFF };
        self.ch[i].cnt_l = val & mask;
    }

    pub fn read_cnt_h(&self, i: usize) -> u16 {
        let mask = if i == 3 { 0xFFE0 } else { 0xF7E0 };
        self.ch[i].cnt_h & mask
    }

    pub fn write_cnt_h(&mut self, i: usize, val: u16) {
        let mask = if i == 3 { 0xFFE0 } else { 0xF7E0 };
        let was_on = self.ch[i].enabled();
        self.ch[i].cnt_h = val & mask;
        let c = &mut self.ch[i];
        if !was_on && c.enabled() {
            c.cur_src = c.sad;
            c.cur_dst = c.dad;
            c.cur_count = Self::reload_count(i, c.cnt_l);
            if c.timing() == TIMING_IMMEDIATE {
                c.pending = true;
            }
        } else if !c.enabled() {
            c.pending = false;
        }
    }

    #[inline]
    pub fn reload_count(i: usize, cnt_l: u16) -> u32 {
        match (i, cnt_l) {
            (3, 0) => 0x1_0000,
            (_, 0) => 0x4000,
            (_, n) => n as u32,
        }
    }

    pub fn trigger(&mut self, timing: u16) {
        for i in 0..4 {
            if self.ch[i].enabled() && self.ch[i].timing() == timing {
                self.ch[i].pending = true;
            }
        }
    }

    pub fn trigger_fifo(&mut self, fifo_addr: u32) {
        for i in [1, 2] {
            let c = &mut self.ch[i];
            if c.enabled() && c.timing() == TIMING_SPECIAL && c.dad == fifo_addr {
                c.pending = true;
            }
        }
    }

    pub fn trigger_video_capture(&mut self, line: u16) {
        let c = &mut self.ch[3];
        if c.enabled() && c.timing() == TIMING_SPECIAL {
            if (2..162).contains(&line) {
                c.pending = true;
            } else if line == 162 {
                c.cnt_h &= !(1 << 15);
                c.pending = false;
            }
        }
    }

    #[inline]
    pub fn any_pending(&self) -> bool {
        self.ch[0].pending || self.ch[1].pending || self.ch[2].pending || self.ch[3].pending
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("DMA ");
        for c in &mut self.ch {
            s.u32(&mut c.sad);
            s.u32(&mut c.dad);
            s.u16(&mut c.cnt_l);
            s.u16(&mut c.cnt_h);
            s.u32(&mut c.cur_src);
            s.u32(&mut c.cur_dst);
            s.u32(&mut c.cur_count);
            s.u32(&mut c.latch);
            s.bool(&mut c.pending);
            if s.is_loading() {
                c.cur_count = c.cur_count.min(0x1_0000);
            }
        }
    }
}
