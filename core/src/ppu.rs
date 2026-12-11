//! GBA Picture Processing Unit (`240x160`, Modes 0–5, 128 OBJs, windows, blending).

use crate::dma::{Dma, TIMING_HBLANK, TIMING_VBLANK};
use crate::irq::{Irq, IRQ_HBLANK, IRQ_VBLANK, IRQ_VCOUNT};
use crate::state::Snap;

pub const SCREEN_W: usize = 240;
pub const SCREEN_H: usize = 160;
pub const LINES_PER_FRAME: u16 = 228;
pub const CYCLES_DRAW: u32 = 960;
pub const CYCLES_HBLANK: u32 = 1006;
pub const CYCLES_PER_LINE: u32 = 1232;

pub const PRAM_SIZE: usize = 1024;
pub const VRAM_SIZE: usize = 96 * 1024;
pub const OAM_SIZE: usize = 1024;

const LAYER_OBJ: u8 = 4;
const LAYER_BD: u8 = 5;

const OBJ_DIMS: [[(i32, i32); 4]; 4] = [
    [(8, 8), (16, 16), (32, 32), (64, 64)], // Square
    [(16, 8), (32, 8), (32, 16), (64, 32)], // Horizontal
    [(8, 16), (8, 32), (16, 32), (32, 64)], // Vertical
    [(8, 8), (8, 8), (8, 8), (8, 8)],       // Prohibited
];

#[derive(Debug, Clone)]
pub struct Ppu {
    pub dispcnt: u16,
    pub greenswap: u16,
    pub dispstat: u16,
    pub vcount: u16,
    pub bgcnt: [u16; 4],
    pub bghofs: [u16; 4],
    pub bgvofs: [u16; 4],
    pub bgpa: [i16; 2],
    pub bgpb: [i16; 2],
    pub bgpc: [i16; 2],
    pub bgpd: [i16; 2],
    pub bgx: [i32; 2],
    pub bgy: [i32; 2],
    pub ref_x: [i32; 2],
    pub ref_y: [i32; 2],
    pub winh: [u16; 2],
    pub winv: [u16; 2],
    pub winin: u16,
    pub winout: u16,
    pub mosaic: u16,
    pub bldcnt: u16,
    pub bldalpha: u16,
    pub bldy: u16,

    pub line_cycles: u32,
    pub render_done: bool,
    pub hblank_done: bool,
    pub frame_count: u64,

