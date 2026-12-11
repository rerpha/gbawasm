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
fn bios_arctan_affine_and_midikey2freq_match_real_hardware_bit_for_bit() {
    let mut g = Gba::new();
    // Write all 4 SWI instructions upfront before filling the 3-stage ARM pipeline!
    g.bus.write32(0x0300_0000, 0xEF09_0000); // SWI 0x09 ArcTan
    g.bus.write32(0x0300_0004, 0xEF0A_0000); // SWI 0x0A ArcTan2
    g.bus.write32(0x0300_0008, 0xEF0E_0000); // SWI 0x0E BgAffineSet
    g.bus.write32(0x0300_000C, 0xEF1F_0000); // SWI 0x1F MidiKey2Freq
    g.cpu.branch_arm(0x0300_0000, &mut g.bus);

    // ArcTan(0xFEDCBA98) == 0xFFFFE024; ArcTan2(0xFEDCBA98, 0x12345678) == 0x00003FFF
    g.cpu.gpr[0] = 0xFEDC_BA98;
    while g.cpu.next_exec_pc() != 0x0300_0004 {
        g.step();
    }
    assert_eq!(g.cpu.gpr[0], 0xFFFF_E024);

    g.cpu.gpr[0] = 0xFEDC_BA98;
    g.cpu.gpr[1] = 0x1234_5678;
    while g.cpu.next_exec_pc() != 0x0300_0008 {
        g.step();
    }
    assert_eq!(g.cpu.gpr[0], 0x0000_3FFF);

    // BgAffineSet ($0E): ox=0x20000, oy=0x20000, dx=0x78, dy=0x50, sx=0x100, sy=0x100, angle=0x1234
    let src = 0x0200_0000u32;
    let dst = 0x0200_0100u32;
    g.bus.write32(src, 0x0002_0000);
    g.bus.write32(src + 4, 0x0002_0000);
    g.bus.write16(src + 8, 0x0078);
    g.bus.write16(src + 10, 0x0050);
    g.bus.write16(src + 12, 0x0100);
    g.bus.write16(src + 14, 0x0100);
    g.bus.write16(src + 16, 0x1234);
    g.cpu.gpr[0] = src;
    g.cpu.gpr[1] = dst;
    g.cpu.gpr[2] = 1;
    while g.cpu.next_exec_pc() != 0x0300_000C {
        g.step();
    }
    assert_eq!(g.bus.read16(dst), 0x00E7);
    assert_eq!(g.bus.read16(dst + 2), 0xFF93);
    assert_eq!(g.bus.read16(dst + 4), 0x006D);
    assert_eq!(g.bus.read16(dst + 6), 0x00E7);
    assert_eq!(g.bus.read32(dst + 8), 0x0001_B5C8);
    assert_eq!(g.bus.read32(dst + 12), 0x0001_84B8);

    // MidiKey2Freq ($1F): wave=0x8000, mk=48, fp=0 -> 0x10
    g.bus.write32(0x0200_0204, 0x0000_8000);
    g.cpu.gpr[0] = 0x0200_0200;
    g.cpu.gpr[1] = 48;
    g.cpu.gpr[2] = 0;
    while g.cpu.next_exec_pc() != 0x0300_0010 {
        g.step();
    }
    assert_eq!(g.cpu.gpr[0], 0x0000_0010);
}

#[test]
fn byte_writes_to_write_only_io_preserve_other_byte_and_dma_self_disable_stops() {
    let mut g = Gba::new();
    g.bus.open_bus = 0xDEAD_BEEF;
    g.bus.write16(0x0400_0040, 0x10F0); // WIN0H: x1=0x10, x2=0xF0
    g.bus.write8(0x0400_0041, 0x28);    // Update only x1 via STRB -> x2 must remain 0xF0!
    assert_eq!(g.bus.ppu.winh[0], 0x28F0);

    // DMA0 writing 0x0000 to its own DMA0CNT_H (0x040000BA) stops immediately without copying subsequent halfwords
    g.bus.write16(0x0200_0000, 0x0000); // Will disable DMA0CNT_H
    g.bus.write16(0x0200_0002, 0x9999); // Would overwrite 0x040000BC if DMA didn't stop!
    g.bus.write32(0x0400_00BC, 0x0200_1234); // DMA1SAD sentinel
    g.bus.write32(0x0400_00B0, 0x0200_0000); // DMA0SAD
    g.bus.write32(0x0400_00B4, 0x0400_00BA); // DMA0DAD = DMA0CNT_H
    g.bus.write16(0x0400_00B8, 2);           // 2 halfwords
    g.bus.write16(0x0400_00BA, 0x8000);      // Enable DMA0 Immediate
    g.bus.step_dma();
    assert_eq!(g.bus.dma.ch[1].sad, 0x0200_1234, "DMA0 stopped immediately after disabling itself");
}

