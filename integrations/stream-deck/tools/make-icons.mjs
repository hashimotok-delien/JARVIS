// Generates the PNG icons used by the Stream Deck plugin.
// Run from this folder: node tools/make-icons.mjs
import { deflateSync } from "node:zlib";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const assets = join(here, "..", "com.jarvis.control.sdPlugin", "assets");
mkdirSync(assets, { recursive: true });

const COLORS = {
  plugin: [0, 229, 255],
  mute: [255, 92, 122],
  handsfree: [0, 229, 255],
  voice: [110, 231, 183],
  hud: [192, 132, 252],
  main: [251, 191, 36],
  custom: [148, 163, 184],
  reactor: [124, 249, 255],
};

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) {
      c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([length, body, crc]);
}

function makePng(size, [r, g, b], corner) {
  const stride = size * 4 + 1;
  const raw = Buffer.alloc(stride * size);
  const radius = Math.round(size * corner);
  for (let y = 0; y < size; y += 1) {
    raw[y * stride] = 0;
    for (let x = 0; x < size; x += 1) {
      const offset = y * stride + 1 + x * 4;
      const dx = Math.min(x, size - 1 - x);
      const dy = Math.min(y, size - 1 - y);
      let inside = true;
      if (dx < radius && dy < radius) {
        const cx = radius - dx;
        const cy = radius - dy;
        inside = cx * cx + cy * cy <= radius * radius;
      }
      const edge = dx === 0 || dy === 0 || x === size - 1 || y === size - 1;
      raw[offset] = edge ? Math.max(0, r - 40) : r;
      raw[offset + 1] = edge ? Math.max(0, g - 40) : g;
      raw[offset + 2] = edge ? Math.max(0, b - 40) : b;
      raw[offset + 3] = inside ? 255 : 0;
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", ihdr),
    chunk("IDAT", deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

function write(name, size, color, corner) {
  writeFileSync(join(assets, `${name}.png`), makePng(size, color, corner));
  writeFileSync(join(assets, `${name}@2x.png`), makePng(size * 2, color, corner));
}

for (const [name, color] of Object.entries(COLORS)) {
  const key = name === "plugin" ? "plugin" : `action-${name}`;
  write(key, 20, color, 0.22);
  if (name !== "plugin") write(`key-${name}`, 72, color, 0.16);
}

console.log(`icons written to ${assets}`);