    pub pram: Vec<u8>,
    pub vram: Vec<u8>,
    pub oam: Vec<u8>,
    pub fb: Vec<u16>,
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ppu {
    pub fn new() -> Self {
        Ppu {
            dispcnt: 0x0080,
            greenswap: 0,
            dispstat: 1 << 2, // VCount==0 matches LYC==0 at power-on
            vcount: 0,
            bgcnt: [0; 4],
            bghofs: [0; 4],
            bgvofs: [0; 4],
            bgpa: [0x0100; 2],
            bgpb: [0; 2],
            bgpc: [0; 2],
            bgpd: [0x0100; 2],
            bgx: [0; 2],
            bgy: [0; 2],
            ref_x: [0; 2],
            ref_y: [0; 2],
            winh: [0; 2],
            winv: [0; 2],
            winin: 0,
            winout: 0,
            mosaic: 0,
            bldcnt: 0,
            bldalpha: 0,
            bldy: 0,
            line_cycles: 0,
            render_done: false,
            hblank_done: false,
            frame_count: 0,
            pram: vec![0; PRAM_SIZE],
            vram: vec![0; VRAM_SIZE],
            oam: vec![0; OAM_SIZE],
            fb: vec![0x7FFF; SCREEN_W * SCREEN_H],
        }
    }

    #[inline]
    pub fn vram_addr(&self, addr: u32) -> Option<usize> {
        let off = (addr as usize) & 0x1FFFF;
        if off >= 0x18000 {
            // In bitmap modes, 0x06018000..0x0601BFFF routes to the OBJ decoder while that
            // 16 KB bank is assigned to BG, so reads return 0 and writes are ignored.
            if self.is_bitmap_mode() && off < 0x1C000 {
                None
            } else {
                Some(off - 0x8000)
            }
        } else {
            Some(off)
        }
    }

    pub fn write_dispstat(&mut self, val: u16, irq: &mut Irq) {
        let was_match = (self.dispstat & (1 << 2)) != 0;
        self.dispstat = (self.dispstat & 0x0007) | (val & 0xFFF8);
        let lyc = (self.dispstat >> 8) & 0xFF;
        if self.vcount == lyc {
            self.dispstat |= 1 << 2;
            if !was_match && (self.dispstat & (1 << 5)) != 0 {
                irq.raise(IRQ_VCOUNT);
            }
        } else {
            self.dispstat &= !(1 << 2);
        }
    }
    #[inline]
    pub fn is_bitmap_mode(&self) -> bool {
        (self.dispcnt & 7) >= 3
    }

    pub fn write_bgx(&mut self, idx: usize, hi: bool, val: u16) {
        let cur = self.bgx[idx] as u32;
        let raw = if hi { (cur & 0xFFFF) | ((val as u32 & 0x0FFF) << 16) } else { (cur & 0x0FFF_0000) | val as u32 };
        self.bgx[idx] = ((raw as i32) << 4) >> 4;
        self.ref_x[idx] = self.bgx[idx];
    }

    pub fn write_bgy(&mut self, idx: usize, hi: bool, val: u16) {
        let cur = self.bgy[idx] as u32;
        let raw = if hi { (cur & 0xFFFF) | ((val as u32 & 0x0FFF) << 16) } else { (cur & 0x0FFF_0000) | val as u32 };
        self.bgy[idx] = ((raw as i32) << 4) >> 4;
        self.ref_y[idx] = self.bgy[idx];
    }

    pub fn tick(&mut self, cycles: u32, irq: &mut Irq, dma: &mut Dma) {
        self.line_cycles += cycles;
        if !self.render_done && self.line_cycles >= CYCLES_DRAW {
            self.render_done = true;
            if self.vcount < SCREEN_H as u16 {
                self.render_scanline(self.vcount as usize);
                for i in 0..2 {
                    self.ref_x[i] = self.ref_x[i].wrapping_add(self.bgpb[i] as i32);
                    self.ref_y[i] = self.ref_y[i].wrapping_add(self.bgpd[i] as i32);
                }
            }
        }

        if !self.hblank_done && self.line_cycles >= CYCLES_HBLANK {
            self.hblank_done = true;
            self.dispstat |= 1 << 1; // HBlank flag sets at cycle 1006 (46 cycles after pixel 239)
            if self.vcount < SCREEN_H as u16 {
                dma.trigger(TIMING_HBLANK);
            }
            dma.trigger_video_capture(self.vcount);
            if (self.dispstat & (1 << 4)) != 0 {
                irq.raise(IRQ_HBLANK);
            }
        }

        if self.line_cycles >= CYCLES_PER_LINE {
            self.line_cycles -= CYCLES_PER_LINE;
            self.render_done = false;
            self.hblank_done = false;
            self.dispstat &= !(1 << 1);
            self.vcount = (self.vcount + 1) % LINES_PER_FRAME;

            if self.vcount == SCREEN_H as u16 {
                self.dispstat |= 1 << 0; // VBlank flag
                self.ref_x = self.bgx;
                self.ref_y = self.bgy;
                self.frame_count += 1;
                dma.trigger(TIMING_VBLANK);
                if (self.dispstat & (1 << 3)) != 0 {
                    irq.raise(IRQ_VBLANK);
                }
            } else if self.vcount == LINES_PER_FRAME - 1 {
                self.dispstat &= !(1 << 0); // VBlank flag clears on line 227
            }

            let lyc = (self.dispstat >> 8) & 0xFF;
            if self.vcount == lyc {
                self.dispstat |= 1 << 2;
                if (self.dispstat & (1 << 5)) != 0 {
                    irq.raise(IRQ_VCOUNT);
                }
            } else {
                self.dispstat &= !(1 << 2);
            }
        }
    }

    #[inline]
    fn pal_bg(&self, idx: usize) -> u16 {
        let o = (idx & 0xFF) * 2;
        u16::from_le_bytes([self.pram[o], self.pram[o + 1]]) & 0x7FFF
    }

    #[inline]
    fn pal_obj(&self, idx: usize) -> u16 {
        let o = 0x200 + (idx & 0xFF) * 2;
        u16::from_le_bytes([self.pram[o], self.pram[o + 1]]) & 0x7FFF
    }

    #[inline]
    fn vram16(&self, off: usize) -> u16 {
        if off + 1 < VRAM_SIZE {
            u16::from_le_bytes([self.vram[off], self.vram[off + 1]])
        } else {
            0
        }
    }

    // --------------------------------------------------------- Scanline renderer
    pub fn render_scanline(&mut self, y: usize) {
        let row = &mut self.fb[y * SCREEN_W..(y + 1) * SCREEN_W];
        if (self.dispcnt & (1 << 7)) != 0 {
            row.fill(0x7FFF); // Forced blank = white
            return;
        }

        let mode = self.dispcnt & 7;
        let mut bg_line = [[None::<u16>; SCREEN_W]; 4];

        match mode {
            0 => {
                for b in 0..4 {
                    if (self.dispcnt & (1 << (8 + b))) != 0 {
                        self.render_reg_bg(b, y, &mut bg_line[b]);
                    }
                }
            }
            1 => {
                for b in 0..2 {
                    if (self.dispcnt & (1 << (8 + b))) != 0 {
                        self.render_reg_bg(b, y, &mut bg_line[b]);
                    }
                }
                if (self.dispcnt & (1 << 10)) != 0 {
                    self.render_aff_bg(2, y, &mut bg_line[2]);
                }
            }
            2 => {
                for b in 2..4 {
                    if (self.dispcnt & (1 << (8 + b))) != 0 {
                        self.render_aff_bg(b, y, &mut bg_line[b]);
                    }
                }
            }
            3..=5 if (self.dispcnt & (1 << 10)) != 0 => {
                self.render_bitmap_bg(mode, y, &mut bg_line[2]);
            }
            _ => {}
        }

        let mut obj_color = [None::<u16>; SCREEN_W];
        let mut obj_prio = [4u8; SCREEN_W];
        let mut obj_semi = [false; SCREEN_W];
        let mut obj_win = [false; SCREEN_W];
        if (self.dispcnt & (1 << 12)) != 0 {
            self.render_sprites(y, &mut obj_color, &mut obj_prio, &mut obj_semi, &mut obj_win);
        }

        let win_any = (self.dispcnt & 0xE000) != 0;
        let win0_on = (self.dispcnt & (1 << 13)) != 0 && in_win_span(y, (self.winv[0] >> 8) as usize, (self.winv[0] & 0xFF) as usize);
        let win1_on = (self.dispcnt & (1 << 14)) != 0 && in_win_span(y, (self.winv[1] >> 8) as usize, (self.winv[1] & 0xFF) as usize);
        let objwin_on = (self.dispcnt & (1 << 15)) != 0;

        let backdrop = self.pal_bg(0);
        let bld_mode = (self.bldcnt >> 6) & 3;
        let eva = ((self.bldalpha & 0x1F) as u32).min(16);
        let evb = (((self.bldalpha >> 8) & 0x1F) as u32).min(16);
        let evy = ((self.bldy & 0x1F) as u32).min(16);

        // Pre-sort enabled BGs by (priority, bg_index)
        let mut bg_order: [(u8, usize); 4] = [(0, 0), (0, 1), (0, 2), (0, 3)];
        for b in 0..4 {
            bg_order[b] = ((self.bgcnt[b] & 3) as u8, b);
        }
        bg_order.sort_by_key(|&(p, b)| (p, b));

        for x in 0..SCREEN_W {
            let wmask = if !win_any {
                0x3F
            } else if win0_on && in_win_span(x, (self.winh[0] >> 8) as usize, (self.winh[0] & 0xFF) as usize) {
                (self.winin & 0x3F) as u8
            } else if win1_on && in_win_span(x, (self.winh[1] >> 8) as usize, (self.winh[1] & 0xFF) as usize) {
                ((self.winin >> 8) & 0x3F) as u8
            } else if objwin_on && obj_win[x] {
                ((self.winout >> 8) & 0x3F) as u8
            } else {
                (self.winout & 0x3F) as u8
            };

            let mut top = (backdrop, LAYER_BD, false);
            let mut bot = (backdrop, LAYER_BD);
            let mut count = 0u8;

            let mut push = |c: u16, layer: u8, semi: bool| -> bool {
                if count == 0 {
                    top = (c, layer, semi);
                    count = 1;
                } else if count == 1 {
                    bot = (c, layer);
                    count = 2;
                }
                count >= 2
            };

            let has_obj = (wmask & (1 << 4)) != 0 && obj_color[x].is_some();
            let op = obj_prio[x];
            let mut full = false;

            'prio: for prio in 0..4u8 {
                if has_obj && op == prio && push(obj_color[x].unwrap(), LAYER_OBJ, obj_semi[x]) {
                    full = true;
                    break 'prio;
                }
                for &(bp, b) in &bg_order {
                    if bp == prio && (wmask & (1 << b)) != 0 {
                        if let Some(c) = bg_line[b][x] {
                            if push(c, b as u8, false) {
                                full = true;
                                break 'prio;
                            }
                        }
                    }
                }
            }
            if !full {
                let _ = push(backdrop, LAYER_BD, false);
            }

            let t1_mask = (self.bldcnt & 0x3F) as u8;
            let t2_mask = ((self.bldcnt >> 8) & 0x3F) as u8;
            let sfx_ok = (wmask & 0x20) != 0;
            let has_bot = top.1 != LAYER_BD;

            let out = if sfx_ok && top.2 && has_bot && (t2_mask & (1 << bot.1)) != 0 {
                blend_alpha(top.0, bot.0, eva, evb)
            } else if sfx_ok && (t1_mask & (1 << top.1)) != 0 {
                match bld_mode {
                    1 if has_bot && (t2_mask & (1 << bot.1)) != 0 => blend_alpha(top.0, bot.0, eva, evb),
                    2 => blend_white(top.0, evy),
                    3 => blend_black(top.0, evy),
                    _ => top.0,
                }
            } else {
                top.0
            };

            self.fb[y * SCREEN_W + x] = out;
        }

        if (self.greenswap & 1) != 0 {
            let base = y * SCREEN_W;
            for x in (0..SCREEN_W).step_by(2) {
                let a = self.fb[base + x];
                let b = self.fb[base + x + 1];
                self.fb[base + x] = (a & !0x03E0) | (b & 0x03E0);
                self.fb[base + x + 1] = (b & !0x03E0) | (a & 0x03E0);
            }
        }
    }

