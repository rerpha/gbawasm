//! Game Pak cartridge: ROM, backup memory (SRAM, Flash 64K/128K, EEPROM 512B/8K),
//! and GPIO peripherals (Seiko S-3511A RTC + solar sensor).

use crate::state::Snap;

pub const SRAM_SIZE: usize = 32 * 1024;
pub const FLASH_64K: usize = 64 * 1024;
pub const FLASH_128K: usize = 128 * 1024;
pub const EEPROM_512B: usize = 512;
pub const EEPROM_8K: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveType {
    None,
    Sram32K,
    Flash64K,
    Flash128K,
    EepromAuto,
    Eeprom512B,
    Eeprom8K,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlashState {
    Ready,
    Cmd1,
    Cmd2,
    Erase,
    Erase1,
    Erase2,
    WriteByte,
    BankSwitch,
}

/// Parsed GBA cartridge header (`0x08000000..0x080000BF`).
#[derive(Debug, Clone)]
pub struct RomHeader {
    pub title: String,
    pub game_code: [u8; 4],
    pub maker_code: [u8; 2],
    pub checksum_ok: bool,
}

pub fn parse_header(rom: &[u8]) -> RomHeader {
    if rom.len() < 0xC0 {
        return RomHeader { title: String::new(), game_code: [0; 4], maker_code: [0; 2], checksum_ok: false };
    }
    let title: String = rom[0xA0..0xAC]
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .filter(|b| b.is_ascii_graphic() || *b == b' ')
        .map(char::from)
        .collect::<String>()
        .trim()
        .to_string();
    let game_code = rom[0xAC..0xB0].try_into().unwrap();
    let maker_code = rom[0xB0..0xB2].try_into().unwrap();
    let sum = rom[0xA0..0xBD].iter().fold(0u8, |acc, &b| acc.wrapping_sub(b)).wrapping_sub(0x19);
    RomHeader { title, game_code, maker_code, checksum_ok: sum == rom[0xBD] }
}

/// Detect backup media by scanning for Nintendo SDK library tags in the ROM.
pub fn detect_save_type(rom: &[u8]) -> SaveType {
    const TAGS: &[(&[u8], SaveType)] = &[
        (b"FLASH1M_V", SaveType::Flash128K),
        (b"FLASH512_V", SaveType::Flash64K),
        (b"FLASH_V", SaveType::Flash64K),
        (b"EEPROM_V", SaveType::EepromAuto),
        (b"SRAM_F_V", SaveType::Sram32K),
        (b"SRAM_V", SaveType::Sram32K),
    ];
    let mut i = 0;
    while i + 12 <= rom.len() {
        let b = rom[i];
        if b == b'F' || b == b'E' || b == b'S' {
            for &(tag, kind) in TAGS {
                if rom[i..].starts_with(tag) {
                    return kind;
                }
            }
        }
        i += 4;
    }
    SaveType::None
}

// ------------------------------------------------------------------ GPIO: RTC + Solar
#[derive(Debug, Clone)]
pub struct RtcTime {
    pub year: u8,    // 0..=99
    pub month: u8,   // 1..=12
    pub day: u8,     // 1..=31
    pub weekday: u8, // 0..=6
    pub hour: u8,    // 0..=23
    pub minute: u8,  // 0..=59
    pub second: u8,  // 0..=59
}

impl Default for RtcTime {
    fn default() -> Self {
        RtcTime { year: 26, month: 6, day: 15, weekday: 1, hour: 12, minute: 0, second: 0 }
    }
}

fn to_bcd(v: u8) -> u8 {
    ((v / 10) << 4) | (v % 10)
}

#[derive(Debug, Clone)]
struct Gpio {
    data: u8,
    dir: u8,
    ctrl: u8,
    // RTC S-3511A serial state
    rtc_status: u8,
    rtc_sck_prev: bool,
    rtc_cs_prev: bool,
    rtc_shift: u8,
    rtc_bit: u8,
    rtc_cmd: Option<u8>,
    rtc_buf: [u8; 7],
    rtc_idx: usize,
    rtc_len: usize,
    rtc_sio_out: u8,
    // Solar sensor (Boktai)
    pub solar_lux: u8, // 0 (pitch dark) ..= 200 (bright sun)
    solar_counter: u8,
    solar_clk_prev: bool,
}

impl Default for Gpio {
    fn default() -> Self {
        Gpio {
            data: 0,
            dir: 0,
            ctrl: 0,
            rtc_status: 0x40, // 24-hour mode
            rtc_sck_prev: false,
            rtc_cs_prev: false,
            rtc_shift: 0,
            rtc_bit: 0,
            rtc_cmd: None,
            rtc_buf: [0; 7],
            rtc_idx: 0,
            rtc_len: 0,
            rtc_sio_out: 1,
            solar_lux: 120,
            solar_counter: 0,
            solar_clk_prev: false,
        }
    }
}

impl Gpio {
    fn readable(&self) -> bool {
        (self.ctrl & 1) != 0
    }

    fn read(&self, offset: u32, has_solar: bool) -> Option<u16> {
        if !self.readable() {
            return None;
        }
        Some(match offset {
            0xC4 => {
                let mut out = self.data & self.dir;
                if (self.dir & 2) == 0 {
                    out |= (self.rtc_sio_out & 1) << 1;
                }
                if has_solar && (self.dir & 8) == 0 {
                    let threshold = 250u8.saturating_sub(self.solar_lux);
                    if self.solar_counter >= threshold {
                        out |= 8;
                    }
                }
                out as u16
            }
            0xC6 => self.dir as u16,
            0xC8 => self.ctrl as u16,
            _ => return None,
        })
    }

    fn write(&mut self, offset: u32, val: u16, rtc: &RtcTime, has_solar: bool) {
        match offset {
            0xC4 => {
                self.data = (val as u8) & 0x0F;
                self.step_rtc(rtc);
                if has_solar {
                    self.step_solar();
                }
            }
            0xC6 => self.dir = (val as u8) & 0x0F,
            0xC8 => self.ctrl = (val as u8) & 0x01,
            _ => {}
        }
    }

    fn step_solar(&mut self) {
        let clk = (self.data & 1) != 0;
        let rst = (self.data & 2) != 0;
        if rst {
            self.solar_counter = 0;
        } else if !self.solar_clk_prev && clk {
            self.solar_counter = self.solar_counter.saturating_add(1);
        }
        self.solar_clk_prev = clk;
    }

    fn step_rtc(&mut self, rtc: &RtcTime) {
        let sck = (self.data & 1) != 0;
        let sio = (self.data >> 1) & 1;
        let cs = (self.data & 4) != 0;

        if !cs {
            self.rtc_cs_prev = false;
            self.rtc_sck_prev = sck;
            self.rtc_bit = 0;
            self.rtc_cmd = None;
            self.rtc_sio_out = 1;
            return;
        }
        if !self.rtc_cs_prev {
            self.rtc_cs_prev = true;
            self.rtc_bit = 0;
            self.rtc_shift = 0;
            self.rtc_cmd = None;
        }

        // Rising edge of SCK clocks data in or out
        if !self.rtc_sck_prev && sck {
            match self.rtc_cmd {
                None => {
                    self.rtc_shift = (self.rtc_shift >> 1) | (sio << 7);
                    self.rtc_bit += 1;
                    if self.rtc_bit == 8 {
                        self.rtc_bit = 0;
                        // S-3511A command may arrive MSB-first (0x6x) or LSB-first (bits reversed)
                        let cmd = if (self.rtc_shift & 0x0F) == 0x06 {
                            self.rtc_shift.reverse_bits()
                        } else {
                            self.rtc_shift
                        };
                        if (cmd & 0xF0) == 0x60 {
                            let reg = (cmd >> 1) & 7;
                            let is_read = (cmd & 1) != 0;
                            self.prepare_rtc_cmd(reg, is_read, rtc);
                            if self.rtc_len > 0 {
                                self.rtc_cmd = Some(cmd);
                                if is_read {
                                    self.rtc_sio_out = self.rtc_buf[0] & 1;
                                }
                            }
                        }
                    }
                }
                Some(cmd) => {
                    let is_read = (cmd & 1) != 0;
                    if is_read {
                        self.rtc_sio_out = (self.rtc_buf[self.rtc_idx] >> self.rtc_bit) & 1;
                        self.rtc_bit += 1;
                        if self.rtc_bit == 8 {
                            self.rtc_bit = 0;
                            self.rtc_idx += 1;
                            if self.rtc_idx >= self.rtc_len {
                                self.rtc_cmd = None;
                            }
                        }
                    } else {
                        self.rtc_shift = (self.rtc_shift >> 1) | (sio << 7);
                        self.rtc_bit += 1;
                        if self.rtc_bit == 8 {
                            self.rtc_bit = 0;
                            self.rtc_buf[self.rtc_idx] = self.rtc_shift;
                            self.rtc_idx += 1;
                            if self.rtc_idx >= self.rtc_len {
                                let reg = (cmd >> 1) & 7;
                                if reg == 1 {
                                    self.rtc_status = self.rtc_buf[0] & 0x6A;
                                }
                                self.rtc_cmd = None;
                            }
                        }
                    }
                }
            }
        } else if self.rtc_sck_prev && !sck {
            // Falling edge updates output bit ahead of master's rising-edge sample
            if let Some(cmd) = self.rtc_cmd {
                if (cmd & 1) != 0 && self.rtc_idx < self.rtc_len {
                    self.rtc_sio_out = (self.rtc_buf[self.rtc_idx] >> self.rtc_bit) & 1;
                }
            }
        }
        self.rtc_sck_prev = sck;
    }

    fn prepare_rtc_cmd(&mut self, reg: u8, is_read: bool, rtc: &RtcTime) {
        self.rtc_idx = 0;
        self.rtc_buf = [0; 7];
        match reg {
            0 => {
                self.rtc_status = 0;
                self.rtc_len = 0;
            }
            1 => {
                self.rtc_buf[0] = self.rtc_status;
                self.rtc_len = 1;
            }
            2 => {
                if is_read {
                    self.rtc_buf = [
                        to_bcd(rtc.year % 100),
                        to_bcd(rtc.month.clamp(1, 12)),
                        to_bcd(rtc.day.clamp(1, 31)),
                        rtc.weekday % 7,
                        to_bcd(rtc.hour % 24),
                        to_bcd(rtc.minute % 60),
                        to_bcd(rtc.second % 60),
                    ];
                }
                self.rtc_len = 7;
            }
            3 => {
                if is_read {
                    self.rtc_buf[0] = to_bcd(rtc.hour % 24);
                    self.rtc_buf[1] = to_bcd(rtc.minute % 60);
                    self.rtc_buf[2] = to_bcd(rtc.second % 60);
                }
                self.rtc_len = 3;
            }
            _ => self.rtc_len = 0,
        }
    }

    fn snap(&mut self, s: &mut Snap) {
        s.u8(&mut self.data);
        s.u8(&mut self.dir);
        s.u8(&mut self.ctrl);
        s.u8(&mut self.rtc_status);
        s.bool(&mut self.rtc_sck_prev);
        s.bool(&mut self.rtc_cs_prev);
        s.u8(&mut self.rtc_shift);
        s.u8(&mut self.rtc_bit);
        let mut cmd = self.rtc_cmd.unwrap_or(0xFF);
        s.u8(&mut cmd);
        self.rtc_cmd = (cmd != 0xFF).then_some(cmd);
        s.arr_u8(&mut self.rtc_buf);
        s.usize(&mut self.rtc_idx);
        s.usize(&mut self.rtc_len);
        s.u8(&mut self.rtc_sio_out);
        s.u8(&mut self.solar_lux);
        s.u8(&mut self.solar_counter);
        s.bool(&mut self.solar_clk_prev);
    }
}

// ------------------------------------------------------------------ Cart
#[derive(Debug, Clone)]
pub struct Cart {
    pub rom: Vec<u8>,
    pub header: RomHeader,
    pub save_type: SaveType,
    pub save: Vec<u8>,
    pub dirty: bool,
    pub rtc: RtcTime,
    has_solar: bool,
    gpio: Gpio,
    // Flash state
    flash_state: FlashState,
    flash_id_mode: bool,
    flash_bank: usize,
    // EEPROM bitstream state
    eeprom_bits: Vec<u8>,
    eeprom_read_addr: usize,
    eeprom_read_pos: usize,
}

impl Default for Cart {
    fn default() -> Self {
        Self::new()
    }
}

impl Cart {
    pub fn new() -> Self {
        Cart {
            rom: vec![],
            header: parse_header(&[]),
            save_type: SaveType::None,
            save: vec![],
            dirty: false,
            rtc: RtcTime::default(),
            has_solar: false,
            gpio: Gpio::default(),
            flash_state: FlashState::Ready,
            flash_id_mode: false,
            flash_bank: 0,
            eeprom_bits: Vec::with_capacity(88),
            eeprom_read_addr: 0,
            eeprom_read_pos: 68,
        }
    }

    pub fn load_rom(&mut self, data: &[u8]) {
        self.rom = data.to_vec();
        self.header = parse_header(&self.rom);
        self.save_type = detect_save_type(&self.rom);
        self.has_solar = matches!(&self.header.game_code[..3], b"U3I" | b"U32" | b"U33");
        self.init_save_buffer();
        self.flash_state = FlashState::Ready;
        self.flash_id_mode = false;
        self.flash_bank = 0;
        self.eeprom_bits.clear();
        self.eeprom_read_pos = 68;
        self.dirty = false;
    }

    fn init_save_buffer(&mut self) {
        let size = match self.save_type {
            SaveType::None => 0,
            SaveType::Sram32K => SRAM_SIZE,
            SaveType::Flash64K => FLASH_64K,
            SaveType::Flash128K => FLASH_128K,
            SaveType::EepromAuto | SaveType::Eeprom8K => EEPROM_8K,
            SaveType::Eeprom512B => EEPROM_512B,
        };
        self.save = vec![0xFF; size];
    }

    pub fn load_save(&mut self, data: &[u8]) -> Result<(), String> {
        match data.len() {
            EEPROM_512B => {
                self.save_type = SaveType::Eeprom512B;
                self.save = data.to_vec();
            }
            EEPROM_8K => {
                self.save_type = SaveType::Eeprom8K;
                self.save = data.to_vec();
            }
            SRAM_SIZE => {
                self.save_type = SaveType::Sram32K;
                self.save = data.to_vec();
            }
            FLASH_64K => {
                self.save_type = SaveType::Flash64K;
                self.save = data.to_vec();
            }
            FLASH_128K => {
                self.save_type = SaveType::Flash128K;
                self.save = data.to_vec();
            }
            n => return Err(format!("unrecognised .sav size ({} bytes)", n)),
        }
        self.dirty = false;
        Ok(())
    }

    pub fn save_bytes(&self) -> Option<&[u8]> {
        match self.save_type {
            SaveType::None => None,
            SaveType::Eeprom512B => Some(&self.save[..EEPROM_512B.min(self.save.len())]),
            _ if !self.save.is_empty() => Some(&self.save),
            _ => None,
        }
    }

    pub fn set_solar_lux(&mut self, lux: u8) {
        self.gpio.solar_lux = lux;
        self.has_solar = true;
    }

    #[inline]
    pub fn is_eeprom_addr(&self, addr: u32) -> bool {
        if !matches!(self.save_type, SaveType::None | SaveType::EepromAuto | SaveType::Eeprom512B | SaveType::Eeprom8K) {
            return false;
        }
        let hi = addr & 0x0FFF_FFFF;
        if self.rom.len() > 16 * 1024 * 1024 {
            hi >= 0x0DFF_FF00
        } else {
            hi >= 0x0D00_0000
        }
    }

    #[inline]
    pub fn read_rom16(&self, addr: u32) -> u16 {
        let off = (addr & 0x01FF_FFFE) as usize;
        if (0xC4..=0xC8).contains(&off) && (addr & 0x0EFF_0000) == 0x0800_0000 {
            if let Some(v) = self.gpio.read(off as u32, self.has_solar) {
                return v;
            }
        }
        if off + 1 < self.rom.len() {
            u16::from_le_bytes([self.rom[off], self.rom[off + 1]])
        } else if off < self.rom.len() {
            self.rom[off] as u16
        } else {
            // Unpopulated Game Pak bus returns incrementing address halfword
            ((addr >> 1) & 0xFFFF) as u16
        }
    }

    pub fn write_rom16(&mut self, addr: u32, val: u16) {
        let off = (addr & 0x01FF_FFFE) as usize;
        if (0xC4..=0xC8).contains(&off) {
            self.gpio.write(off as u32, val, &self.rtc, self.has_solar);
        }
    }

    // --------------------------------------------------------- EEPROM
    pub fn eeprom_read_bit(&mut self) -> u16 {
        if self.eeprom_read_pos < 68 {
            let p = self.eeprom_read_pos;
            self.eeprom_read_pos += 1;
            if p < 4 {
                1
            } else {
                let bit_idx = 63 - (p - 4);
                let byte_off = self.eeprom_read_addr * 8 + (7 - bit_idx / 8);
                let byte = self.save.get(byte_off).copied().unwrap_or(0xFF);
                ((byte >> (bit_idx % 8)) & 1) as u16
            }
        } else {
            1 // Ready
        }
    }

    pub fn eeprom_dma_write(&mut self, bits: &[u8]) {
        if self.save_type == SaveType::None {
            self.save_type = SaveType::EepromAuto;
            self.save = vec![0xFF; EEPROM_8K];
        }
        if bits.len() < 8 || bits[0] != 1 {
            return;
        }
        let is_write = bits[1] == 0;
        if self.save_type == SaveType::EepromAuto {
            self.save_type = match (is_write, bits.len()) {
                (true, 72..=73) | (false, 8..=9) => SaveType::Eeprom512B,
                _ => SaveType::Eeprom8K,
            };
        }
        let addr_bits = if self.save_type == SaveType::Eeprom512B { 6 } else { 14 };
        if bits.len() < 2 + addr_bits {
            return;
        }
        let mut addr = 0usize;
        for &b in &bits[2..2 + addr_bits] {
            addr = (addr << 1) | (b as usize & 1);
        }
        let max_blocks = if self.save_type == SaveType::Eeprom512B { 64 } else { 1024 };
        addr &= max_blocks - 1;

        if is_write {
            let dstart = 2 + addr_bits;
            if bits.len() >= dstart + 64 {
                for byte_idx in 0..8 {
                    let mut v = 0u8;
                    for bit in 0..8 {
                        v = (v << 1) | (bits[dstart + byte_idx * 8 + bit] & 1);
                    }
                    self.save[addr * 8 + (7 - byte_idx)] = v;
                }
                self.dirty = true;
            }
        } else {
            self.eeprom_read_addr = addr;
            self.eeprom_read_pos = 0;
        }
    }

    pub fn eeprom_push_bit(&mut self, bit: u8, remaining_after: u32) {
        self.eeprom_bits.push(bit & 1);
        if remaining_after == 0 {
            let bits = std::mem::take(&mut self.eeprom_bits);
            self.eeprom_dma_write(&bits);
        }
    }

    // --------------------------------------------------------- SRAM / Flash
    pub fn read_backup8(&self, addr: u32) -> u8 {
        let off = (addr & 0xFFFF) as usize;
        match self.save_type {
            SaveType::Sram32K => self.save[off & (SRAM_SIZE - 1)],
            SaveType::Flash64K | SaveType::Flash128K => {
                if self.flash_id_mode && off < 2 {
                    let (mfg, dev) = if self.save_type == SaveType::Flash128K {
                        (0x62, 0x13) // Sanyo LE26FV10N1TS
                    } else {
                        (0x32, 0x1B) // Panasonic MN63F805MNP
                    };
                    if off == 0 { mfg } else { dev }
                } else {
                    let idx = self.flash_bank * FLASH_64K + off;
                    self.save.get(idx).copied().unwrap_or(0xFF)
                }
            }
            _ => 0xFF,
        }
    }

    pub fn write_backup8(&mut self, addr: u32, val: u8) {
        let off = (addr & 0xFFFF) as usize;
        if self.save_type == SaveType::None {
            if off == 0x5555 && val == 0xAA {
                self.save_type = SaveType::Flash128K;
                self.save = vec![0xFF; FLASH_128K];
            } else {
                self.save_type = SaveType::Sram32K;
                self.save = vec![0xFF; SRAM_SIZE];
            }
        }
        match self.save_type {
            SaveType::Sram32K => {
                let idx = off & (SRAM_SIZE - 1);
                if self.save[idx] != val {
                    self.save[idx] = val;
                    self.dirty = true;
                }
            }
            SaveType::Flash64K | SaveType::Flash128K => self.write_flash(off, val),
            _ => {}
        }
    }

    fn write_flash(&mut self, off: usize, val: u8) {
        match self.flash_state {
            FlashState::Ready => {
                if off == 0x5555 && val == 0xAA {
                    self.flash_state = FlashState::Cmd1;
                } else if val == 0xF0 {
                    self.flash_id_mode = false;
                }
            }
            FlashState::Cmd1 => {
                self.flash_state = if off == 0x2AAA && val == 0x55 { FlashState::Cmd2 } else { FlashState::Ready };
            }
            FlashState::Cmd2 => {
                self.flash_state = FlashState::Ready;
                if off == 0x5555 {
                    match val {
                        0x90 => self.flash_id_mode = true,
                        0xF0 => self.flash_id_mode = false,
                        0x80 => self.flash_state = FlashState::Erase,
                        0xA0 => self.flash_state = FlashState::WriteByte,
                        0xB0 if self.save_type == SaveType::Flash128K => self.flash_state = FlashState::BankSwitch,
                        _ => {}
                    }
                }
            }
            FlashState::Erase => {
                self.flash_state = if off == 0x5555 && val == 0xAA { FlashState::Erase1 } else { FlashState::Ready };
            }
            FlashState::Erase1 => {
                self.flash_state = if off == 0x2AAA && val == 0x55 { FlashState::Erase2 } else { FlashState::Ready };
            }
            FlashState::Erase2 => {
                if off == 0x5555 && val == 0x10 {
                    self.save.fill(0xFF);
                    self.dirty = true;
                } else if val == 0x30 {
                    let base = self.flash_bank * FLASH_64K + (off & 0xF000);
                    if base + 0x1000 <= self.save.len() {
                        self.save[base..base + 0x1000].fill(0xFF);
                        self.dirty = true;
                    }
                }
                self.flash_state = FlashState::Ready;
            }
            FlashState::WriteByte => {
                let idx = self.flash_bank * FLASH_64K + off;
                if idx < self.save.len() {
                    self.save[idx] &= val;
                    self.dirty = true;
                }
                self.flash_state = FlashState::Ready;
            }
            FlashState::BankSwitch => {
                if off == 0 {
                    self.flash_bank = (val & 1) as usize;
                }
                self.flash_state = FlashState::Ready;
            }
        }
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("CART");
        let mut st = match self.save_type {
            SaveType::None => 0u8,
            SaveType::Sram32K => 1,
            SaveType::Flash64K => 2,
            SaveType::Flash128K => 3,
            SaveType::EepromAuto => 4,
            SaveType::Eeprom512B => 5,
            SaveType::Eeprom8K => 6,
        };
        s.u8(&mut st);
        if s.is_loading() {
            self.save_type = match st {
                1 => SaveType::Sram32K,
                2 => SaveType::Flash64K,
                3 => SaveType::Flash128K,
                4 => SaveType::EepromAuto,
                5 => SaveType::Eeprom512B,
                6 => SaveType::Eeprom8K,
                _ => SaveType::None,
            };
        }
        s.vec_u8(&mut self.save);
        let mut fs = self.flash_state as u8;
        s.u8(&mut fs);
        if s.is_loading() {
            self.flash_state = match fs {
                1 => FlashState::Cmd1,
                2 => FlashState::Cmd2,
                3 => FlashState::Erase,
                4 => FlashState::Erase1,
                5 => FlashState::Erase2,
                6 => FlashState::WriteByte,
                7 => FlashState::BankSwitch,
                _ => FlashState::Ready,
            };
        }
        s.bool(&mut self.flash_id_mode);
        s.usize(&mut self.flash_bank);
        if s.is_loading() {
            self.flash_bank &= 1;
        }
        s.vec_u8(&mut self.eeprom_bits);
        s.usize(&mut self.eeprom_read_addr);
        s.usize(&mut self.eeprom_read_pos);
        if s.is_loading() {
            let max_blocks = (self.save.len() / 8).max(1);
            self.eeprom_read_addr %= max_blocks;
        }
        self.gpio.snap(s);
    }
}
