//! gbawasm-run: headless GBA emulator runner for automated testing and debugging.
//!
//!   gbawasm-run --rom FILE [--bios BIOS] [--sav SAV] [--frames N]
//!               [--screen OUT.png] [--wav OUT.wav] [--lcd]
//!               [--input MASK@FROM-TO[;...]] [--pixel X,Y[;...]] [--peek ADDR:WORDS]

use gbawasm_core::Gba;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn save_png(path: &str, w: u32, h: u32, rgba: &[u8]) {
    let f = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn write_wav(path: &str, samples: &[i16]) {
    let data = samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&44_100u32.to_le_bytes());
    w.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    w.extend_from_slice(&4u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, w).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut gba = Gba::new();
    gba.lcd_color = args.iter().any(|a| a == "--lcd");

    let boot_bios = args.iter().any(|a| a == "--boot-bios");
    if let Some(bios_path) = arg(&args, "--bios") {
        gba.load_bios(&std::fs::read(bios_path).expect("read bios")).expect("bad bios");
    }
    if let Some(rom_path) = arg(&args, "--rom") {
        let mb = rom_path.to_ascii_lowercase().ends_with(".mb");
        let rom = std::fs::read(&rom_path).expect("read rom");
        gba.load_rom(&rom, mb, boot_bios).expect("bad rom");
    } else if boot_bios {
        gba.boot_bios_only();
    } else {
        eprintln!("Usage: gbawasm-run --rom FILE [--frames N] [--screen OUT.png] [--wav OUT.wav]");
        std::process::exit(1);
    }

    if let Some(sav_path) = arg(&args, "--sav") {
        if let Ok(sav) = std::fs::read(&sav_path) {
            gba.load_save_data(&sav).expect("bad .sav");
        }
    }

    let frames: u64 = arg(&args, "--frames").map(|f| f.parse().unwrap()).unwrap_or(120);
    let inputs: Vec<(u16, u64, u64)> = arg(&args, "--input")
        .map(|spec| {
            spec.split(';')
                .map(|item| {
                    let (mask, range) = item.split_once('@').expect("--input MASK@FROM-TO");
                    let (a, b) = range.split_once('-').expect("--input MASK@FROM-TO");
                    (u16::from_str_radix(mask.trim_start_matches("0x"), 16).expect("hex mask"), a.parse().unwrap(), b.parse().unwrap())
                })
                .collect()
        })
        .unwrap_or_default();

    let wav = arg(&args, "--wav");
    let mut audio = vec![];
    let mut printed = 0usize;

    for f in 0..frames {
        if !inputs.is_empty() {
            let mask = inputs.iter().filter(|(_, a, b)| (*a..=*b).contains(&f)).fold(0, |m, (k, _, _)| m | k);
            gba.set_buttons(mask);
        }
        gba.run_frame();
        if wav.is_some() {
            gba.take_audio(&mut audio);
        } else {
            gba.bus.apu.output.clear();
        }
        if gba.bus.tty.len() > printed {
            print!("{}", &gba.bus.tty[printed..]);
            printed = gba.bus.tty.len();
        }
    }

    eprintln!(
        "[gbawasm-run] {} frames, {} instructions, pc={:08x}, unmapped io={}",
        frames,
        gba.cpu.instructions,
        gba.cpu.next_exec_pc(),
        gba.bus.unhandled_io
    );

    if let Some(spec) = arg(&args, "--peek") {
        let (a, n) = spec.split_once(':').expect("--peek ADDR:WORDS");
        let a = u32::from_str_radix(a.trim_start_matches("0x"), 16).expect("hex address");
        let n: u32 = n.parse().expect("word count");
        for k in 0..n {
            if k % 8 == 0 {
                print!("\n{:08x}:", a + 4 * k);
            }
            print!(" {:08x}", gba.bus.read32(a + 4 * k));
        }
        println!();
    }

    if let Some(spec) = arg(&args, "--pixel") {
        let mut buf = vec![];
        let (w, _) = gba.render(&mut buf);
        for pt in spec.split(';') {
            let (x, y) = pt.split_once(',').expect("--pixel X,Y");
            let (x, y): (usize, usize) = (x.parse().unwrap(), y.parse().unwrap());
            let i = (y * w as usize + x) * 4;
            println!("pixel {},{} = {:02x}{:02x}{:02x}", x, y, buf[i], buf[i + 1], buf[i + 2]);
        }
    }

    if let Some(out) = arg(&args, "--screen") {
        let mut buf = vec![];
        let (w, h) = gba.render(&mut buf);
        save_png(&out, w, h, &buf);
    }

    if let Some(path) = wav {
        write_wav(&path, &audio);
    }
}