    fn render_reg_bg(&self, b: usize, y: usize, out: &mut [Option<u16>; SCREEN_W]) {
        let cnt = self.bgcnt[b];
        let char_base = (((cnt >> 2) & 3) as usize) * 0x4000;
        let mosaic_on = (cnt & (1 << 6)) != 0;
        let is_8bpp = (cnt & (1 << 7)) != 0;
        let screen_base = (((cnt >> 8) & 0x1F) as usize) * 0x800;
        let size = (cnt >> 14) & 3;

        let mos_x = ((self.mosaic & 0xF) as usize) + 1;
        let mos_y = (((self.mosaic >> 4) & 0xF) as usize) + 1;
        let eff_y = if mosaic_on { y - (y % mos_y) } else { y };

        let (map_w, map_h) = match size {
            0 => (256, 256),
            1 => (512, 256),
            2 => (256, 512),
            _ => (512, 512),
        };
        let sy = (eff_y + (self.bgvofs[b] as usize & 0x1FF)) & (map_h - 1);
        let hofs = self.bghofs[b] as usize & 0x1FF;

        for x in 0..SCREEN_W {
            if mosaic_on && x % mos_x != 0 {
                out[x] = out[x - 1];
                continue;
            }
            let sx = (x + hofs) & (map_w - 1);
            let mut sb = screen_base;
            if sx >= 256 {
                sb += 0x800;
            }
            if sy >= 256 {
                sb += if map_w == 512 { 0x1000 } else { 0x800 };
            }
            let tx = (sx & 255) / 8;
            let ty = (sy & 255) / 8;
            let entry = self.vram16((sb + (ty * 32 + tx) * 2) & 0xFFFF);
            let tile_id = (entry & 0x3FF) as usize;
            let px = if (entry & (1 << 10)) != 0 { 7 - (sx & 7) } else { sx & 7 };
            let py = if (entry & (1 << 11)) != 0 { 7 - (sy & 7) } else { sy & 7 };

            if is_8bpp {
                let addr = char_base + tile_id * 64 + py * 8 + px;
                // Regular BG tile reads cannot cross into OBJ VRAM (>= 0x10000)
                if addr < 0x10000 {
                    let idx = self.vram[addr] as usize;
                    if idx != 0 {
                        out[x] = Some(self.pal_bg(idx));
                    }
                }
            } else {
                let addr = char_base + tile_id * 32 + py * 4 + (px >> 1);
                if addr < 0x10000 {
                    let byte = self.vram[addr];
                    let nib = if (px & 1) != 0 { byte >> 4 } else { byte & 0xF } as usize;
                    if nib != 0 {
                        let pal = ((entry >> 12) & 0xF) as usize;
                        out[x] = Some(self.pal_bg(pal * 16 + nib));
                    }
                }
            }
        }
    }