#[test]
fn greenswap_bitmap_vram_mirror_haltcnt_protection_and_rom_dma_increment() {
    let mut g = Gba::new();
    let mut rom = vec![0u8; 0x200];
    rom[0x100..0x108].copy_from_slice(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
    g.load_rom(&rom, false, false).unwrap();

    // 1. HALTCNT and POSTFLG writes outside BIOS (PC >= 0x4000) are ignored; POSTFLG bit 0 is set-once
    g.bus.cpu_pc = 0x0800_0000;
    g.bus.write8(0x0400_0301, 0x00);
    assert!(!g.bus.irq.halted, "HALTCNT write from user ROM is ignored");
    g.bus.cpu_pc = 0x0000_0100;
    g.bus.write8(0x0400_0300, 0x00);
    assert_eq!(g.bus.irq.postflg, 1, "POSTFLG bit 0 cannot be cleared back to 0");

    // 2. Bitmap mode VRAM mirror: 0x06018000..0x0601BFFF is unmapped in Mode 3, mapped in Mode 0
    g.bus.ppu.dispcnt = 0;
    g.bus.write16(0x0601_0000, 0x1234);
    assert_eq!(g.bus.read16(0x0601_8000), 0x1234);
    g.bus.ppu.dispcnt = 3 | (1 << 10);
    assert_eq!(g.bus.read16(0x0601_8000), 0x0000, "unmapped in bitmap mode");
    g.bus.write16(0x0601_8000, 0x5678);
    assert_eq!(g.bus.read16(0x0601_0000), 0x1234, "bitmap-mode write to 0x06018000 discarded");

    // 3. GREENSWAP swaps 5-bit green channel between even/odd pixels
    g.bus.write16(0x0600_0000, 0x03E0); // x=0: pure green
    g.bus.write16(0x0600_0002, 0x001F); // x=1: pure red
    g.bus.write16(0x0400_0002, 1);      // GREENSWAP = 1
    g.bus.ppu.render_scanline(0);
    assert_eq!(g.bus.ppu.fb[0], 0x0000);
    assert_eq!(g.bus.ppu.fb[1], 0x03FF);

    // 4. Game Pak ROM DMA always increments source even when src_ctrl == Fixed (2)
    g.bus.write32(0x0400_00D4, 0x0800_0100);
    g.bus.write32(0x0400_00D8, 0x0200_0000);
    g.bus.write16(0x0400_00DC, 2);
    g.bus.write16(0x0400_00DE, 0x8400 | (2 << 7)); // Enable, 32-bit, src_ctrl=2 (Fixed)
    g.bus.step_dma();
    assert_eq!(g.bus.read32(0x0200_0000), 0x4433_2211);
    assert_eq!(g.bus.read32(0x0200_0004), 0x8877_6655, "ROM DMA incremented despite Fixed src_ctrl");

    // 5. Thumb 0xDExx triggers Undefined Instruction exception (returns cleanly via free BIOS 0x04 vector)
    g.bus.write16(0x0300_0000, 0xDE00);
    g.bus.write16(0x0300_0002, 0x2042); // MOV R0, #0x42
    g.cpu.branch_thumb(0x0300_0000, &mut g.bus);
    g.step(); // 0xDE00 -> UND vector 0x04
    g.step(); // 0x04: MOVS PC, LR -> back to Thumb 0x03000002
    g.step(); // MOV R0, #0x42
    assert_eq!(g.cpu.gpr[0], 0x42);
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
