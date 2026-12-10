//! Comprehensive ARM7TDMI CPU tests: ARM, Thumb, barrel shifter, multiplies,
//! misaligned loads, block transfers, banked modes, and interworking.

use gbawasm_core::cpu::{FLAG_C, FLAG_N, FLAG_T, FLAG_V, FLAG_Z, MODE_FIQ, MODE_IRQ, MODE_SVC, MODE_SYS, MODE_USR};
use gbawasm_core::Gba;

fn boot_iwram_arm(words: &[u32]) -> Gba {
    let mut g = Gba::new();
    for (i, &w) in words.iter().enumerate() {
        g.bus.write32(0x0300_0000 + (i as u32) * 4, w);
    }
    g.cpu.branch_arm(0x0300_0000, &mut g.bus);
    g
}

fn boot_iwram_thumb(halfwords: &[u16]) -> Gba {
    let mut g = Gba::new();
    for (i, &h) in halfwords.iter().enumerate() {
        g.bus.write16(0x0300_0000 + (i as u32) * 2, h);
    }
    g.cpu.branch_thumb(0x0300_0000, &mut g.bus);
    g
}

#[test]
fn arm_alu_flags_and_barrel_shifter() {
    let mut g = boot_iwram_arm(&[
        0xE3A0_0001, // MOV R0, #1
        0xE3E0_1000, // MVN R1, #0         -> 0xFFFFFFFF
        0xE090_2001, // ADDS R2, R0, R1    -> 0, Z=1, C=1, V=0
        0xE3A0_3102, // MOV R3, #0x80000000
        0xE093_4003, // ADDS R4, R3, R3    -> 0, Z=1, C=1, V=1
        0xE1B0_5063, // MOVS R5, R3, RRX   -> 0xC0000000, C=0 (since C was 1)
        0xE1B0_6023, // MOVS R6, R3, LSR #32 -> 0, C=1 (LSR #0 encoding == LSR #32)
        0xE1B0_7043, // MOVS R7, R3, ASR #32 -> 0xFFFFFFFF, C=1 (ASR #0 == ASR #32)
    ]);
    g.step();
    g.step();
    g.step();
    assert_eq!(g.cpu.gpr[2], 0);
    assert_eq!(g.cpu.cpsr & (FLAG_N | FLAG_Z | FLAG_C | FLAG_V), FLAG_Z | FLAG_C);

    g.step();
    g.step();
    assert_eq!(g.cpu.gpr[4], 0);
    assert_eq!(g.cpu.cpsr & (FLAG_N | FLAG_Z | FLAG_C | FLAG_V), FLAG_Z | FLAG_C | FLAG_V);

    g.step();
    assert_eq!(g.cpu.gpr[5], 0xC000_0000);
    assert_eq!(g.cpu.cpsr & FLAG_C, 0);

    g.step();
    assert_eq!(g.cpu.gpr[6], 0);
    assert_ne!(g.cpu.cpsr & FLAG_C, 0);

    g.step();
    assert_eq!(g.cpu.gpr[7], 0xFFFF_FFFF);
    assert_ne!(g.cpu.cpsr & FLAG_C, 0);
}

#[test]
fn arm_register_shifts_and_pc_offset() {
    // Register-shifted DP instructions see R15 as PC + 12 rather than PC + 8
    let mut g = boot_iwram_arm(&[
        0xE3A0_1000, // 0x00: MOV R1, #0
        0xE1A0_000F, // 0x04: MOV R0, PC           -> 0x0300000C (0x04 + 8)
        0xE1A0_211F, // 0x08: MOV R2, PC, LSL R1   -> 0x03000014 (0x08 + 12)
        0xE3A0_3020, // 0x0C: MOV R3, #32
        0xE3A0_4001, // 0x10: MOV R4, #1
        0xE1B0_5314, // 0x14: MOVS R5, R4, LSL R3  -> 0, C=1 (bit 0 shifted out)
    ]);
    for _ in 0..6 {
        g.step();
    }
    assert_eq!(g.cpu.gpr[0], 0x0300_000C);
    assert_eq!(g.cpu.gpr[2], 0x0300_0014);
    assert_eq!(g.cpu.gpr[5], 0);
    assert_ne!(g.cpu.cpsr & FLAG_C, 0);
}

