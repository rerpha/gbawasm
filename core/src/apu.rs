//! GBA Audio Processing Unit: DirectSound DMA FIFOs A/B + 4 Game Boy PSG channels.

use crate::dma::Dma;
use crate::state::Snap;

pub const CPU_HZ: u64 = 16_777_216;
pub const SAMPLE_RATE: u64 = 44_100;
const FRAME_SEQ_PERIOD: u32 = 32_768; // 16.777216 MHz / 512 Hz

const DUTY_TABLE: [[u8; 8]; 4] = [
    [0, 0, 0, 0, 0, 0, 0, 1], // 12.5%
    [1, 0, 0, 0, 0, 0, 0, 1], // 25%
    [1, 0, 0, 0, 0, 1, 1, 1], // 50%
    [0, 1, 1, 1, 1, 1, 1, 0], // 75%
];

#[derive(Debug, Default, Clone)]
pub struct Fifo {
    buf: [i8; 32],
    head: usize,
    len: usize,
    pub latch: i8,
}

impl Fifo {
    pub fn reset(&mut self) {
        self.head = 0;
        self.len = 0;
        self.latch = 0;
    }

    pub fn push_byte(&mut self, b: i8) {
        if self.len < 32 {
            let idx = (self.head + self.len) & 31;
            self.buf[idx] = b;
            self.len += 1;
        }
    }

    pub fn push_word(&mut self, w: u32) {
        let b = w.to_le_bytes();
        for x in b {
            self.push_byte(x as i8);
        }
    }

    pub fn pop(&mut self) -> i8 {
        if self.len > 0 {
            let v = self.buf[self.head];
            self.head = (self.head + 1) & 31;
            self.len -= 1;
            self.latch = v;
        } else {
            self.latch = 0;
        }
        self.latch
    }

    fn snap(&mut self, s: &mut Snap) {
        s.arr_i8(&mut self.buf);
        s.usize(&mut self.head);
        s.usize(&mut self.len);
        s.i8(&mut self.latch);
        if s.is_loading() {
            self.head &= 31;
            self.len = self.len.min(32);
        }
    }
}

#[derive(Debug, Default, Clone)]
struct PulseChan {
    enabled: bool,
    dac_on: bool,
    // Sweep (ch1 only)
    sweep_reg: u16,
    sweep_timer: u8,
    sweep_enabled: bool,
    shadow_freq: u16,
    // Duty / length / envelope
    duty_len: u16,
    freq_ctrl: u16,
    freq: u16,
    timer: i32,
    phase: u8,
    length: u16,
    vol: u8,
    env_timer: u8,
}

impl PulseChan {
    fn trigger(&mut self, has_sweep: bool) {
        self.enabled = self.dac_on;
        if self.length == 0 {
            self.length = 64;
        }
        self.freq = self.freq_ctrl & 0x7FF;
        self.timer = (2048 - self.freq as i32) * 16;
        self.vol = ((self.duty_len >> 12) & 0xF) as u8;
        self.env_timer = ((self.duty_len >> 8) & 7) as u8;
        if has_sweep {
            self.shadow_freq = self.freq;
            let period = ((self.sweep_reg >> 4) & 7) as u8;
            let shift = (self.sweep_reg & 7) as u8;
            self.sweep_timer = if period == 0 { 8 } else { period };
            self.sweep_enabled = period != 0 || shift != 0;
            if shift != 0 && self.calc_sweep() > 2047 {
                self.enabled = false;
            }
        }
    }

    fn calc_sweep(&self) -> u16 {
        let shift = self.sweep_reg & 7;
        let delta = self.shadow_freq >> shift;
        if (self.sweep_reg & 8) != 0 {
            self.shadow_freq.saturating_sub(delta)
        } else {
            self.shadow_freq.saturating_add(delta)
        }
    }

