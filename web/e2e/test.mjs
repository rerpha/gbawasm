// End-to-end browser UI tests driven with Playwright + Chromium.
// Usage: npm run build && npm run test:e2e
import fs from 'node:fs';
import path from 'node:path';
import { start, testFile } from './harness.mjs';

const { url, browser, close } = await start(['--autoplay-policy=no-user-gesture-required']);
const context = await browser.newContext({ acceptDownloads: true });
const page = await context.newPage();
const errors = [];
page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
page.on('pageerror', (e) => errors.push(String(e)));
page.on('dialog', (d) => d.accept());

let failed = 0;
const check = (cond, msg) => { console.log((cond ? 'PASS ' : 'FAIL ') + msg); if (!cond) failed++; };
const visible = (sel) => page.evaluate((s) => !document.querySelector(s).classList.contains('hidden'), sel);
const text = (sel) => page.textContent(sel);
async function waitFor(fn, ms = 6000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await fn()) return true;
    await page.waitForTimeout(100);
  }
  return false;
}

// Same expectations as gbawasm_cli::testkit::DEMO_PIXELS
const EXPECT = [
  [20, 20, 0xFF2121],
  [200, 20, 0x21FF21],
  [20, 130, 0x2121FF],
  [200, 130, 0xFFFF21],
  [120, 80, 0xFFFFFF],
];
const demoOnScreen = () => page.evaluate((expect) => {
  const c = document.querySelector('#screen');
  if (c.width !== 240 || c.height !== 160) return false;
  const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
  return expect.every(([x, y, rgb]) => {
    const i = (y * c.width + x) * 4;
    return ((d[i] << 16) | (d[i + 1] << 8) | d[i + 2]) === rgb;
  });
}, EXPECT);

const canvasPx = (x, y) => page.evaluate(([x, y]) => {
  const c = document.querySelector('#screen');
  return Array.from(c.getContext('2d').getImageData(x, y, 1, 1).data.slice(0, 3));
}, [x, y]);

const colours = () => page.evaluate(() => {
  const c = document.querySelector('#screen');
  const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
  const s = new Set();
  for (let i = 0; i < d.length; i += 16) s.add((d[i] << 16) | (d[i + 1] << 8) | d[i + 2]);
  return s.size;
});

async function dropFiles(paths) {
  const files = paths.map((p) => ({ name: path.basename(p), b64: fs.readFileSync(p).toString('base64') }));
  await page.evaluate((files) => {
    const dt = new DataTransfer();
    for (const f of files) {
      const bin = Uint8Array.from(atob(f.b64), (c) => c.charCodeAt(0));
      dt.items.add(new File([bin], f.name));
    }
    window.dispatchEvent(new DragEvent('dragover', { dataTransfer: dt, bubbles: true, cancelable: true }));
    window.dispatchEvent(new DragEvent('drop', { dataTransfer: dt, bubbles: true, cancelable: true }));
  }, files);
}

// 1. Initial start screen
await page.goto(url);
await page.waitForSelector('#start');
check(await visible('#start'), 'start card shown on first visit');
check(!(await visible('#toolbar')), 'toolbar hidden before a game runs');
check(await page.$eval('#start-btn', (b) => b.disabled), 'Start button disabled without a ROM');
// iOS Safari greys out custom extensions (.gba/.sav) if <input type="file"> sets accept="..."
check(
  await page.evaluate(() => ['#game-input', '#sav-import', '#bios-input'].every((s) => !document.querySelector(s).hasAttribute('accept'))),
  'file inputs omit accept attribute so iOS Files allows picking .gba and .sav files',
);

// 2. Built-in Controller demo + live keyboard input
// BGR555 expand: ON = (31, 26, 6) -> [255, 214, 49], OFF = (5, 6, 9) -> [41, 49, 74]
const BTN_A = { x: 206, y: 76, on: [255, 214, 49], off: [41, 49, 74] };
const BTN_B = { x: 184, y: 88, on: [255, 214, 49], off: [41, 49, 74] };
const BTN_LEFT = { x: 24, y: 82, on: [255, 214, 49], off: [41, 49, 74] };
const BTN_RIGHT = { x: 56, y: 82, on: [255, 214, 49], off: [41, 49, 74] };
const BTN_UP = { x: 40, y: 66, on: [255, 214, 49], off: [41, 49, 74] };
const BTN_START = { x: 132, y: 132, on: [255, 214, 49], off: [41, 49, 74] };
const isPx = async (b, which) => JSON.stringify(await canvasPx(b.x, b.y)) === JSON.stringify(b[which]);

await page.click('#demo-btn');
check(await waitFor(() => isPx(BTN_A, 'off')), '"Controller" demo boots and renders handheld');
await page.keyboard.down('KeyX');
check(await waitFor(() => isPx(BTN_A, 'on'), 3000), 'KeyX lights button A on the GBA canvas');
await page.keyboard.up('KeyX');
check(await waitFor(() => isPx(BTN_A, 'off'), 3000), 'releasing KeyX dims button A');

