//! Optional real-hardware reference suites (`tools/fetch-test-assets.sh`).
//! Skips cleanly when `test-assets/` has not been downloaded (e.g. in CI).

use std::path::{Path, PathBuf};

use gbawasm_core::Gba;

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("test-assets")
}

fn decode_png_rgb5(path: &Path) -> Vec<[u8; 3]> {
    let decoder = png::Decoder::new(std::fs::File::open(path).expect("open png"));
    let mut reader = decoder.read_info().expect("png info");
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("png frame");
    let bytes = &buf[..info.buffer_size()];
    let mut out = Vec::with_capacity((info.width * info.height) as usize);

    match info.color_type {
        png::ColorType::Rgb => {
            for px in bytes.as_chunks::<3>().0 {
                out.push([px[0] >> 3, px[1] >> 3, px[2] >> 3]);
            }
        }
        png::ColorType::Rgba => {
            for px in bytes.as_chunks::<4>().0 {
                out.push([px[0] >> 3, px[1] >> 3, px[2] >> 3]);
            }
        }
        png::ColorType::Indexed => {
            let pal = reader.info().palette.as_deref().expect("indexed palette");
            for &idx in bytes {
                let o = idx as usize * 3;
                out.push([pal[o] >> 3, pal[o + 1] >> 3, pal[o + 2] >> 3]);
            }
        }
        other => panic!("unsupported reference PNG color type: {:?}", other),
    }
    out
}

#[test]
fn jsmolka_gba_tests_all_suites_pass() {
    let root = assets_dir().join("gba-tests");
    if !root.exists() {
        eprintln!("skipping jsmolka/gba-tests (run tools/fetch-test-assets.sh to download)");
        return;
    }

    const SUITES: &[&str] = &[
        "arm/arm.gba",
        "thumb/thumb.gba",
        "memory/memory.gba",
        "bios/bios.gba",
        "save/none.gba",
        "save/sram.gba",
        "save/flash64.gba",
        "save/flash128.gba",
        "unsafe/unsafe.gba",
    ];

    for rel in SUITES {
        let path = root.join(rel);
        if !path.exists() {
            continue;
        }
        let rom = std::fs::read(&path).unwrap();
        let mut g = Gba::new();
        g.load_rom(&rom, false, false).unwrap();
        for _ in 0..30 {
            g.run_frame();
        }
        assert_eq!(g.cpu.gpr[12], 0, "{} failed on test #{:03}", rel, g.cpu.gpr[12]);
    }
}

#[test]
fn peterlemon_lcd_and_obj_reference_screenshots_match() {
    let root = assets_dir().join("peterlemon");
    if !root.exists() {
        eprintln!("skipping PeterLemon/GBA (run tools/fetch-test-assets.sh to download)");
        return;
    }

    const CASES: &[&str] = &[
        "LCD/BG/BGMode0/BGMode0",
        "LCD/BG/BGMode7/BGMode7",
        "LCD/BG/BGRotZoomMode3/BGRotZoomMode3",
        "LCD/BG/BGRotZoomMode4/BGRotZoomMode4",
        "LCD/BG/BGRotZoomMode5/BGRotZoomMode5",
        "LCD/OBJ/OBJRotZoom4BPP/OBJRotZoom4BPP",
        "LCD/OBJ/OBJRotZoom8BPP/OBJRotZoom8BPP",
    ];

    for base in CASES {
        let gba_path = root.join(format!("{}.gba", base));
        let png_path = root.join(format!("{}.png", base));
        if !gba_path.exists() || !png_path.exists() {
            continue;
        }
        let mut g = Gba::new();
        g.load_rom(&std::fs::read(&gba_path).unwrap(), false, false).unwrap();
        for _ in 0..15 {
            g.run_frame();
        }
        let mut rgba = vec![];
        g.render(&mut rgba);
        let ref_px = decode_png_rgb5(&png_path);
        assert_eq!(ref_px.len(), 240 * 160);
        let diffs = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(&ref_px)
            .filter(|(a, b)| [a[0] >> 3, a[1] >> 3, a[2] >> 3] != **b)
            .count();
        assert_eq!(diffs, 0, "{} differed at {} pixels", base, diffs);
    }
}
