// Copies web/static and prebuilt demos into dist/ after wasm-pack builds dist/pkg,
// and content-hashes the .wasm + loader .js so cached builds never mismatch.
import { createHash } from 'node:crypto';
import fs from 'node:fs';

fs.mkdirSync('dist', { recursive: true });
fs.cpSync('web/static', 'dist', { recursive: true });

fs.mkdirSync('dist/demos', { recursive: true });
for (const name of ['skyward-drift', 'star-warden']) {
  fs.copyFileSync(`demos/${name}/${name}.gba`, `dist/demos/${name}.gba`);
}

fs.rmSync('dist/pkg/.gitignore', { force: true });

const wasmBytes = fs.readFileSync('dist/pkg/gbawasm_web_bg.wasm');
const js = fs.readFileSync('dist/pkg/gbawasm_web.js', 'utf8');
const hash = createHash('sha256').update(wasmBytes).update(js).digest('hex').slice(0, 10);
const wasmName = `gbawasm_web_bg-${hash}.wasm`;
const jsName = `gbawasm_web-${hash}.js`;

if (!js.includes("'gbawasm_web_bg.wasm'")) {
  throw new Error('copy-static: wasm loader changed; update renaming');
}
fs.writeFileSync(`dist/pkg/${jsName}`, js.replace("'gbawasm_web_bg.wasm'", `'${wasmName}'`));
fs.renameSync('dist/pkg/gbawasm_web_bg.wasm', `dist/pkg/${wasmName}`);
fs.rmSync('dist/pkg/gbawasm_web.js');

const page = fs.readFileSync('dist/index.html', 'utf8');
if (!page.includes("'./pkg/gbawasm_web.js'")) {
  throw new Error('copy-static: index.html no longer imports ./pkg/gbawasm_web.js');
}
fs.writeFileSync('dist/index.html', page.replace("'./pkg/gbawasm_web.js'", `'./pkg/${jsName}'`));
console.log(`dist/ ready (${(wasmBytes.length / 1024).toFixed(0)} KB wasm). Run: npm run serve`);
