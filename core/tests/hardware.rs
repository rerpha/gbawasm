//! Hardware peripheral tests: BIOS SWIs, DMA, Timers, APU DirectSound + PSG,
//! Cartridge SRAM / Flash 64K & 128K / EEPROM 512B & 8K / GPIO RTC, and BIOS protection.

use gbawasm_core::cart::{SaveType, EEPROM_512B, EEPROM_8K, FLASH_128K};
use gbawasm_core::Gba;

#[test]
fn bios_math_and_decompression_swis() {
    let mut g = Gba::new();
    // Put ARM SWI calls in IWRAM: Div(-100, 7), Sqrt(14400), GetBiosChecksum, LZ77UnCompWram, RLUnCompVram
    let code: &[u32] = &[
        0xEF06_0000, // SWI 0x06 Div
        0xE1A0_4000, // MOV R4, R0 (-14)
        0xE1A0_5001, // MOV R5, R1 (-2)
        0xE1A0_6003, // MOV R6, R3 (14)
        0xE3A0_0C38, // MOV R0, #0x3800
        0xE280_0040, // ADD R0, R0, #0x40 -> 14400
        0xEF08_0000, // SWI 0x08 Sqrt -> 120
        0xE1A0_7000, // MOV R7, R0
        0xEF0D_0000, // SWI 0x0D GetBiosChecksum -> 0xBAAE187F
    ];
    for (i, &w) in code.iter().enumerate() {
        g.bus.write32(0x0300_0000 + i as u32 * 4, w);
    }
    g.cpu.branch_arm(0x0300_0000, &mut g.bus);
    g.cpu.gpr[0] = (-100i32) as u32;
    g.cpu.gpr[1] = 7;

    while g.cpu.next_exec_pc() != 0x0300_0000 + (code.len() as u32) * 4 {
        g.step();
    }
    assert_eq!(g.cpu.gpr[4] as i32, -14);
    assert_eq!(g.cpu.gpr[5] as i32, -2);
    assert_eq!(g.cpu.gpr[6], 14);
    assert_eq!(g.cpu.gpr[7], 120);
    assert_eq!(g.cpu.gpr[0], 0xBAAE_187F);
    // Reading BIOS from user code returns post-SWI latch, not raw BIOS vectors
    assert_eq!(g.bus.read32(0x0000_0000), 0xE3A0_2004);

    // LZ77 decompress "ABCDABCDABCD" (header: 0x10 | (12 << 8), flags 0b0000_1000 -> 4 literals 'A'..'D', 1 ref len=8 disp=4)
    let lz: &[u8] = &[0x10, 12, 0, 0, 0x08, b'A', b'B', b'C', b'D', 0x50, 0x03, 0];
    for (i, &b) in lz.iter().enumerate() {
        g.bus.write8(0x0200_0000 + i as u32, b);
    }
    g.bus.write32(0x0300_0100, 0xEF11_0000); // SWI 0x11 LZ77UnCompWram
    g.cpu.gpr[0] = 0x0200_0000;
    g.cpu.gpr[1] = 0x0200_1000;
    g.cpu.branch_arm(0x0300_0100, &mut g.bus);
    while g.cpu.next_exec_pc() != 0x0300_0104 {
        g.step();
    }
    let got: Vec<u8> = (0..12).map(|i| g.bus.read8(0x0200_1000 + i)).collect();
    assert_eq!(&got, b"ABCDABCDABCD");
}

