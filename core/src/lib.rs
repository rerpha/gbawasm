//! Game Boy Advance emulator core.
#![allow(clippy::identity_op, clippy::needless_range_loop, clippy::too_many_arguments)]

pub mod apu;
pub mod bios;
pub mod bus;
pub mod cart;
pub mod cpu;
pub mod dma;
pub mod irq;
pub mod keypad;
pub mod ppu;
pub mod state;
pub mod timers;

use bus::{Bus, EWRAM_SIZE};
use cpu::Cpu;

pub const CYCLES_PER_FRAME: u64 = ppu::LINES_PER_FRAME as u64 * ppu::CYCLES_PER_LINE as u64; // 280,896

#[derive(Debug)]
pub struct Gba {
    pub cpu: Cpu,
    pub bus: Bus,
    pub lcd_color: bool,
    multiboot_image: Option<Vec<u8>>,
}

impl Default for Gba {
    fn default() -> Self {
        Self::new()
    }
}

/// Heuristic for GBA EWRAM multiboot images (`.mb` or `<= 256 KiB` images linked for `0x02000000`).
pub fn is_multiboot(data: &[u8], hint_mb: bool) -> bool {
    if data.is_empty() || data.len() > EWRAM_SIZE {
        return false;
    }
    if hint_mb {
        return true;
    }
    // Many multiboot binaries put `LDR PC, =0x0200xxxx` right after header or at 0x00/0xC0
    if data.len() >= 0xE0 {
        for off in (0xC0..0xE0).step_by(4) {
            let w = u32::from_le_bytes(data[off..off + 4].try_into().unwrap());
            if (w & 0xFF00_0000) == 0x0200_0000 {
                return true;
            }
        }
    }
    false
}

impl Gba {
    pub fn new() -> Self {
        let mut g = Gba { cpu: Cpu::new(), bus: Bus::new(), lcd_color: false, multiboot_image: None };
        g.cpu.init_direct_boot(0x0800_0000, &mut g.bus);
        g
    }

    pub fn load_bios(&mut self, data: &[u8]) -> Result<(), String> {
        self.bus.load_bios(data)
    }

    pub fn use_free_bios(&mut self) {
        self.bus.use_free_bios();
    }

    /// Load a cartridge ROM (`.gba`) or EWRAM multiboot program (`.mb`) and boot it.
    pub fn load_rom(&mut self, data: &[u8], hint_mb: bool, boot_bios: bool) -> Result<(), String> {
        if data.len() < 4 {
            return Err("ROM image is too small (expected at least 4 bytes)".into());
        }
        if data.len() > 32 * 1024 * 1024 {
            return Err(format!("ROM image is too large ({} bytes; max 32 MiB)", data.len()));
        }
        let custom_bios = self.bus.custom_bios;
        let bios_bytes = std::mem::take(&mut self.bus.bios);
        self.bus = Bus::new();
        self.bus.bios = bios_bytes;
        self.bus.custom_bios = custom_bios;

        if is_multiboot(data, hint_mb) {
            self.multiboot_image = Some(data.to_vec());
            self.bus.ewram[..data.len()].copy_from_slice(data);
            self.bus.iwram[0x7FFA] = 1;
            self.cpu.init_direct_boot(0x0200_0000, &mut self.bus);
        } else {
            self.multiboot_image = None;
            self.bus.cart.load_rom(data);
            if boot_bios && self.bus.custom_bios {
                self.cpu.init_bios_boot(&mut self.bus);
            } else {
                self.cpu.init_direct_boot(0x0800_0000, &mut self.bus);
            }
        }
        Ok(())
    }

    /// Boot into the loaded BIOS without a cartridge (e.g. BIOS intro screen).
    pub fn boot_bios_only(&mut self) {
        self.cpu.init_bios_boot(&mut self.bus);
    }

    #[inline]
    pub fn step(&mut self) {
        let c = self.cpu.step(&mut self.bus);
        self.bus.add_cycles(c);
    }