    fn clock_sweep(&mut self) {
        if self.sweep_timer > 0 {
            self.sweep_timer -= 1;
        }
        if self.sweep_timer == 0 {
            let period = ((self.sweep_reg >> 4) & 7) as u8;
            self.sweep_timer = if period == 0 { 8 } else { period };
            if self.sweep_enabled && period > 0 {
                let next = self.calc_sweep();
                if next <= 2047 && (self.sweep_reg & 7) != 0 {
                    self.freq = next;
                    self.shadow_freq = next;
                    if self.calc_sweep() > 2047 {
                        self.enabled = false;
                    }
                } else if next > 2047 {
                    self.enabled = false;
                }
            }
        }
    }

    fn clock_length(&mut self) {
        if (self.freq_ctrl & (1 << 14)) != 0 && self.length > 0 {
            self.length -= 1;
            if self.length == 0 {
                self.enabled = false;
            }
        }
    }

    fn clock_env(&mut self) {
        let period = ((self.duty_len >> 8) & 7) as u8;
        if period == 0 {
            return;
        }
        if self.env_timer > 0 {
            self.env_timer -= 1;
        }
        if self.env_timer == 0 {
            self.env_timer = period;
            if (self.duty_len & (1 << 11)) != 0 {
                if self.vol < 15 {
                    self.vol += 1;
                }
            } else if self.vol > 0 {
                self.vol -= 1;
            }
        }
    }

    fn step(&mut self, cycles: i32) {
        if !self.enabled {
            return;
        }
        self.timer -= cycles;
        let period = ((2048 - self.freq as i32) * 16).max(16);
        while self.timer <= 0 {
            self.timer += period;
            self.phase = (self.phase + 1) & 7;
        }
    }

    fn sample(&self) -> i16 {
        if !self.enabled || !self.dac_on {
            return 0;
        }
        let duty = ((self.duty_len >> 6) & 3) as usize;
        let bit = DUTY_TABLE[duty][self.phase as usize];
        if bit != 0 { self.vol as i16 } else { -(self.vol as i16) }
    }

    fn snap(&mut self, s: &mut Snap) {
        s.bool(&mut self.enabled);
        s.bool(&mut self.dac_on);
        s.u16(&mut self.sweep_reg);
        s.u8(&mut self.sweep_timer);
        s.bool(&mut self.sweep_enabled);
        s.u16(&mut self.shadow_freq);
        s.u16(&mut self.duty_len);
        s.u16(&mut self.freq_ctrl);
        s.u16(&mut self.freq);
        s.i32(&mut self.timer);
        s.u8(&mut self.phase);
        s.u16(&mut self.length);
        s.u8(&mut self.vol);
        s.u8(&mut self.env_timer);
    }
}

#[derive(Debug, Default, Clone)]
struct WaveChan {
    enabled: bool,
    cnt_l: u16,
    cnt_h: u16,
    cnt_x: u16,
    ram: [[u8; 16]; 2],
    timer: i32,
    pos: u8,
    cur_bank: usize,
    length: u16,
}

impl WaveChan {
    fn dac_on(&self) -> bool {
        (self.cnt_l & 0x80) != 0
    }

    fn trigger(&mut self) {
        self.enabled = self.dac_on();
        if self.length == 0 {
            self.length = 256;
        }
        let freq = (self.cnt_x & 0x7FF) as i32;
        self.timer = (2048 - freq) * 8;
        self.pos = 0;
        self.cur_bank = ((self.cnt_l >> 6) & 1) as usize;
    }

    fn clock_length(&mut self) {
        if (self.cnt_x & (1 << 14)) != 0 && self.length > 0 {
            self.length -= 1;
            if self.length == 0 {
                self.enabled = false;
            }
        }
    }

    fn step(&mut self, cycles: i32) {
        if !self.enabled {
            return;
        }
        self.timer -= cycles;
        let freq = (self.cnt_x & 0x7FF) as i32;
        let period = ((2048 - freq) * 8).max(8);
        while self.timer <= 0 {
            self.timer += period;
            self.pos = (self.pos + 1) & 31;
            if self.pos == 0 && (self.cnt_l & (1 << 5)) != 0 {
                self.cur_bank ^= 1;
            }
        }
    }

