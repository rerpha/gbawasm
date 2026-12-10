//! PPU tests: tiled & affine backgrounds, bitmaps, OAM sprites, windows,
//! alpha blending, brightness fade, and 8-bit VRAM/PRAM/OAM write rules.

use gbawasm_core::Gba;

#[test]
fn mode0_regular_4bpp_and_8bpp_tiles_with_flip_and_priority() {
    let mut g = Gba::new();
    g.bus.ppu.dispcnt = (1 << 8) | (1 << 9); // Mode 0, BG0 + BG1
    // BG0: prio 1, char_base 0 (0x0000), 4bpp, screen_base 8 (0x4000)
    g.bus.ppu.bgcnt[0] = 1 | (8 << 8);
    // BG1: prio 0 (in front!), char_base 1 (0x4000), 8bpp, screen_base 9 (0x4800)
    g.bus.ppu.bgcnt[1] = (1 << 2) | (1 << 7) | (9 << 8);

    // Palette: backdrop = black, pal 2 idx 3 = pure red (0x001F), idx 5 = pure green (0x03E0)
    g.bus.write16(0x0500_0000, 0x0000);
    g.bus.write16(0x0500_0000 + (2 * 16 + 3) * 2, 0x001F);
    g.bus.write16(0x0500_0000 + 5 * 2, 0x03E0);

    // BG0 tile #1: pixel (7, 0) = nibble 3; place at (0,0) with HFlip so (7,0) appears at screen x=0!
    g.bus.write16(0x0600_0020 + 2, 0x3000); // bytes 2..3 -> pixels 4..7, pixel 7 = high nibble of byte 3
    g.bus.write16(0x0600_4000, 1 | (1 << 10) | (2 << 12)); // tile 1, HFlip, pal 2

    // BG1 tile #1 (8bpp at 0x06004040): pixel (0, 0) = 0 (transparent), pixel (1, 0) = 5 (green)
    g.bus.write16(0x0600_4040, 0x0500);
    g.bus.write16(0x0600_4800, 1);

    g.bus.ppu.render_scanline(0);
    assert_eq!(g.bus.ppu.fb[0], 0x001F, "BG1 transparent at x=0 reveals H-flipped BG0 pixel");
    assert_eq!(g.bus.ppu.fb[1], 0x03E0, "BG1 prio 0 beats BG0 prio 1 at x=1");
}

#[test]
fn mode2_affine_bg_scaling_and_wraparound() {
    let mut g = Gba::new();
    g.bus.ppu.dispcnt = 2 | (1 << 10); // Mode 2, BG2
    // BG2: char_base 0, screen_base 4 (0x2000), wrap=1, size 0 (128x128 = 16x16 tiles)
    g.bus.ppu.bgcnt[2] = (4 << 8) | (1 << 13);
    g.bus.write16(0x0500_0002, 0x7C00); // color 1 = blue
    // Put tile #2 at map (0, 0), fill tile #2 with color 1
    g.bus.write16(0x0600_2000, 0x0002);
    for off in (0..64).step_by(2) {
        g.bus.write16(0x0600_0080 + off, 0x0101);
    }
    // Start reference at (-8.0, 0.0): with wraparound on 128x128, x=-8 wraps to 120 (tile 15, empty),
    // and by x=8 it reaches 0 (tile 0 -> blue)!
    g.bus.ppu.bgpa[0] = 0x0100;
    g.bus.ppu.ref_x[0] = -8 * 256;
    g.bus.ppu.ref_y[0] = 0;
    g.bus.ppu.render_scanline(0);
    assert_eq!(g.bus.ppu.fb[0], 0x0000);
    assert_eq!(g.bus.ppu.fb[8], 0x7C00);
}