    fn render_aff_bg(&self, b: usize, y: usize, out: &mut [Option<u16>; SCREEN_W]) {
        let idx = b - 2;
        let cnt = self.bgcnt[b];
        let char_base = (((cnt >> 2) & 3) as usize) * 0x4000;
        let mosaic_on = (cnt & (1 << 6)) != 0;
        let screen_base = (((cnt >> 8) & 0x1F) as usize) * 0x800;
        let wrap = (cnt & (1 << 13)) != 0;
        let dim = 128i32 << ((cnt >> 14) & 3); // 128, 256, 512, 1024
        let tiles_per_row = (dim / 8) as usize;

        let mos_x = ((self.mosaic & 0xF) as usize) + 1;
        let pa = self.bgpa[idx] as i32;
        let pc = self.bgpc[idx] as i32;
        let mut rx = self.ref_x[idx];
        let mut ry = self.ref_y[idx];
        let _ = y;

        for x in 0..SCREEN_W {
            if mosaic_on && x % mos_x != 0 {
                out[x] = out[x - 1];
            } else {
                let mut sx = rx >> 8;
                let mut sy = ry >> 8;
                let inside = if wrap {
                    sx &= dim - 1;
                    sy &= dim - 1;
                    true
                } else {
                    sx >= 0 && sx < dim && sy >= 0 && sy < dim
                };
                if inside {
                    let tx = (sx as usize) / 8;
                    let ty = (sy as usize) / 8;
                    let map_addr = screen_base + ty * tiles_per_row + tx;
                    if map_addr < 0x10000 {
                        let tile_id = self.vram[map_addr] as usize;
                        let px = (sx as usize) & 7;
                        let py = (sy as usize) & 7;
                        let taddr = char_base + tile_id * 64 + py * 8 + px;
                        if taddr < 0x10000 {
                            let cidx = self.vram[taddr] as usize;
                            if cidx != 0 {
                                out[x] = Some(self.pal_bg(cidx));
                            }
                        }
                    }
                }
            }
            rx = rx.wrapping_add(pa);
            ry = ry.wrapping_add(pc);
        }
    }

