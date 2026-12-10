//! Platform-independent frontend logic (unit-tested natively).

use gbawasm_core::bios::BIOS_SIZE;
use gbawasm_core::cart::{parse_header, EEPROM_512B, EEPROM_8K, FLASH_128K, FLASH_64K, SRAM_SIZE};
use gbawasm_core::keypad::buttons::*;
use gbawasm_core::state::MAGIC as STATE_MAGIC;

// ------------------------------------------------------------------ base64
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for q in bytes.chunks(4) {
        let pad = q.iter().rev().take_while(|&&c| c == b'=').count();
        let mut n = 0u32;
        for &c in &q[..4 - pad] {
            n = (n << 6) | val(c)?;
        }
        n <<= 6 * pad as u32;
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

// ------------------------------------------------------------------ input
pub const BUTTONS: [(u16, &str); 10] = [
    (UP, "Up"),
    (DOWN, "Down"),
    (LEFT, "Left"),
    (RIGHT, "Right"),
    (A, "A"),
    (B, "B"),
    (L, "L"),
    (R, "R"),
    (START, "Start"),
    (SELECT, "Select"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct KeyMap {
    pub binds: Vec<(u16, String)>,
}

impl Default for KeyMap {
    fn default() -> Self {
        let d = [
            (UP, "ArrowUp"),
            (DOWN, "ArrowDown"),
            (LEFT, "ArrowLeft"),
            (RIGHT, "ArrowRight"),
            (A, "KeyX"),
            (B, "KeyZ"),
            (L, "KeyA"),
            (R, "KeyS"),
            (START, "Enter"),
            (SELECT, "ShiftRight"),
        ];
        KeyMap { binds: d.iter().map(|(b, k)| (*b, k.to_string())).collect() }
    }
}

impl KeyMap {
    pub fn button_for(&self, code: &str) -> Option<u16> {
        self.binds.iter().find(|(_, k)| k == code).map(|(b, _)| *b)
    }

    pub fn key_for(&self, button: u16) -> &str {
        self.binds.iter().find(|(b, _)| *b == button).map(|(_, k)| k.as_str()).unwrap_or("")
    }

    pub fn bind(&mut self, button: u16, code: &str) {
        for (b, k) in self.binds.iter_mut() {
            if k == code && *b != button {
                k.clear();
            }
        }
        match self.binds.iter_mut().find(|(b, _)| *b == button) {
            Some((_, k)) => *k = code.to_string(),
            None => self.binds.push((button, code.to_string())),
        }
    }

    pub fn serialize(&self) -> String {
        self.binds.iter().map(|(b, k)| format!("{}={}", b, k)).collect::<Vec<_>>().join(";")
    }

    pub fn parse(s: &str) -> KeyMap {
        let mut m = KeyMap::default();
        for part in s.split(';') {
            if let Some((b, k)) = part.split_once('=') {
                if let Ok(b) = b.parse::<u16>() {
                    if BUTTONS.iter().any(|(x, _)| *x == b) {
                        m.bind(b, k);
                    }
                }
            }
        }
        m
    }
}

pub fn key_label(code: &str) -> String {
    if code.is_empty() {
        return "\u{2014}".into();
    }
    let s = code.strip_prefix("Key").or_else(|| code.strip_prefix("Digit")).unwrap_or(code);
    match s {
        "ArrowUp" => "\u{2191}".into(),
        "ArrowDown" => "\u{2193}".into(),
        "ArrowLeft" => "\u{2190}".into(),
        "ArrowRight" => "\u{2192}".into(),
        "ShiftRight" => "Right Shift".into(),
        "ShiftLeft" => "Left Shift".into(),
        other => other.to_string(),
    }
}

/// W3C standard gamepad mapping -> GBA button.
pub fn gamepad_button(index: usize) -> Option<u16> {
    Some(match index {
        0 | 2 => B,
        1 | 3 => A,
        4 | 6 => L,
        5 | 7 => R,
        8 => SELECT,
        9 => START,
        12 => UP,
        13 => DOWN,
        14 => LEFT,
        15 => RIGHT,
        _ => return None,
    })
}

pub fn stick_to_dpad(x: f64, y: f64) -> u16 {
    const DZ: f64 = 0.45;
    let mut b = 0;
    if x < -DZ {
        b |= LEFT;
    }
    if x > DZ {
        b |= RIGHT;
    }
    if y < -DZ {
        b |= UP;
    }
    if y > DZ {
        b |= DOWN;
    }
    b
}

// ------------------------------------------------------------------ files & saves
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Bios,
    Save,
    State,
    Game,
}

pub fn ext(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

pub fn stem(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| file.to_string())
}

pub fn classify(name: &str, data: &[u8]) -> Kind {
    if data.starts_with(STATE_MAGIC) || ext(name) == "gbastate" {
        return Kind::State;
    }
    let e = ext(name);
    match e.as_str() {
        "sav" | "srm" => Kind::Save,
        "gba" | "agb" | "mb" => Kind::Game,
        _ if data.len() == BIOS_SIZE && (e == "bin" || name.to_ascii_lowercase().contains("bios")) => Kind::Bios,
        _ => Kind::Game,
    }
}

/// Validate (and strip any 16-byte mGBA RTC trailer from) a cartridge `.sav` file.
pub fn import_save(data: &[u8]) -> Result<Vec<u8>, String> {
    const VALID: [usize; 5] = [EEPROM_512B, EEPROM_8K, SRAM_SIZE, FLASH_64K, FLASH_128K];
    if VALID.contains(&data.len()) {
        return Ok(data.to_vec());
    }
    // mGBA appends a 16-byte RTC footer to Flash/SRAM saves on RTC cartridges
    if data.len() > 16 && VALID.contains(&(data.len() - 16)) {
        return Ok(data[..data.len() - 16].to_vec());
    }
    Err(format!("invalid .sav size ({} bytes; expected 512 B, 8 KB, 32 KB, 64 KB or 128 KB)", data.len()))
}

/// Stable IndexedDB key for a ROM's `.sav` data (uses header code + FNV-1a hash).
pub fn save_key_for_rom(rom: &[u8]) -> String {
    let h = parse_header(rom);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in rom.iter().take(65536) {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let code: String = h.game_code.iter().map(|&b| if b.is_ascii_alphanumeric() { b as char } else { '_' }).collect();
    format!("sav/{}-{:012x}", code, hash & 0xFFFF_FFFF_FFFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        for n in [0, 1, 2, 3, 4, 31, 512] {
            let v: Vec<u8> = (0..n).map(|i| (i * 29 + 7) as u8).collect();
            assert_eq!(b64_decode(&b64_encode(&v)).unwrap(), v);
        }
        assert!(b64_decode("bad").is_none());
    }

    #[test]
    fn keymap_rebind_and_serialize() {
        let mut m = KeyMap::default();
        assert_eq!(m.button_for("KeyX"), Some(A));
        assert_eq!(m.button_for("KeyZ"), Some(B));
        m.bind(A, "KeyK");
        assert_eq!(m.button_for("KeyK"), Some(A));
        m.bind(B, "KeyK");
        assert_eq!(m.key_for(A), "");
        assert_eq!(KeyMap::parse(&m.serialize()), m);
    }

    #[test]
    fn classify_and_import_saves() {
        assert_eq!(classify("gba_bios.bin", &vec![0; BIOS_SIZE]), Kind::Bios);
        assert_eq!(classify("Pokemon.gba", &vec![0; BIOS_SIZE]), Kind::Game, ".gba wins over 16 KB size");
        assert_eq!(classify("Pokemon.sav", &vec![0; SRAM_SIZE]), Kind::Save);
        let mut st = STATE_MAGIC.to_vec();
        st.extend_from_slice(&[0; 32]);
        assert_eq!(classify("slot1.bin", &st), Kind::State);

        assert_eq!(import_save(&vec![0xAA; SRAM_SIZE]).unwrap().len(), SRAM_SIZE);
        assert_eq!(import_save(&vec![0xBB; FLASH_128K + 16]).unwrap().len(), FLASH_128K, "mGBA 16B RTC trailer stripped");
        assert!(import_save(&[0; 123]).is_err());
    }

    #[test]
    fn gamepad_and_stick_mapping() {
        assert_eq!(gamepad_button(0), Some(B));
        assert_eq!(gamepad_button(1), Some(A));
        assert_eq!(gamepad_button(4), Some(L));
        assert_eq!(gamepad_button(9), Some(START));
        assert_eq!(stick_to_dpad(-0.8, 0.8), LEFT | DOWN);
        assert_eq!(stick_to_dpad(0.2, -0.2), 0);
    }
}