#[test]
fn mode4_page_flipping_and_bitmap_obj_tile_rule() {
    let mut g = Gba::new();
    g.bus.ppu.dispcnt = 4 | (1 << 10) | (1 << 12); // Mode 4, BG2 + OBJ, page 0
    g.bus.write16(0x0500_0002, 0x001F); // BG pal[1] = red
    g.bus.write16(0x0500_0004, 0x03E0); // BG pal[2] = green
    g.bus.write16(0x0500_0202, 0x7FFF); // OBJ pal[1] = white

    g.bus.write16(0x0600_0000, 0x0101); // Page 0 pixel (0,0) = 1
    g.bus.write16(0x0600_A000, 0x0202); // Page 1 pixel (0,0) = 2

    // Sprite #0 at (0,0) using tile 10 (< 512: forbidden in bitmap modes!)
    g.bus.write16(0x0601_0000 + 10 * 32, 0x1111);
    g.bus.write16(0x0700_0000, 0);      // y=0, normal
    g.bus.write16(0x0700_0002, 0);      // x=0, 8x8
    g.bus.write16(0x0700_0004, 10);     // tile 10

    g.bus.ppu.render_scanline(0);
    assert_eq!(g.bus.ppu.fb[0], 0x001F, "tile < 512 ignored in Mode 4; page 0 shown");

    // Flip to page 1 and move sprite to tile 512 (allowed in bitmap modes!)
    g.bus.ppu.dispcnt |= 1 << 4;
    g.bus.write16(0x0601_0000 + 512 * 32, 0x1111);
    g.bus.write16(0x0700_0004, 512);
    g.bus.ppu.render_scanline(0);
    assert_eq!(g.bus.ppu.fb[0], 0x7FFF, "tile 512 renders on top");
    assert_eq!(g.bus.ppu.fb[10], 0x0000);
    g.bus.write16(0x0600_A00A, 0x0202);
    g.bus.ppu.render_scanline(0);
    assert_eq!(g.bus.ppu.fb[10], 0x03E0, "page 1 shown outside sprite");
}

#[test]
fn windows_alpha_blending_and_semi_transparent_sprites() {
    let mut g = Gba::new();
    // Mode 3 + BG2 + OBJ + WIN0
    g.bus.ppu.dispcnt = 3 | (1 << 10) | (1 << 12) | (1 << 13);
    for x in 0..40 {
        g.bus.write16(0x0600_0000 + x * 2, 0x001F); // BG2 = pure red (31, 0, 0)
    }
    // Semi-transparent sprite #0 at x=0..8, pure blue (0, 0, 31)
    g.bus.write16(0x0500_0202, 0x7C00);
    for r in 0..8 {
        g.bus.write32(0x0601_0000 + 512 * 32 + r * 4, 0x1111_1111);
    }
    g.bus.write16(0x0700_0000, 1 << 10); // gfx_mode = 1 (semi-transparent)
    g.bus.write16(0x0700_0002, 0);
    g.bus.write16(0x0700_0004, 512);

    // 50/50 blend (EVA=8, EVB=8), 2nd target = BG2 (bit 2 -> 1 << 10)
    g.bus.ppu.bldcnt = 1 << 10;
    g.bus.ppu.bldalpha = 8 | (8 << 8);
    // WIN0 covers x=0..20, y=0..20: enables BG2 + OBJ + SFX (0x34); WINOUT disables OBJ (only BG2 = 0x04)
    g.bus.ppu.winh[0] = 20;
    g.bus.ppu.winv[0] = 20;
    g.bus.ppu.winin = 0x0034;
    g.bus.ppu.winout = 0x0004;

    g.bus.ppu.render_scanline(0);
    // 50% red (31*8/16=15) + 50% blue (31*8/16=15) -> 15 | (15 << 10)
    assert_eq!(g.bus.ppu.fb[0], 15 | (15 << 10));
    assert_eq!(g.bus.ppu.fb[15], 0x001F);
}

#[test]
fn eight_bit_writes_to_pram_vram_and_oam_follow_hardware_rules() {
    let mut g = Gba::new();
    // PRAM: 8-bit write duplicates byte
    g.bus.write8(0x0500_0001, 0x5A);
    assert_eq!(g.bus.read16(0x0500_0000), 0x5A5A);

    // BG VRAM in Mode 0 (< 0x10000): duplicates byte; OBJ VRAM (>= 0x10000): ignored!
    g.bus.ppu.dispcnt = 0;
    g.bus.write8(0x0600_0000, 0x33);
    g.bus.write8(0x0601_0000, 0x77);
    assert_eq!(g.bus.read16(0x0600_0000), 0x3333);
    assert_eq!(g.bus.read16(0x0601_0000), 0x0000);

    // OAM: 8-bit write ignored
    g.bus.write8(0x0700_0000, 0x99);
    assert_eq!(g.bus.read16(0x0700_0000), 0x0000);
}