// GBA SP touch deck: A -> swipe across B+A bridge (both held!) -> B -> lift, plus 8-way D-pad Left+Up diagonal!
await page.click('#btn-touch');
await page.evaluate(() => {
  const ab = document.querySelector('#ab-pad');
  const aEl = document.querySelector('#btn-a');
  const ra = aEl.getBoundingClientRect();
  ab.dispatchEvent(new PointerEvent('pointerdown', {
    pointerId: 7, pointerType: 'mouse', bubbles: true, cancelable: true,
    clientX: ra.left + ra.width / 2, clientY: ra.top + ra.height / 2,
  }));
});
check(await waitFor(() => isPx(BTN_A, 'on'), 3000), 'touch on A lights A');

await page.evaluate(() => {
  const ab = document.querySelector('#ab-pad');
  const aEl = document.querySelector('#btn-a');
  const bEl = document.querySelector('#btn-b');
  const ra = aEl.getBoundingClientRect(), rb = bEl.getBoundingClientRect();
  ab.dispatchEvent(new PointerEvent('pointermove', {
    pointerId: 7, pointerType: 'mouse', bubbles: true, cancelable: true,
    clientX: (ra.left + ra.width / 2 + rb.left + rb.width / 2) / 2,
    clientY: (ra.top + ra.height / 2 + rb.top + rb.height / 2) / 2,
  }));
});
check(await waitFor(async () => (await isPx(BTN_A, 'on')) && (await isPx(BTN_B, 'on')), 3000), 'bridge between B and A activates B+A simultaneously');

await page.evaluate(() => {
  const ab = document.querySelector('#ab-pad');
  const bEl = document.querySelector('#btn-b');
  const rb = bEl.getBoundingClientRect();
  ab.dispatchEvent(new PointerEvent('pointermove', {
    pointerId: 7, pointerType: 'mouse', bubbles: true, cancelable: true,
    clientX: rb.left + rb.width * 0.25, clientY: rb.top + rb.height * 0.75,
  }));
});
check(await waitFor(async () => (await isPx(BTN_B, 'on')) && (await isPx(BTN_A, 'off')), 3000), 'continuing swipe onto B switches to B only');

await page.evaluate(() => {
  document.querySelector('#ab-pad').dispatchEvent(new PointerEvent('pointerup', {
    pointerId: 7, pointerType: 'mouse', bubbles: true, cancelable: true,
  }));
});
check(await waitFor(() => isPx(BTN_B, 'off'), 3000), 'lifting finger releases B');

// 8-way D-pad: upper-left diagonal holds LEFT + UP simultaneously, swiping to upper-right switches to RIGHT + UP!
await page.evaluate(() => {
  const dp = document.querySelector('#dpad-pad');
  const r = dp.getBoundingClientRect();
  dp.dispatchEvent(new PointerEvent('pointerdown', {
    pointerId: 9, pointerType: 'mouse', bubbles: true, cancelable: true,
    clientX: r.left + r.width * 0.22, clientY: r.top + r.height * 0.22,
  }));
});
check(await waitFor(async () => (await isPx(BTN_LEFT, 'on')) && (await isPx(BTN_UP, 'on')), 3000), 'D-pad upper-left zone holds Left+Up simultaneously');

await page.evaluate(() => {
  const dp = document.querySelector('#dpad-pad');
  const r = dp.getBoundingClientRect();
  dp.dispatchEvent(new PointerEvent('pointermove', {
    pointerId: 9, pointerType: 'mouse', bubbles: true, cancelable: true,
    clientX: r.left + r.width * 0.78, clientY: r.top + r.height * 0.22,
  }));
});
check(
  await waitFor(async () => (await isPx(BTN_RIGHT, 'on')) && (await isPx(BTN_UP, 'on')) && (await isPx(BTN_LEFT, 'off')), 3000),
  'swiping D-pad to upper-right immediately switches to Right+Up',
);

await page.evaluate(() => {
  document.querySelector('#dpad-pad').dispatchEvent(new PointerEvent('pointerup', {
    pointerId: 9, pointerType: 'mouse', bubbles: true, cancelable: true,
  }));
});
await page.click('#btn-touch');

// Save state (F5) while Start is held, release Start, Load state (F9) -> Start is lit on canvas immediately!
await page.keyboard.down('Enter');
check(await waitFor(() => isPx(BTN_START, 'on'), 3000), 'Enter lights Start');
await page.keyboard.press('F5');
await page.waitForTimeout(250);
await page.keyboard.up('Enter');
check(await waitFor(() => isPx(BTN_START, 'off'), 3000), 'Start dims after release');
await page.keyboard.press('Escape'); // Pause first so loaded frame isn't overwritten by unheld keys
await page.keyboard.press('F9');
check(await waitFor(() => isPx(BTN_START, 'on'), 3000), 'F9 Load state restores saved screen pixel');
await page.keyboard.press('Escape');

// Export state download check via Settings
await page.click('#btn-settings');
const [stateDl] = await Promise.all([
  page.waitForEvent('download'),
  page.click('#state-export'),
]);
check(stateDl.suggestedFilename().endsWith('.gbastate'), `exported state file: ${stateDl.suggestedFilename()}`);
await page.click('#settings-close');