    fn render_bitmap_bg(&self, mode: u16, _y: usize, out: &mut [Option<u16>; SCREEN_W]) {
        let pa = self.bgpa[0] as i32;
        let pc = self.bgpc[0] as i32;
        let mut rx = self.ref_x[0];
        let mut ry = self.ref_y[0];
        let frame_base = if (self.dispcnt & (1 << 4)) != 0 { 0xA000usize } else { 0 };
        let (w, h): (i32, i32) = if mode == 5 { (160, 128) } else { (240, 160) };

        for x in 0..SCREEN_W {
            let sx = rx >> 8;
            let sy = ry >> 8;
            if sx >= 0 && sx < w && sy >= 0 && sy < h {
                match mode {
                    3 => {
                        let off = (sy as usize * 240 + sx as usize) * 2;
                        out[x] = Some(self.vram16(off) & 0x7FFF);
                    }
                    4 => {
                        let off = frame_base + sy as usize * 240 + sx as usize;
                        let idx = self.vram[off] as usize;
                        if idx != 0 {
                            out[x] = Some(self.pal_bg(idx));
                        }
                    }
                    5 => {
                        let off = frame_base + (sy as usize * 160 + sx as usize) * 2;
                        out[x] = Some(self.vram16(off) & 0x7FFF);
                    }
                    _ => {}
                }
            }
            rx = rx.wrapping_add(pa);
            ry = ry.wrapping_add(pc);
        }
    }