    fn sample(&self) -> i16 {
        if !self.enabled || !self.dac_on() {
            return 0;
        }
        let b = self.ram[self.cur_bank & 1][(self.pos as usize / 2) & 15];
        let raw = if (self.pos & 1) == 0 { b >> 4 } else { b & 0xF } as i16;
        let centered = raw - 8;
        if (self.cnt_h & (1 << 15)) != 0 {
            (centered * 3) >> 2 // 75%
        } else {
            match (self.cnt_h >> 13) & 3 {
                1 => centered,
                2 => centered >> 1,
                3 => centered >> 2,
                _ => 0,
            }
        }
    }

    fn snap(&mut self, s: &mut Snap) {
        s.bool(&mut self.enabled);
        s.u16(&mut self.cnt_l);
        s.u16(&mut self.cnt_h);
        s.u16(&mut self.cnt_x);
        s.arr_u8(&mut self.ram[0]);
        s.arr_u8(&mut self.ram[1]);
        s.i32(&mut self.timer);
        s.u8(&mut self.pos);
        s.usize(&mut self.cur_bank);
        s.u16(&mut self.length);
        if s.is_loading() {
            self.cur_bank &= 1;
            self.pos &= 31;
        }
    }
}

#[derive(Debug, Clone)]
struct NoiseChan {
    enabled: bool,
    dac_on: bool,
    cnt_l: u16,
    cnt_h: u16,
    timer: i32,
    lfsr: u16,
    length: u16,
    vol: u8,
    env_timer: u8,
}

impl Default for NoiseChan {
    fn default() -> Self {
        NoiseChan {
            enabled: false,
            dac_on: false,
            cnt_l: 0,
            cnt_h: 0,
            timer: 0,
            lfsr: 0x7FFF,
            length: 0,
            vol: 0,
            env_timer: 0,
        }
    }
}

impl NoiseChan {
    fn period(&self) -> i32 {
        const DIVS: [i32; 8] = [8, 16, 32, 48, 64, 80, 96, 112];
        let r = (self.cnt_h & 7) as usize;
        let shift = ((self.cnt_h >> 4) & 0xF) as u32;
        (DIVS[r] * 4) << shift.min(14)
    }

    fn trigger(&mut self) {
        self.enabled = self.dac_on;
        if self.length == 0 {
            self.length = 64;
        }
        self.lfsr = 0x7FFF;
        self.timer = self.period();
        self.vol = ((self.cnt_l >> 12) & 0xF) as u8;
        self.env_timer = ((self.cnt_l >> 8) & 7) as u8;
    }

    fn clock_length(&mut self) {
        if (self.cnt_h & (1 << 14)) != 0 && self.length > 0 {
            self.length -= 1;
            if self.length == 0 {
                self.enabled = false;
            }
        }
    }

    fn clock_env(&mut self) {
        let period = ((self.cnt_l >> 8) & 7) as u8;
        if period == 0 {
            return;
        }
        if self.env_timer > 0 {
            self.env_timer -= 1;
        }
        if self.env_timer == 0 {
            self.env_timer = period;
            if (self.cnt_l & (1 << 11)) != 0 {
                if self.vol < 15 {
                    self.vol += 1;
                }
            } else if self.vol > 0 {
                self.vol -= 1;
            }
        }
    }

    fn step(&mut self, cycles: i32) {
        if !self.enabled {
            return;
        }
        self.timer -= cycles;
        let period = self.period().max(16);
        while self.timer <= 0 {
            self.timer += period;
            let bit = (self.lfsr ^ (self.lfsr >> 1)) & 1;
            self.lfsr = (self.lfsr >> 1) | (bit << 14);
            if (self.cnt_h & 8) != 0 {
                self.lfsr = (self.lfsr & !(1 << 6)) | (bit << 6);
            }
        }
    }