#[test]
fn timers_cascade_and_directsound_fifo_dma() {
    let mut g = Gba::new();
    // Enable master sound, DSA 100% L+R on Timer 0
    g.bus.write16(0x0400_0084, 0x0080);
    g.bus.write16(0x0400_0082, (1 << 2) | (1 << 8) | (1 << 9));

    // Put 4096 bytes of non-zero PCM samples in EWRAM and configure DMA1 Special (FIFO A)
    for i in 0..4096u32 {
        g.bus.write8(0x0200_0000 + i, if (i & 16) != 0 { 60 } else { -60i8 as u8 });
    }
    g.bus.write32(0x0400_00BC, 0x0200_0000); // DMA1SAD
    g.bus.write32(0x0400_00C0, 0x0400_00A0); // DMA1DAD = FIFO_A
    g.bus.write16(0x0400_00C6, (1 << 15) | (3 << 12) | (1 << 9) | (1 << 10)); // Enable, Special, Repeat, 32-bit

    // Timer 0 reload 0xFF80 (period 128 cycles), Timer 1 cascade!
    g.bus.write16(0x0400_0100, 0xFF80);
    g.bus.write16(0x0400_0102, 0x0080);
    g.bus.write16(0x0400_0104, 0x0000);
    g.bus.write16(0x0400_0106, 0x0084); // Cascade + Enable

    // Run 2 frames (first reaches VBlank at line 160; second is a full 228-line frame = 2194 overflows)
    g.bus.write32(0x0300_0000, 0xEAFF_FFFE); // B .
    g.cpu.branch_arm(0x0300_0000, &mut g.bus);
    g.run_frame();
    g.bus.apu.output.clear();
    g.run_frame();

    assert!(g.bus.timers.read_cnt_l(1) > 3500, "Timer 1 counted Timer 0 overflows via cascade");
    let mut audio = vec![];
    g.take_audio(&mut audio);
    assert!(audio.len() >= 1400, "generated ~738 stereo frames (~1476 samples)");
    assert!(audio.iter().any(|&s| s != 0), "DirectSound FIFO DMA produced audible PCM output");
}

#[test]
fn flash_128k_bank_switch_sector_erase_and_chip_id() {
    let mut rom = vec![0u8; 0x200];
    rom[0x100..0x10C].copy_from_slice(b"FLASH1M_V103");
    let mut g = Gba::new();
    g.load_rom(&rom, false, false).unwrap();
    assert_eq!(g.bus.cart.save_type, SaveType::Flash128K);

    let cmd = |g: &mut Gba, c: u8| {
        g.bus.write8(0x0E00_5555, 0xAA);
        g.bus.write8(0x0E00_2AAA, 0x55);
        g.bus.write8(0x0E00_5555, c);
    };

    // Chip ID
    cmd(&mut g, 0x90);
    assert_eq!((g.bus.read8(0x0E00_0000), g.bus.read8(0x0E00_0001)), (0x62, 0x13));
    cmd(&mut g, 0xF0);

    // Program byte 0x42 in bank 0, and 0x99 in bank 1
    cmd(&mut g, 0xA0);
    g.bus.write8(0x0E00_0123, 0x42);
    cmd(&mut g, 0xB0);
    g.bus.write8(0x0E00_0000, 1);
    cmd(&mut g, 0xA0);
    g.bus.write8(0x0E00_0123, 0x99);

    assert_eq!(g.bus.read8(0x0E00_0123), 0x99);
    cmd(&mut g, 0xB0);
    g.bus.write8(0x0E00_0000, 0);
    assert_eq!(g.bus.read8(0x0E00_0123), 0x42);

    // 4 KiB sector erase on bank 0 clears 0x0123 back to 0xFF while bank 1 keeps 0x99
    cmd(&mut g, 0x80);
    g.bus.write8(0x0E00_5555, 0xAA);
    g.bus.write8(0x0E00_2AAA, 0x55);
    g.bus.write8(0x0E00_0000, 0x30);
    assert_eq!(g.bus.read8(0x0E00_0123), 0xFF);
    assert_eq!(g.save_data().unwrap().len(), FLASH_128K);
    assert_eq!(g.save_data().unwrap()[0x10123], 0x99);
}