    fn render_sprites(
        &self,
        y: usize,
        obj_color: &mut [Option<u16>; SCREEN_W],
        obj_prio: &mut [u8; SCREEN_W],
        obj_semi: &mut [bool; SCREEN_W],
        obj_win: &mut [bool; SCREEN_W],
    ) {
        let one_dim = (self.dispcnt & (1 << 6)) != 0;
        let bitmap = self.is_bitmap_mode();
        let mos_x = (((self.mosaic >> 8) & 0xF) as usize) + 1;
        let mos_y = (((self.mosaic >> 12) & 0xF) as i32) + 1;
        let yi = y as i32;
        let mut obj_mos = [false; SCREEN_W];

        // Iterate 127..=0 so lower OAM index wins ties at equal priority
        for i in (0..128).rev() {
            let base = i * 8;
            let a0 = u16::from_le_bytes([self.oam[base], self.oam[base + 1]]);
            let obj_mode = (a0 >> 8) & 3;
            if obj_mode == 2 {
                continue; // Hidden
            }
            let gfx_mode = (a0 >> 10) & 3;
            if gfx_mode == 3 {
                continue;
            }
            let a1 = u16::from_le_bytes([self.oam[base + 2], self.oam[base + 3]]);
            let a2 = u16::from_le_bytes([self.oam[base + 4], self.oam[base + 5]]);

            let shape = ((a0 >> 14) & 3) as usize;
            let size = ((a1 >> 14) & 3) as usize;
            let (w, h) = OBJ_DIMS[shape][size];
            let is_affine = (obj_mode & 1) != 0;
            let (box_w, box_h) = if obj_mode == 3 { (w * 2, h * 2) } else { (w, h) };

            let mut sy = (a0 & 0xFF) as i32;
            if sy >= 160 {
                sy -= 256;
            }
            if yi < sy || yi >= sy + box_h {
                continue;
            }

            let mut sx = (a1 & 0x1FF) as i32;
            if sx >= 240 {
                sx -= 512;
            }
            if sx + box_w <= 0 || sx >= SCREEN_W as i32 {
                continue;
            }

            let base_tile = (a2 & 0x3FF) as usize;
            if bitmap && base_tile < 512 {
                continue;
            }

            let is_8bpp = (a0 & (1 << 13)) != 0;
            let mosaic_on = (a0 & (1 << 12)) != 0;
            let prio = ((a2 >> 10) & 3) as u8;
            let pal_bank = ((a2 >> 12) & 0xF) as usize;

            let (pa, pb, pc, pd) = if is_affine {
                let m = (((a1 >> 9) & 0x1F) as usize) * 32;
                (
                    i16::from_le_bytes([self.oam[m + 6], self.oam[m + 7]]) as i32,
                    i16::from_le_bytes([self.oam[m + 14], self.oam[m + 15]]) as i32,
                    i16::from_le_bytes([self.oam[m + 22], self.oam[m + 23]]) as i32,
                    i16::from_le_bytes([self.oam[m + 30], self.oam[m + 31]]) as i32,
                )
            } else {
                (0x100, 0, 0, 0x100)
            };

            let local_y = if mosaic_on {
                let my = yi - (yi % mos_y);
                (my - sy).max(0)
            } else {
                yi - sy
            };

            let x_start = (-sx).max(0);
            let x_end = (SCREEN_W as i32 - sx).min(box_w);
            let tiles_w = (w / 8) as usize;
            let stride_1d = if is_8bpp { tiles_w * 2 } else { tiles_w };

            for lx in x_start..x_end {
                let screen_x = (sx + lx) as usize;

                let (tx, ty) = if is_affine {
                    let dx = lx - box_w / 2;
                    let dy = local_y - box_h / 2;
                    let ux = ((pa * dx + pb * dy) >> 8) + w / 2;
                    let uy = ((pc * dx + pd * dy) >> 8) + h / 2;
                    if ux < 0 || ux >= w || uy < 0 || uy >= h {
                        continue;
                    }
                    (ux, uy)
                } else {
                    let ux = if (a1 & (1 << 12)) != 0 { w - 1 - lx } else { lx };
                    let uy = if (a1 & (1 << 13)) != 0 { h - 1 - local_y } else { local_y };
                    (ux, uy)
                };

                let tile_col = (tx / 8) as usize;
                let tile_row = (ty / 8) as usize;
                let px = (tx & 7) as usize;
                let py = (ty & 7) as usize;

                let tile_num = if one_dim {
                    let step = if is_8bpp { tile_col * 2 } else { tile_col };
                    (base_tile + tile_row * stride_1d + step) & 0x3FF
                } else {
                    let base_even = if is_8bpp { base_tile & !1 } else { base_tile };
                    let step = if is_8bpp { tile_col * 2 } else { tile_col };
                    (base_even + tile_row * 32 + step) & 0x3FF
                };
                if bitmap && tile_num < 512 {
                    continue;
                }

                let cidx = if is_8bpp {
                    let addr = 0x10000 + tile_num * 32 + py * 8 + px;
                    if addr >= VRAM_SIZE {
                        continue;
                    }
                    self.vram[addr] as usize
                } else {
                    let addr = 0x10000 + tile_num * 32 + py * 4 + (px >> 1);
                    if addr >= VRAM_SIZE {
                        continue;
                    }
                    let b = self.vram[addr];
                    let nib = if (px & 1) != 0 { b >> 4 } else { b & 0xF } as usize;
                    if nib == 0 { 0 } else { pal_bank * 16 + nib }
                };

                if cidx == 0 {
                    continue;
                }
                if gfx_mode == 2 {
                    obj_win[screen_x] = true;
                } else if prio <= obj_prio[screen_x] {
                    obj_color[screen_x] = Some(self.pal_obj(cidx));
                    obj_prio[screen_x] = prio;
                    obj_semi[screen_x] = gfx_mode == 1;
                    obj_mos[screen_x] = mosaic_on;
                }
            }
        }

        if mos_x > 1 {
            let mut latch = (None, 4u8, false, false);
            for x in 0..SCREEN_W {
                if x.is_multiple_of(mos_x) {
                    latch = (obj_color[x], obj_prio[x], obj_semi[x], obj_mos[x]);
                } else if obj_mos[x] || (latch.3 && (obj_color[x].is_none() || latch.1 < obj_prio[x])) {
                    obj_color[x] = latch.0;
                    obj_prio[x] = latch.1;
                    obj_semi[x] = latch.2;
                } else {
                    latch = (obj_color[x], obj_prio[x], obj_semi[x], obj_mos[x]);
                }
            }
        }
    }