    fn sample(&self) -> i16 {
        if !self.enabled || !self.dac_on {
            return 0;
        }
        if (self.lfsr & 1) == 0 { self.vol as i16 } else { -(self.vol as i16) }
    }

    fn snap(&mut self, s: &mut Snap) {
        s.bool(&mut self.enabled);
        s.bool(&mut self.dac_on);
        s.u16(&mut self.cnt_l);
        s.u16(&mut self.cnt_h);
        s.i32(&mut self.timer);
        s.u16(&mut self.lfsr);
        s.u16(&mut self.length);
        s.u8(&mut self.vol);
        s.u8(&mut self.env_timer);
    }
}

// ------------------------------------------------------------------ APU
#[derive(Debug, Clone)]
pub struct Apu {
    pub soundcnt_l: u16,
    pub soundcnt_h: u16,
    pub soundcnt_x: u16,
    pub soundbias: u16,

    pub fifo_a: Fifo,
    pub fifo_b: Fifo,
    ch1: PulseChan,
    ch2: PulseChan,
    ch3: WaveChan,
    ch4: NoiseChan,

    frame_seq_cycles: u32,
    frame_seq_step: u8,
    sample_acc: u64,
    pub output: Vec<i16>,
}

impl Default for Apu {
    fn default() -> Self {
        Self::new()
    }
}

impl Apu {
    pub fn new() -> Self {
        Apu {
            soundcnt_l: 0,
            soundcnt_h: 0,
            soundcnt_x: 0,
            soundbias: 0x0200,
            fifo_a: Fifo::default(),
            fifo_b: Fifo::default(),
            ch1: PulseChan::default(),
            ch2: PulseChan::default(),
            ch3: WaveChan::default(),
            ch4: NoiseChan::default(),
            frame_seq_cycles: 0,
            frame_seq_step: 0,
            sample_acc: 0,
            output: Vec::with_capacity(2048),
        }
    }

    #[inline]
    pub fn master_enabled(&self) -> bool {
        (self.soundcnt_x & 0x80) != 0
    }

    pub fn read16(&self, off: u32) -> u16 {
        match off {
            0x060 => self.ch1.sweep_reg & 0x007F,
            0x062 => self.ch1.duty_len & 0xFFC0,
            0x064 => self.ch1.freq_ctrl & 0x4000,
            0x068 => self.ch2.duty_len & 0xFFC0,
            0x06C => self.ch2.freq_ctrl & 0x4000,
            0x070 => self.ch3.cnt_l & 0x00E0,
            0x072 => self.ch3.cnt_h & 0xE000,
            0x074 => self.ch3.cnt_x & 0x4000,
            0x078 => self.ch4.cnt_l & 0xFF00,
            0x07C => self.ch4.cnt_h & 0x40FF,
            0x080 => self.soundcnt_l & 0xFF77,
            0x082 => self.soundcnt_h & 0x770F,
            0x084 => {
                let mut st = self.soundcnt_x & 0x0080;
                if self.ch1.enabled {
                    st |= 1;
                }
                if self.ch2.enabled {
                    st |= 2;
                }
                if self.ch3.enabled {
                    st |= 4;
                }
                if self.ch4.enabled {
                    st |= 8;
                }
                st
            }
            0x088 => self.soundbias,
            0x090..=0x09E => {
                let bank = (((self.ch3.cnt_l >> 6) & 1) ^ 1) as usize;
                let idx = (off - 0x090) as usize;
                u16::from_le_bytes([self.ch3.ram[bank][idx], self.ch3.ram[bank][idx + 1]])
            }
            _ => 0,
        }
    }