    /// Run until the PPU enters the next VBlank (`280,896` cycles/frame).
    pub fn run_frame(&mut self) {
        let start = self.bus.ppu.frame_count;
        let limit = self.bus.cycles + CYCLES_PER_FRAME * 2;
        while self.bus.ppu.frame_count == start && self.bus.cycles < limit {
            self.step();
        }
    }

    pub fn set_buttons(&mut self, mask: u16) {
        self.bus.keypad.set_buttons(mask, &mut self.bus.irq);
    }

    pub fn take_audio(&mut self, out: &mut Vec<i16>) {
        out.extend_from_slice(&self.bus.apu.output);
        self.bus.apu.output.clear();
    }

    pub fn render(&self, out: &mut Vec<u8>) -> (u32, u32) {
        self.bus.ppu.render_display(out, self.lcd_color)
    }

    pub fn reset(&mut self, boot_bios: bool) {
        let custom_bios = self.bus.custom_bios;
        let bios = std::mem::take(&mut self.bus.bios);
        let rom = std::mem::take(&mut self.bus.cart.rom);
        let save_type = self.bus.cart.save_type;
        let save = std::mem::take(&mut self.bus.cart.save);
        let rtc = self.bus.cart.rtc.clone();
        let mb = self.multiboot_image.clone();

        self.bus = Bus::new();
        self.bus.bios = bios;
        self.bus.custom_bios = custom_bios;

        if let Some(mb_data) = mb {
            self.multiboot_image = Some(mb_data.clone());
            self.bus.ewram[..mb_data.len()].copy_from_slice(&mb_data);
            self.bus.iwram[0x7FFA] = 1;
            self.cpu.init_direct_boot(0x0200_0000, &mut self.bus);
        } else {
            self.bus.cart.load_rom(&rom);
            self.bus.cart.save_type = save_type;
            self.bus.cart.save = save;
            self.bus.cart.rtc = rtc;
            if boot_bios && self.bus.custom_bios {
                self.cpu.init_bios_boot(&mut self.bus);
            } else {
                self.cpu.init_direct_boot(0x0800_0000, &mut self.bus);
            }
        }
    }

    // --------------------------------------------------------- Cartridge saves
    pub fn save_data(&self) -> Option<&[u8]> {
        self.bus.cart.save_bytes()
    }

    pub fn load_save_data(&mut self, data: &[u8]) -> Result<(), String> {
        self.bus.cart.load_save(data)
    }

    pub fn save_take_dirty(&mut self) -> bool {
        if self.bus.cart.dirty {
            self.bus.cart.dirty = false;
            true
        } else {
            false
        }
    }

    pub fn format_save(&mut self) {
        self.bus.cart.save.fill(0xFF);
        self.bus.cart.dirty = true;
    }

    // --------------------------------------------------------- Save states
    fn snap(&mut self, s: &mut state::Snap) {
        let mut magic = *state::MAGIC;
        s.buf(&mut magic);
        let mut version = state::VERSION;
        s.u32(&mut version);
        if s.is_loading() && (magic != *state::MAGIC || !(state::MIN_VERSION..=state::VERSION).contains(&version)) {
            s.error.get_or_insert("not a compatible GBA save state".into());
            return;
        }
        self.cpu.snap(s);
        self.bus.snap(s);
        s.tag("END ");
    }

    pub fn save_state(&mut self) -> Vec<u8> {
        let mut s = state::Snap::saver();
        self.snap(&mut s);
        s.into_bytes()
    }

    pub fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let backup = self.save_state();
        let mut s = state::Snap::loader(data);
        self.snap(&mut s);
        if s.finished_cleanly() {
            return Ok(());
        }
        let err = s.error.clone().unwrap_or_else(|| "save state has trailing data".into());
        let mut b = state::Snap::loader(&backup);
        self.snap(&mut b);
        debug_assert!(b.finished_cleanly());
        Err(err)
    }
}
