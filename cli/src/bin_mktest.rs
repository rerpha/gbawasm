//! gbawasm-mktest OUT_DIR: writes self-made test ROMs (demo.gba, controller.gba, alu-bench.gba).

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("demo.gba"), gbawasm_cli::testkit::demo_rom()).unwrap();
    std::fs::write(dir.join("controller.gba"), gbawasm_cli::testkit::controller_demo_rom()).unwrap();
    std::fs::write(dir.join("alu-bench.gba"), gbawasm_cli::testkit::alu_bench_rom()).unwrap();
    println!("wrote demo.gba, controller.gba, alu-bench.gba to {}", dir.display());
}