    pub fn write16(&mut self, off: u32, val: u16) {
        match off {
            0x082 => {
                self.soundcnt_h = val & 0x770F;
                if (val & (1 << 11)) != 0 {
                    self.fifo_a.reset();
                }
                if (val & (1 << 15)) != 0 {
                    self.fifo_b.reset();
                }
                return;
            }
            0x084 => {
                let was_on = self.master_enabled();
                self.soundcnt_x = val & 0x0080;
                if was_on && !self.master_enabled() {
                    self.soundcnt_l = 0;
                    self.ch1 = PulseChan::default();
                    self.ch2 = PulseChan::default();
                    let ram = self.ch3.ram;
                    self.ch3 = WaveChan { ram, ..Default::default() };
                    self.ch4 = NoiseChan::default();
                }
                return;
            }
            0x088 => {
                self.soundbias = val & 0xC3FE;
                return;
            }
            0x090..=0x09E => {
                let bank = (((self.ch3.cnt_l >> 6) & 1) ^ 1) as usize;
                let idx = (off - 0x090) as usize;
                let [lo, hi] = val.to_le_bytes();
                self.ch3.ram[bank][idx] = lo;
                self.ch3.ram[bank][idx + 1] = hi;
                return;
            }
            _ => {}
        }

        if !self.master_enabled() {
            return;
        }

        match off {
            0x060 => self.ch1.sweep_reg = val & 0x007F,
            0x062 => {
                self.ch1.duty_len = val;
                self.ch1.length = 64 - (val & 0x3F);
                self.ch1.dac_on = (val & 0xF800) != 0;
                if !self.ch1.dac_on {
                    self.ch1.enabled = false;
                }
            }
            0x064 => {
                self.ch1.freq_ctrl = val;
                self.ch1.freq = val & 0x7FF;
                if (val & 0x8000) != 0 {
                    self.ch1.trigger(true);
                }
            }
            0x068 => {
                self.ch2.duty_len = val;
                self.ch2.length = 64 - (val & 0x3F);
                self.ch2.dac_on = (val & 0xF800) != 0;
                if !self.ch2.dac_on {
                    self.ch2.enabled = false;
                }
            }
            0x06C => {
                self.ch2.freq_ctrl = val;
                self.ch2.freq = val & 0x7FF;
                if (val & 0x8000) != 0 {
                    self.ch2.trigger(false);
                }
            }
            0x070 => {
                self.ch3.cnt_l = val & 0x00E0;
                if !self.ch3.dac_on() {
                    self.ch3.enabled = false;
                }
            }
            0x072 => {
                self.ch3.cnt_h = val;
                self.ch3.length = 256 - (val & 0xFF);
            }
            0x074 => {
                self.ch3.cnt_x = val;
                if (val & 0x8000) != 0 {
                    self.ch3.trigger();
                }
            }
            0x078 => {
                self.ch4.cnt_l = val;
                self.ch4.length = 64 - (val & 0x3F);
                self.ch4.dac_on = (val & 0xF800) != 0;
                if !self.ch4.dac_on {
                    self.ch4.enabled = false;
                }
            }
            0x07C => {
                self.ch4.cnt_h = val;
                if (val & 0x8000) != 0 {
                    self.ch4.trigger();
                }
            }
            0x080 => self.soundcnt_l = val & 0xFF77,
            _ => {}
        }
    }

    pub fn on_timer_overflows(&mut self, tm_overflows: [u32; 2], dma: &mut Dma) {
        if !self.master_enabled() {
            return;
        }
        let tm_a = ((self.soundcnt_h >> 10) & 1) as usize;
        for _ in 0..tm_overflows[tm_a] {
            self.fifo_a.pop();
            if self.fifo_a.len <= 16 {
                dma.trigger_fifo(0x0400_00A0);
            }
        }
        let tm_b = ((self.soundcnt_h >> 14) & 1) as usize;
        for _ in 0..tm_overflows[tm_b] {
            self.fifo_b.pop();
            if self.fifo_b.len <= 16 {
                dma.trigger_fifo(0x0400_00A4);
            }
        }
    }