    /// Convert the 15-bit BGR555 framebuffer to RGBA8 (`240x160`).
    /// When `lcd_color` is true, applies authentic GBA non-backlit LCD colour warmth/cross-mix.
    pub fn render_display(&self, out: &mut Vec<u8>, lcd_color: bool) -> (u32, u32) {
        out.resize(SCREEN_W * SCREEN_H * 4, 0xFF);
        for (i, &px) in self.fb.iter().enumerate() {
            let r5 = (px & 0x1F) as u32;
            let g5 = ((px >> 5) & 0x1F) as u32;
            let b5 = ((px >> 10) & 0x1F) as u32;
            let (r, g, b) = if lcd_color {
                // Subtle GBA LCD matrix warmth & gamut curve
                let lr = ((r5 * 26 + g5 * 4 + b5 * 2) >> 2).min(255) as u8;
                let lg = ((r5 * 2 + g5 * 25 + b5 * 5) >> 2).min(255) as u8;
                let lb = ((r5 * 2 + g5 * 3 + b5 * 27) >> 2).min(255) as u8;
                (lr, lg, lb)
            } else {
                (((r5 << 3) | (r5 >> 2)) as u8, ((g5 << 3) | (g5 >> 2)) as u8, ((b5 << 3) | (b5 >> 2)) as u8)
            };
            let o = i * 4;
            out[o] = r;
            out[o + 1] = g;
            out[o + 2] = b;
            out[o + 3] = 0xFF;
        }
        (SCREEN_W as u32, SCREEN_H as u32)
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("PPU ");
        s.u16(&mut self.dispcnt);
        s.u16(&mut self.greenswap);
        s.u16(&mut self.dispstat);
        s.u16(&mut self.vcount);
        s.arr_u16(&mut self.bgcnt);
        s.arr_u16(&mut self.bghofs);
        s.arr_u16(&mut self.bgvofs);
        s.arr_i16(&mut self.bgpa);
        s.arr_i16(&mut self.bgpb);
        s.arr_i16(&mut self.bgpc);
        s.arr_i16(&mut self.bgpd);
        s.arr_i32(&mut self.bgx);
        s.arr_i32(&mut self.bgy);
        s.arr_i32(&mut self.ref_x);
        s.arr_i32(&mut self.ref_y);
        s.arr_u16(&mut self.winh);
        s.arr_u16(&mut self.winv);
        s.u16(&mut self.winin);
        s.u16(&mut self.winout);
        s.u16(&mut self.mosaic);
        s.u16(&mut self.bldcnt);
        s.u16(&mut self.bldalpha);
        s.u16(&mut self.bldy);
        s.u32(&mut self.line_cycles);
        s.bool(&mut self.hblank_done);
        s.u64(&mut self.frame_count);
        s.fixed_u8(&mut self.pram);
        s.fixed_u8(&mut self.vram);
        s.fixed_u8(&mut self.oam);
        s.fixed_u16(&mut self.fb);
        if s.is_loading() {
            self.vcount %= LINES_PER_FRAME;
            self.line_cycles = self.line_cycles.min(CYCLES_PER_LINE);
            self.render_done = self.line_cycles >= CYCLES_DRAW;
        }
    }
}

