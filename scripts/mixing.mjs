// What the app makes of several pictures, for the test `pictures_mix_as_in_the_app`:
//   node scripts/mixing.mjs        (the app beside this folder, or its path in SHADOWGROVE)
import { writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { resolve } from 'node:path';

const here = import.meta.dirname;
const app = resolve(process.env.SHADOWGROVE ?? resolve(here, '../../Shadowgrove'));
const { compose } = await import(pathToFileURL(resolve(app, 'app/src/lib/picture.ts')).href);

/** Blocks and a slope; the test draws the same. */
const ink = ([w, h, round]) => ({
  w, h, round,
  data: Uint8Array.from({ length: w * h }, (_, i) => {
    const [x, y] = [i % w, Math.floor(i / w)];
    return (Math.floor(x / 15) + Math.floor(y / 10)) % 2 ? 255 : Math.floor((x * 120) / w);
  }),
});
const at = (p) => ({ layout: 'flat', x: 0, y: 0, width: 640, rotation: 0, ring_height: 230, ring_repeat: 1, invert: false, surround: false, threshold: 0.5, smooth: 0, joins: 'adds', ...p });
const wall = { inner: 70, middle: 90, ceiling: false, reach: 500 };
const ceiling = { inner: 800, middle: 60, ceiling: true, reach: 900 };
const A = [90, 60, 0], B = [60, 60, 0], DISC = [61, 61, 30], STRIP = [240, 40, 0];
const cases = [];
for (const joins of ['adds', 'lights', 'cuts', 'either', 'covers'])
  for (const surround of [false, true])
    cases.push([wall, [[A, at({ surround })], [B, at({ x: 180, y: 90, width: 330, rotation: 25, joins })]]]);
cases.push([wall, [[STRIP, at({ layout: 'ring', ring_repeat: 2, rotation: 40 })], [B, at({ y: 260, width: 200, invert: true, joins: 'either' })]]]);
cases.push([wall, [[A, at({ invert: true, surround: true })], [STRIP, at({ layout: 'ring', rotation: -70, joins: 'covers' })], [B, at({ x: -260, width: 150, smooth: 3 })]]]);
cases.push([ceiling, [[STRIP, at({ layout: 'ring', ring_height: 400, ring_repeat: 3 })], [A, at({ width: 500, rotation: 190, joins: 'lights', invert: true })]]]);
cases.push([wall, [[DISC, at({ surround: true })], [DISC, at({ x: 300, width: 200, joins: 'cuts' })]]]);
cases.push([wall, [[A, at({ threshold: 0.3, smooth: 2 })], [B, at({ x: 6000, width: 300 })]]]);

const STEP = 53;
const out = cases.map(([ground, layers]) => {
  const c = compose(layers.map(([i, placement]) => ({ ink: ink(i), placement })), ground, 400);
  const data = Buffer.from(c.ink.data.filter((_, i) => i % STEP === 0)).toString('base64');
  return { ground, layers, w: c.ink.w, h: c.ink.h, x: c.placement.x, y: c.placement.y, width: c.placement.width, surround: c.placement.surround, data };
});
writeFileSync(resolve(here, '../assets/mixing.json'), JSON.stringify(out));
