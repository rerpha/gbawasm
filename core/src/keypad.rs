//! GBA 10-button keypad (`KEYINPUT` 0x04000130, `KEYCNT` 0x04000132).

use crate::irq::{Irq, IRQ_KEYPAD};
use crate::state::Snap;

pub mod buttons {
    pub const A: u16 = 1 << 0;
    pub const B: u16 = 1 << 1;
    pub const SELECT: u16 = 1 << 2;
    pub const START: u16 = 1 << 3;
    pub const RIGHT: u16 = 1 << 4;
    pub const LEFT: u16 = 1 << 5;
    pub const UP: u16 = 1 << 6;
    pub const DOWN: u16 = 1 << 7;
    pub const R: u16 = 1 << 8;
    pub const L: u16 = 1 << 9;
    pub const ALL: u16 = 0x03FF;
}

#[derive(Debug, Default, Clone)]
pub struct Keypad {
    /// Pressed buttons (1 = held; inverted when read via `KEYINPUT`).
    pub buttons: u16,
    pub keycnt: u16,
    prev_met: bool,
}

impl Keypad {
    #[inline]
    pub fn keyinput(&self) -> u16 {
        0x03FF ^ (self.buttons & 0x03FF)
    }

    pub fn set_buttons(&mut self, mask: u16, irq: &mut Irq) {
        self.buttons = mask & 0x03FF;
        self.update_irq(irq);
    }

    pub fn write_keycnt(&mut self, val: u16, irq: &mut Irq) {
        self.keycnt = val & 0xC3FF;
        self.update_irq(irq);
    }

    fn update_irq(&mut self, irq: &mut Irq) {
        let sel = self.keycnt & 0x03FF;
        let held = self.buttons & sel;
        let met = if (self.keycnt & (1 << 15)) != 0 {
            sel != 0 && held == sel // AND mode
        } else {
            held != 0 // OR mode
        };
        if (self.keycnt & (1 << 14)) != 0 && met && !self.prev_met {
            irq.raise(IRQ_KEYPAD);
        }
        self.prev_met = met;
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("KEYS");
        s.u16(&mut self.buttons);
        s.u16(&mut self.keycnt);
        s.bool(&mut self.prev_met);
    }
}
