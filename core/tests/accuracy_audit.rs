//! Regression tests for hardware corner cases and hostile-input bounds.

use gbawasm_core::cpu::{FLAG_T, MODE_SYS};
use gbawasm_core::irq::IRQ_VCOUNT;
use gbawasm_core::Gba;

#[test]
fn msr_cpsr_setting_thumb_bit_flushes_pipeline_to_thumb() {
    let mut g = Gba::new();
    // 0x0300_0000 (ARM): MOV R0, #0x3F (MODE_SYS | FLAG_T)
    // 0x0300_0004 (ARM): MSR CPSR_c, R0 -> switches to Thumb at 0x0300_0008!
    // 0x0300_0008 (Thumb): MOV R1, #0x77 (0x2177)
    // 0x0300_000A (Thumb): ADD R1, #0x11 (0x3111) -> R1 = 0x88
    g.bus.write32(0x0300_0000, 0xE3A0_003F);
    g.bus.write32(0x0300_0004, 0xE121_F000);
    g.bus.write16(0x0300_0008, 0x2177);
    g.bus.write16(0x0300_000A, 0x3111);
    g.cpu.branch_arm(0x0300_0000, &mut g.bus);

    for _ in 0..4 {
        g.step();
    }
    assert_eq!(g.cpu.cpsr & (0x1F | FLAG_T), MODE_SYS | FLAG_T);
    assert_eq!(g.cpu.gpr[1], 0x88);
}

#[test]
fn str_and_strh_with_base_equal_to_source_store_old_base_value() {
    let mut g = Gba::new();
    // STR R0, [R0], #4   (0xE480_0004)
    // STRH R1, [R1], #2  (0xE0C1_10B2)
    g.bus.write32(0x0300_0000, 0xE480_0004);
    g.bus.write32(0x0300_0004, 0xE0C1_10B2);
    g.cpu.branch_arm(0x0300_0000, &mut g.bus);
    g.cpu.gpr[0] = 0x0200_0100;
    g.cpu.gpr[1] = 0x0200_0200;

    g.step();
    g.step();
    assert_eq!(g.cpu.gpr[0], 0x0200_0104);
    assert_eq!(g.bus.read32(0x0200_0100), 0x0200_0100, "STR R0, [R0], #4 stores pre-writeback R0");
    assert_eq!(g.cpu.gpr[1], 0x0200_0202);
    assert_eq!(g.bus.read16(0x0200_0200), 0x0200, "STRH R1, [R1], #2 stores pre-writeback R1");
}

#[test]
fn dispstat_write_immediately_evaluates_vcount_match_and_irq() {
    let mut g = Gba::new();
    g.bus.ppu.vcount = 42;
    g.bus.ppu.dispstat = 0; // LYC = 0 -> no match
    g.bus.write16(0x0400_0004, (42 << 8) | (1 << 5)); // LYC = 42 + VCount IRQ enable
    assert_ne!(g.bus.ppu.dispstat & (1 << 2), 0, "V-Counter match bit set immediately");
    assert_ne!(g.bus.irq.flags & IRQ_VCOUNT, 0, "IRQ_VCOUNT raised on rising match");
}

#[test]
fn backdrop_never_alpha_blends_with_itself_and_screenblock_wraps_in_bg_vram() {
    let mut g = Gba::new();
    // Mode 0, BG0 enabled at screen_base 31 (0xF800), 512x256 (size=1), hofs=260 -> wraps to screenblock 0 (0x0000)
    g.bus.ppu.dispcnt = 1 << 8;
    g.bus.ppu.bgcnt[0] = (31 << 8) | (1 << 14);
    g.bus.ppu.bghofs[0] = 260;
    // Put non-zero garbage in OBJ VRAM at 0x10000; screenblock wrap must read 0x0000 (empty), NOT 0x10000!
    g.bus.write16(0x0601_0000, 0x0001);
    g.bus.write16(0x0500_0000, 0x001F); // Backdrop = pure red (31)

    // Alpha blend with ALL bits in 1st & 2nd target, EVA = 4, EVB = 4 (would halve color if BD blended with itself!)
    g.bus.ppu.bldcnt = 0x3F3F | (1 << 6);
    g.bus.ppu.bldalpha = 4 | (4 << 8);

    g.bus.ppu.render_scanline(0);
    assert_eq!(g.bus.ppu.fb[0], 0x001F, "Backdrop stays unblended when no foreground pixel is above it");
}

#[test]
fn malformed_huffman_stream_with_no_leaves_terminates_cleanly() {
    let mut g = Gba::new();
    // Header: 8-bit Huffman (0x28), output length = 64 bytes; tree nodes all 0x00 (never a leaf!)
    g.bus.write32(0x0200_0000, 0x28 | (64 << 8));
    g.bus.write32(0x0300_0000, 0xEF13_0000); // SWI 0x13 HuffUnComp
    g.cpu.gpr[0] = 0x0200_0000;
    g.cpu.gpr[1] = 0x0200_1000;
    g.cpu.branch_arm(0x0300_0000, &mut g.bus);

    let mut steps = 0;
    while g.cpu.next_exec_pc() != 0x0300_0004 && steps < 32 {
        g.step();
        steps += 1;
    }
    assert_eq!(g.cpu.next_exec_pc(), 0x0300_0004, "returned cleanly without hanging");
}

#[test]
fn sprites_8bpp_2d_mapping_renders_correctly() {
    let mut g = Gba::new();
    g.bus.ppu.dispcnt = 1 << 12; // Mode 0, OBJ enabled, 2D mapping
    g.bus.write16(0x0500_0200 + 200 * 2, 0x03E0); // OBJ pal[200] = pure green
    // 16x16 8bpp sprite at (10, 5), base tile 2:
    // Row 1 of tiles (ty=1, py=8) in 2D mode is at tile (2 + 32) = 34 -> 0x06010000 + 34 * 32
    g.bus.write16(0x0601_0000 + 34 * 32, 200); // pixel (0, 8) = color 200
    g.bus.write16(0x0700_0000, 5 | (1 << 13));  // y=5, 8bpp, square
    g.bus.write16(0x0700_0002, 10 | (1 << 14)); // x=10, size=1 (16x16)
    g.bus.write16(0x0700_0004, 2);              // base tile 2

    g.bus.ppu.render_scanline(5 + 8);
    assert_eq!(g.bus.ppu.fb[13 * 240 + 10], 0x03E0);
}

#[test]
fn mutated_save_states_that_load_still_run_frames_without_panicking() {
    let mut g = Gba::new();
    g.bus.write32(0x0300_0000, 0xEAFF_FFFE);
    g.cpu.branch_arm(0x0300_0000, &mut g.bus);
    g.run_frame();
    let base = g.save_state();

    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut loaded_count = 0usize;
    for _ in 0..250 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let mut mutated = base.clone();
        // Mutate bytes past the header/tags so some states still pass tag validation with wild field values
        let idx = 16 + (seed as usize % (mutated.len() - 20));
        mutated[idx] ^= ((seed >> 8) as u8).max(1);
        if g.load_state(&mutated).is_ok() {
            loaded_count += 1;
            g.run_frame();
        }
    }
    assert!(loaded_count > 0);
}