    pub fn tick(&mut self, cycles: u32) {
        if self.master_enabled() {
            let cyc = cycles as i32;
            self.ch1.step(cyc);
            self.ch2.step(cyc);
            self.ch3.step(cyc);
            self.ch4.step(cyc);

            self.frame_seq_cycles += cycles;
            while self.frame_seq_cycles >= FRAME_SEQ_PERIOD {
                self.frame_seq_cycles -= FRAME_SEQ_PERIOD;
                match self.frame_seq_step {
                    0 | 4 => {
                        self.ch1.clock_length();
                        self.ch2.clock_length();
                        self.ch3.clock_length();
                        self.ch4.clock_length();
                    }
                    2 | 6 => {
                        self.ch1.clock_length();
                        self.ch2.clock_length();
                        self.ch3.clock_length();
                        self.ch4.clock_length();
                        self.ch1.clock_sweep();
                    }
                    7 => {
                        self.ch1.clock_env();
                        self.ch2.clock_env();
                        self.ch4.clock_env();
                    }
                    _ => {}
                }
                self.frame_seq_step = (self.frame_seq_step + 1) & 7;
            }
        }

        self.sample_acc += cycles as u64 * SAMPLE_RATE;
        while self.sample_acc >= CPU_HZ {
            self.sample_acc -= CPU_HZ;
            let (l, r) = self.mix_sample();
            if self.output.len() < 32_768 {
                self.output.push(l);
                self.output.push(r);
            }
        }
    }

    fn mix_sample(&self) -> (i16, i16) {
        if !self.master_enabled() {
            return (0, 0);
        }
        let mut psg_l = 0i32;
        let mut psg_r = 0i32;
        let s = [self.ch1.sample() as i32, self.ch2.sample() as i32, self.ch3.sample() as i32, self.ch4.sample() as i32];
        for i in 0..4 {
            if (self.soundcnt_l & (1 << (12 + i))) != 0 {
                psg_l += s[i];
            }
            if (self.soundcnt_l & (1 << (8 + i))) != 0 {
                psg_r += s[i];
            }
        }
        let vol_l = (((self.soundcnt_l >> 4) & 7) + 1) as i32;
        let vol_r = ((self.soundcnt_l & 7) + 1) as i32;
        psg_l *= vol_l;
        psg_r *= vol_r;
        let psg_shift = match self.soundcnt_h & 3 {
            0 => 3, // 25%
            1 => 2, // 50%
            2 => 1, // 100%
            _ => 4,
        };
        psg_l >>= psg_shift;
        psg_r >>= psg_shift;

        let dsa = (self.fifo_a.latch as i32) << (if (self.soundcnt_h & 4) != 0 { 2 } else { 1 });
        let dsb = (self.fifo_b.latch as i32) << (if (self.soundcnt_h & 8) != 0 { 2 } else { 1 });

        let mut left = psg_l;
        let mut right = psg_r;
        if (self.soundcnt_h & (1 << 9)) != 0 {
            left += dsa;
        }
        if (self.soundcnt_h & (1 << 8)) != 0 {
            right += dsa;
        }
        if (self.soundcnt_h & (1 << 13)) != 0 {
            left += dsb;
        }
        if (self.soundcnt_h & (1 << 12)) != 0 {
            right += dsb;
        }

        // Scale 10-bit internal range (-512..511) cleanly to 16-bit PCM
        let l16 = (left * 56).clamp(-32768, 32767) as i16;
        let r16 = (right * 56).clamp(-32768, 32767) as i16;
        (l16, r16)
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("APU ");
        s.u16(&mut self.soundcnt_l);
        s.u16(&mut self.soundcnt_h);
        s.u16(&mut self.soundcnt_x);
        s.u16(&mut self.soundbias);
        self.fifo_a.snap(s);
        self.fifo_b.snap(s);
        self.ch1.snap(s);
        self.ch2.snap(s);
        self.ch3.snap(s);
        self.ch4.snap(s);
        s.u32(&mut self.frame_seq_cycles);
        s.u8(&mut self.frame_seq_step);
        s.u64(&mut self.sample_acc);
    }
}