await page.click('#btn-eject');
check(await visible('#start'), 'Close returns to the start card');

// 3. Skyward Drift (Mode 7) demo + right-click / selection lock
const menuAllowed = () => page.evaluate(() => document.body.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })));
check(await menuAllowed(), 'right-click menu allowed before playing');
await page.click('#drift-btn');
check(await waitFor(async () => (await colours()) >= 18, 8000), '"Skyward Drift (Mode 7)" renders rich Mode-7 3D island');
check(!(await menuAllowed()), 'right-click menu suppressed while playing');

// Export .sav from Skyward Drift (has 32 KB SRAM)
await page.click('#btn-settings');
const [savDl] = await Promise.all([
  page.waitForEvent('download'),
  page.click('#sav-export'),
]);
check(savDl.suggestedFilename().endsWith('.sav'), `exported cartridge .sav: ${savDl.suggestedFilename()}`);
await page.click('#settings-close');
await page.click('#btn-eject');

// 4. Star Warden demo
await page.click('#warden-btn');
check(await waitFor(async () => (await colours()) >= 10, 8000), '"Star Warden" boots and renders');
await page.click('#btn-eject');

// 5. Load user .gba ROM via file picker + Pause/Resume + LCD colour toggle + Continue across reload
await page.setInputFiles('#game-input', testFile('demo.gba'));
check(await waitFor(demoOnScreen, 8000), 'demo.gba auto-starts and renders exact test-card pixels');
await page.waitForTimeout(1100);
check(/\d+ fps/.test(await text('#fps')), `fps counter active: ${await text('#fps')}`);

await page.keyboard.press('Escape');
check(await visible('#paused'), 'Escape pauses emulation');
await page.keyboard.press('Escape');
check(!(await visible('#paused')), 'Escape resumes emulation');

// Toggle LCD colour warmth in Settings -> changes pixel RGB away from raw [255,33,33]
await page.click('#btn-settings');
await page.click('#opt-lcd');
await page.click('#settings-close');
check(!(await demoOnScreen()), 'LCD colour warmth adjusts output gamut');
await page.click('#btn-settings');
await page.click('#opt-lcd');
await page.click('#settings-close');
check(await waitFor(demoOnScreen, 3000), 'disabling LCD colour warmth restores raw RGB');

// Reload page -> "Continue" banner remembers demo.gba in IndexedDB!
await page.reload();
check(await waitFor(() => visible('#continue'), 5000), '"Continue" banner shown after reload');
check((await text('#continue-name')) === 'demo.gba', '"Continue" shows remembered ROM name');
await page.click('#continue-btn');
check(await waitFor(demoOnScreen, 8000), '"Continue" boots remembered ROM from IndexedDB');
await page.click('#btn-eject');

// Drop a ROM via DragEvent, and also verify .zip ROM archives boot directly!
await dropFiles([testFile('demo.gba')]);
check(await waitFor(demoOnScreen, 8000), 'drag-and-drop boots .gba ROM');
await page.click('#btn-eject');

// Build a Stored .zip in memory containing demo.gba and drop it
await page.evaluate((b64) => {
  const rom = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  const name = new TextEncoder().encode('demo.gba');
  const zip = new Uint8Array(30 + name.length + rom.length + 46 + name.length + 22);
  const dv = new DataView(zip.buffer);
  let p = 0;
  dv.setUint32(p, 0x04034b50, true); dv.setUint16(p + 4, 20, true);
  dv.setUint32(p + 18, rom.length, true); dv.setUint32(p + 22, rom.length, true);
  dv.setUint16(p + 26, name.length, true); p += 30;
  zip.set(name, p); p += name.length;
  zip.set(rom, p); p += rom.length;
  const cdOff = p;
  dv.setUint32(p, 0x02014b50, true); dv.setUint16(p + 4, 20, true); dv.setUint16(p + 6, 20, true);
  dv.setUint32(p + 20, rom.length, true); dv.setUint32(p + 24, rom.length, true);
  dv.setUint16(p + 28, name.length, true); p += 46;
  zip.set(name, p); p += name.length;
  const cdSize = p - cdOff;
  dv.setUint32(p, 0x06054b50, true); dv.setUint16(p + 8, 1, true); dv.setUint16(p + 10, 1, true);
  dv.setUint32(p + 12, cdSize, true); dv.setUint32(p + 16, cdOff, true);
  const dt = new DataTransfer();
  dt.items.add(new File([zip], 'demo.zip'));
  window.dispatchEvent(new DragEvent('drop', { dataTransfer: dt, bubbles: true, cancelable: true }));
}, fs.readFileSync(testFile('demo.gba')).toString('base64'));
check(await waitFor(demoOnScreen, 8000), 'dropping a .zip archive extracts and boots the .gba ROM');

check(errors.length === 0, `zero browser console/page errors (${errors.length})`);
if (errors.length) console.error(errors);

await close();
if (failed > 0) {
  console.error(`${failed} e2e check(s) failed`);
  process.exit(1);
}
console.log('All browser e2e checks passed!');