#[test]
fn arm_multiplies_and_64bit_mac() {
    let mut g = boot_iwram_arm(&[
        0xE002_0190, // MUL R2, R0, R1
        0xE023_2190, // MLA R3, R0, R1, R2
        0xE085_4190, // UMULL R4, R5, R0, R1
        0xE0C7_6190, // SMULL R6, R7, R0, R1
        0xE0E7_6190, // SMLAL R6, R7, R0, R1
    ]);
    g.cpu.gpr[0] = (-3i32) as u32;
    g.cpu.gpr[1] = 7;
    for _ in 0..5 {
        g.step();
    }
    assert_eq!(g.cpu.gpr[2], (-21i32) as u32);
    assert_eq!(g.cpu.gpr[3], (-42i32) as u32);
    let uprod = (0xFFFF_FFFDu64) * 7u64;
    assert_eq!(((g.cpu.gpr[5] as u64) << 32) | g.cpu.gpr[4] as u64, uprod);
    let sprod2 = (-21i64) * 2;
    assert_eq!((((g.cpu.gpr[7] as u64) << 32) | g.cpu.gpr[6] as u64) as i64, sprod2);
}

#[test]
fn arm_misaligned_loads_and_swp() {
    // ARM7TDMI hardware quirks:
    // - Misaligned LDR rotates word right by (addr & 3)*8
    // - Misaligned LDRH rotates halfword right by 8 across 32 bits
    // - Misaligned LDRSH sign-extends only the addressed byte!
    let mut g = boot_iwram_arm(&[
        0xE590_1001, // LDR R1, [R0, #1]
        0xE1D0_20B1, // LDRH R2, [R0, #1]
        0xE1D0_30F1, // LDRSH R3, [R0, #1]
        0xE100_4095, // SWP R4, R5, [R0]
    ]);
    g.cpu.gpr[0] = 0x0300_0100;
    g.cpu.gpr[5] = 0xCAFE_BABE;
    g.bus.write32(0x0300_0100, 0x1284_5678);
    for _ in 0..4 {
        g.step();
    }
    assert_eq!(g.cpu.gpr[1], 0x7812_8456);
    assert_eq!(g.cpu.gpr[2], 0x7800_0056); // 0x5678 ROR 8
    assert_eq!(g.cpu.gpr[3], 0x0000_0056); // byte at +1 is 0x56 (positive)

    // Negative byte at odd address for LDRSH
    let mut g2 = boot_iwram_arm(&[0xE1D0_30F3]); // LDRSH R3, [R0, #3]
    g2.cpu.gpr[0] = 0x0300_0100;
    g2.bus.write32(0x0300_0100, 0x8012_3456);
    g2.step();
    assert_eq!(g2.cpu.gpr[3], 0xFFFF_FF80);
    assert_eq!(g.cpu.gpr[4], 0x1284_5678);
    assert_eq!(g.bus.read32(0x0300_0100), 0xCAFE_BABE);
}

