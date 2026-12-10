//! Four 16-bit hardware timers (`0x04000100..0x0400010F`).

use crate::irq::{Irq, IRQ_TIMER0};
use crate::state::Snap;

const PRESCALER_SHIFT: [u32; 4] = [0, 6, 8, 10]; // 1, 64, 256, 1024

#[derive(Debug, Default, Clone, Copy)]
pub struct Timer {
    pub reload: u16,
    pub counter: u16,
    pub cnt: u16,
    pub sub: u32,
}

impl Timer {
    #[inline]
    pub fn enabled(&self) -> bool {
        (self.cnt & (1 << 7)) != 0
    }
    #[inline]
    pub fn cascade(&self) -> bool {
        (self.cnt & (1 << 2)) != 0
    }
    #[inline]
    pub fn irq_enabled(&self) -> bool {
        (self.cnt & (1 << 6)) != 0
    }
}

#[derive(Debug, Default, Clone)]
pub struct Timers {
    pub ch: [Timer; 4],
}

impl Timers {
    pub fn read_cnt_l(&self, i: usize) -> u16 {
        self.ch[i].counter
    }

    pub fn read_cnt_h(&self, i: usize) -> u16 {
        self.ch[i].cnt & 0x00C7
    }

    pub fn write_cnt_l(&mut self, i: usize, val: u16) {
        self.ch[i].reload = val;
    }

    pub fn write_cnt_h(&mut self, i: usize, val: u16) {
        let was_on = self.ch[i].enabled();
        self.ch[i].cnt = val & 0x00C7;
        if !was_on && self.ch[i].enabled() {
            self.ch[i].counter = self.ch[i].reload;
            self.ch[i].sub = 0;
        }
    }

    /// Advance all timers by `cycles` CPU clocks; returns `[tm0, tm1]` overflow counts
    /// so the APU can clock DirectSound FIFOs A and B.
    pub fn tick(&mut self, cycles: u32, irq: &mut Irq) -> [u32; 2] {
        let mut fifo_ticks = [0u32; 2];
        let mut prev_overflows = 0u32;

        for i in 0..4 {
            let t = &mut self.ch[i];
            if !t.enabled() {
                prev_overflows = 0;
                continue;
            }
            let increments = if i > 0 && t.cascade() {
                prev_overflows
            } else {
                let shift = PRESCALER_SHIFT[(t.cnt & 3) as usize];
                let mask = (1u32 << shift) - 1;
                let total = t.sub + cycles;
                t.sub = total & mask;
                total >> shift
            };

            let mut overflows = 0u32;
            if increments > 0 {
                let rem = 0x10000 - t.counter as u32;
                if increments < rem {
                    t.counter = (t.counter as u32 + increments) as u16;
                } else {
                    let after_first = increments - rem;
                    let period = (0x10000 - t.reload as u32).max(1);
                    overflows = 1 + after_first / period;
                    t.counter = (t.reload as u32 + (after_first % period)) as u16;
                }
            }

            if overflows > 0 && t.irq_enabled() {
                irq.raise(IRQ_TIMER0 << i);
            }
            if i < 2 {
                fifo_ticks[i] = overflows;
            }
            prev_overflows = overflows;
        }
        fifo_ticks
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("TMRS");
        for t in &mut self.ch {
            s.u16(&mut t.reload);
            s.u16(&mut t.counter);
            s.u16(&mut t.cnt);
            s.u32(&mut t.sub);
        }
    }
}
