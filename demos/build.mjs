// Builds the standalone Rust GBA homebrew demos (thumbv4t-none-eabi) and
// writes flat .gba ROM images with a valid header checksum and zeroed logo area.
import { execSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const DEMOS = [
  { pkg: 'skyward-drift', title: 'SKYWARDDRIFT', code: 'GWSD' },
  { pkg: 'star-warden',   title: 'STAR WARDEN',  code: 'GWSW' },
];

process.chdir(path.dirname(fileURLToPath(import.meta.url)));
execSync('cargo build --release --workspace', { stdio: 'inherit' });
execSync('cargo clippy --release --workspace -- -D warnings', { stdio: 'inherit' });

for (const { pkg, title, code } of DEMOS) {
  const elf = fs.readFileSync(`target/thumbv4t-none-eabi/release/${pkg}`);
  const rom = elfToGba(elf, title, code);
  fs.writeFileSync(`${pkg}/${pkg}.gba`, rom);
  console.log(`demos/${pkg}/${pkg}.gba: ${rom.length} bytes`);
}

function elfToGba(elf, title, gameCode) {
  const u32 = (o) => elf.readUInt32LE(o);
  const u16 = (o) => elf.readUInt16LE(o);
  if (u32(0) !== 0x464c457f) throw new Error('not an ELF file');
  const phoff = u32(0x1c), phentsize = u16(0x2a), phnum = u16(0x2c);
  const segs = [];
  for (let i = 0; i < phnum; i++) {
    const p = phoff + i * phentsize;
    const type = u32(p), off = u32(p + 4), paddr = u32(p + 12), filesz = u32(p + 16);
    if (type === 1 && filesz > 0 && paddr >= 0x08000000) {
      segs.push({ off, romOff: paddr - 0x08000000, filesz });
    }
  }
  const end = Math.max(0x100, ...segs.map((s) => s.romOff + s.filesz));
  const size = Math.ceil(end / 4) * 4;
  const out = Buffer.alloc(size, 0);
  for (const s of segs) {
    elf.copy(out, s.romOff, s.off, s.off + s.filesz);
  }
  // Fill non-copyrighted header metadata (0x04..0x9F stays all zeros!)
  out.fill(0, 0x04, 0xc0);
  out.write(title.slice(0, 12), 0xa0, 'ascii');
  out.write(gameCode.slice(0, 4), 0xac, 'ascii');
  out.write('00', 0xb0, 'ascii');
  out[0xb2] = 0x96;
  let chk = 0;
  for (let i = 0xa0; i < 0xbd; i++) chk = (chk - out[i]) & 0xff;
  out[0xbd] = (chk - 0x19) & 0xff;
  return out;
}