#[test]
fn arm_ldm_stm_quirks_and_banked_modes() {
    let mut g = boot_iwram_arm(&[
        // STMIA R0!, {R0, R1} -> R0 is first in list: stores OLD R0
        0xE8A0_0003,
        // STMIA R2!, {R1, R2} -> R2 is NOT first in list: stores NEW R2 (old + 8)
        0xE8A2_0006,
        // Empty rlist STMIA R3!, {}: stores PC+12 and advances R3 by 0x40
        0xE8A3_0000,
    ]);
    g.cpu.gpr[0] = 0x0300_0200;
    g.cpu.gpr[1] = 0xAAAA_BBBB;
    g.cpu.gpr[2] = 0x0300_0300;
    g.cpu.gpr[3] = 0x0300_0400;
    g.step();
    g.step();
    g.step();
    assert_eq!(g.bus.read32(0x0300_0200), 0x0300_0200);
    assert_eq!(g.bus.read32(0x0300_0304), 0x0300_0308);
    assert_eq!(g.cpu.gpr[3], 0x0300_0440);

    // Banked register isolation across SYS, FIQ, IRQ, SVC, USR
    g.cpu.switch_mode(MODE_SYS);
    g.cpu.gpr[8] = 0x1111;
    g.cpu.gpr[13] = 0x2222;
    g.cpu.switch_mode(MODE_FIQ);
    g.cpu.gpr[8] = 0x8888;
    g.cpu.gpr[13] = 0x9999;
    g.cpu.switch_mode(MODE_IRQ);
    g.cpu.gpr[13] = 0xAAAA;
    assert_eq!(g.cpu.gpr[8], 0x1111, "IRQ shares R8..R12 with USR/SYS");
    g.cpu.switch_mode(MODE_SVC);
    g.cpu.gpr[13] = 0xBBBB;
    g.cpu.switch_mode(MODE_USR);
    assert_eq!((g.cpu.gpr[8], g.cpu.gpr[13]), (0x1111, 0x2222));
    g.cpu.switch_mode(MODE_FIQ);
    assert_eq!((g.cpu.gpr[8], g.cpu.gpr[13]), (0x8888, 0x9999));
}

#[test]
fn thumb_all_formats_bl_and_bx_interworking() {
    // Thumb program exercising MOV/ADD/SUB, ALU MUL, PUSH/POP, BL subroutine, SP-rel, and BX back to ARM
    let mut g = boot_iwram_thumb(&[
        0x2007, // 0x00: MOV R0, #7
        0x2106, // 0x02: MOV R1, #6
        0x4348, // 0x04: MUL R0, R1          -> R0 = 42
        0xB503, // 0x06: PUSH {R0, R1, LR}
        0xF000, // 0x08: BL +0x10 (target 0x08 + 4 + 8 = 0x14)
        0xF804, // 0x0A: (BL suffix: offset 8)
        0xBD06, // 0x0C: POP {R1, R2, PC}    -> wait: pop R1, R2 without PC = 0xBC06!
        0xBC06, // 0x0E: POP {R1, R2}
        0x4A03, // 0x10: LDR R2, [PC, #12]   -> (0x14 & !2) + 12 = 0x20
        0x4710, // 0x12: BX R2               -> switch to ARM at 0x03000024
        // 0x14: thumb subroutine:
        0x3008, // 0x14: ADD R0, #8          -> R0 = 50
        0x4770, // 0x16: BX LR
        0x0000, // 0x18: pad
        0x0000, // 0x1A: pad
        0x0000, // 0x1C: pad
        0x0000, // 0x1E: pad
    ]);
    // Put literal 0x03000024 at 0x03000020 and an ARM instruction at 0x03000024
    g.bus.write32(0x0300_0020, 0x0300_0024);
    g.bus.write32(0x0300_0024, 0xE280_0064); // ARM: ADD R0, R0, #100 -> 150
    // Fix 0x0C to NOP (MOV R8, R8 = 0x46C0) so only 0x0E pops {R1, R2} and 0x06 pushes {R0, R1} (0xB403)
    g.bus.write16(0x0300_0006, 0xB403);
    g.bus.write16(0x0300_000C, 0x46C0);
    g.cpu.branch_thumb(0x0300_0000, &mut g.bus);

    for _ in 0..13 {
        g.step();
    }
    assert_eq!(g.cpu.cpsr & FLAG_T, 0, "switched back to ARM");
    assert_eq!(g.cpu.gpr[0], 150);
    assert_eq!(g.cpu.gpr[1], 42);
    assert_eq!(g.cpu.gpr[2], 0x0300_0024);
}