#[test]
fn eeprom_512b_and_8k_dma3_bitstream_roundtrip() {
    for &(total_addr_bits, expected_type, expected_len) in &[(6usize, SaveType::Eeprom512B, EEPROM_512B), (14, SaveType::Eeprom8K, EEPROM_8K)] {
        let mut rom = vec![0u8; 0x200];
        rom[0x100..0x10B].copy_from_slice(b"EEPROM_V124");
        let mut g = Gba::new();
        g.load_rom(&rom, false, false).unwrap();

        let block_addr = 5usize;
        let payload: u64 = 0xDEAD_BEEF_CAFE_1234;
        // Build write packet in EWRAM: [1, 0, addr (MSB..LSB), 64 data bits (MSB..LSB), 0]
        let mut pos = 0u32;
        let mut push = |bit: u16| {
            g.bus.write16(0x0200_0000 + pos * 2, bit);
            pos += 1;
        };
        push(1);
        push(0);
        for b in (0..total_addr_bits).rev() {
            push(((block_addr >> b) & 1) as u16);
        }
        for b in (0..64).rev() {
            push(((payload >> b) & 1) as u16);
        }
        push(0);

        // DMA3 write to 0x0D000000
        g.bus.write32(0x0400_00D4, 0x0200_0000);
        g.bus.write32(0x0400_00D8, 0x0D00_0000);
        g.bus.write16(0x0400_00DC, pos as u16);
        g.bus.write16(0x0400_00DE, 0x8000);
        g.bus.step_dma();
        assert_eq!(g.bus.cart.save_type, expected_type);
        assert_eq!(g.save_data().unwrap().len(), expected_len);

        // Build read-address packet: [1, 1, addr (MSB..LSB), 0]
        pos = 0;
        let mut push_r = |bit: u16| {
            g.bus.write16(0x0200_1000 + pos * 2, bit);
            pos += 1;
        };
        push_r(1);
        push_r(1);
        for b in (0..total_addr_bits).rev() {
            push_r(((block_addr >> b) & 1) as u16);
        }
        push_r(0);

        g.bus.write32(0x0400_00D4, 0x0200_1000);
        g.bus.write32(0x0400_00D8, 0x0D00_0000);
        g.bus.write16(0x0400_00DC, pos as u16);
        g.bus.write16(0x0400_00DE, 0x8000);
        g.bus.step_dma();

        // DMA3 read 68 halfwords from 0x0D000000 -> 0x02002000
        g.bus.write32(0x0400_00D4, 0x0D00_0000);
        g.bus.write32(0x0400_00D8, 0x0200_2000);
        g.bus.write16(0x0400_00DC, 68);
        g.bus.write16(0x0400_00DE, 0x8000);
        g.bus.step_dma();

        let mut read_back = 0u64;
        for i in 4..68 {
            let bit = (g.bus.read16(0x0200_2000 + i * 2) & 1) as u64;
            read_back = (read_back << 1) | bit;
        }
        assert_eq!(read_back, payload);
    }
}

#[test]
fn gpio_rtc_reads_bcd_time() {
    let mut g = Gba::new();
    g.load_rom(&vec![0u8; 0x200], false, false).unwrap();
    g.bus.cart.rtc.hour = 19;
    g.bus.cart.rtc.minute = 45;
    g.bus.cart.rtc.second = 38;

    // Enable GPIO read/write, CS+SCK out, SIO out first
    g.bus.write16(0x0800_00C8, 1);
    g.bus.write16(0x0800_00C6, 0b0111);
    g.bus.write16(0x0800_00C4, 0); // CS low

    // Send command 0x67 (reg 3 = time, read = 1) MSB-first -> reversed LSB-first = 0x67.reverse_bits()
    let wire = 0x67u8.reverse_bits();
    for b in 0..8 {
        let sio = ((wire >> b) & 1) as u16;
        g.bus.write16(0x0800_00C4, 4 | (sio << 1));     // CS=1, SCK=0
        g.bus.write16(0x0800_00C4, 4 | (sio << 1) | 1); // CS=1, SCK=1 (rising)
    }

    // Switch SIO to input (dir = 0b0101) and clock out 3 BCD bytes
    g.bus.write16(0x0800_00C6, 0b0101);
    let mut bytes = [0u8; 3];
    for byte in &mut bytes {
        let mut v = 0u8;
        for b in 0..8 {
            g.bus.write16(0x0800_00C4, 4);     // SCK=0
            g.bus.write16(0x0800_00C4, 4 | 1); // SCK=1
            let bit = ((g.bus.read16(0x0800_00C4) >> 1) & 1) as u8;
            v |= bit << b;
        }
        *byte = v;
    }
    assert_eq!(bytes, [0x19, 0x45, 0x38]);
}