#[inline]
fn in_win_span(pos: usize, start: usize, end: usize) -> bool {
    if start <= end {
        pos >= start && pos < end
    } else {
        pos >= start || pos < end
    }
}

#[inline]
fn blend_alpha(a: u16, b: u16, eva: u32, evb: u32) -> u16 {
    let r = (((a & 0x1F) as u32 * eva + (b & 0x1F) as u32 * evb) >> 4).min(31);
    let g = ((((a >> 5) & 0x1F) as u32 * eva + ((b >> 5) & 0x1F) as u32 * evb) >> 4).min(31);
    let bl = ((((a >> 10) & 0x1F) as u32 * eva + ((b >> 10) & 0x1F) as u32 * evb) >> 4).min(31);
    (r | (g << 5) | (bl << 10)) as u16
}

#[inline]
fn blend_white(a: u16, evy: u32) -> u16 {
    let f = |c: u32| c + (((31 - c) * evy) >> 4);
    let r = f((a & 0x1F) as u32);
    let g = f(((a >> 5) & 0x1F) as u32);
    let b = f(((a >> 10) & 0x1F) as u32);
    (r | (g << 5) | (b << 10)) as u16
}

#[inline]
fn blend_black(a: u16, evy: u32) -> u16 {
    let f = |c: u32| c - ((c * evy) >> 4);
    let r = f((a & 0x1F) as u32);
    let g = f(((a >> 5) & 0x1F) as u32);
    let b = f(((a >> 10) & 0x1F) as u32);
    (r | (g << 5) | (b << 10)) as u16
}
