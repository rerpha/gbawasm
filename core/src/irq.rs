//! Interrupt controller (`IE`, `IF`, `IME`, `HALTCNT`, `POSTFLG`).

use crate::state::Snap;

pub const IRQ_VBLANK: u16 = 1 << 0;
pub const IRQ_HBLANK: u16 = 1 << 1;
pub const IRQ_VCOUNT: u16 = 1 << 2;
pub const IRQ_TIMER0: u16 = 1 << 3;
pub const IRQ_TIMER1: u16 = 1 << 4;
pub const IRQ_TIMER2: u16 = 1 << 5;
pub const IRQ_TIMER3: u16 = 1 << 6;
pub const IRQ_SERIAL: u16 = 1 << 7;
pub const IRQ_DMA0: u16 = 1 << 8;
pub const IRQ_DMA1: u16 = 1 << 9;
pub const IRQ_DMA2: u16 = 1 << 10;
pub const IRQ_DMA3: u16 = 1 << 11;
pub const IRQ_KEYPAD: u16 = 1 << 12;
pub const IRQ_GAMEPAK: u16 = 1 << 13;

#[derive(Debug, Default, Clone)]
pub struct Irq {
    pub ie: u16,
    pub flags: u16,
    pub ime: bool,
    pub halted: bool,
    pub stopped: bool,
    pub postflg: u8,
}

impl Irq {
    #[inline]
    pub fn raise(&mut self, mask: u16) {
        self.flags |= mask & 0x3FFF;
        if (self.ie & self.flags) != 0 {
            self.halted = false;
            if (mask & (IRQ_KEYPAD | IRQ_SERIAL | IRQ_GAMEPAK)) != 0 {
                self.stopped = false;
            }
        }
    }

    #[inline]
    pub fn wake_check(&mut self) {
        if (self.ie & self.flags) != 0 {
            self.halted = false;
        }
    }

    #[inline]
    pub fn pending(&self) -> bool {
        self.ime && (self.ie & self.flags) != 0
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("IRQ ");
        s.u16(&mut self.ie);
        s.u16(&mut self.flags);
        s.bool(&mut self.ime);
        s.bool(&mut self.halted);
        s.bool(&mut self.stopped);
        s.u8(&mut self.postflg);
    }
}
