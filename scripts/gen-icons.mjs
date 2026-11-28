// Pure Node.js geometric PNG + ICO generator for Peekaboo's Eclipse Shutter icon.
// Produces crisp antialiased RGBA icons (no external deps, no raster AI art, no religious symbols).
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) {
      c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0);
    }
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const typeBuf = Buffer.from(type, "ascii");
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([typeBuf, data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}

function encodePng(size, rgba) {
  const raw = Buffer.alloc(size * (size * 4 + 1));
  for (let y = 0; y < size; y++) {
    raw[y * (size * 4 + 1)] = 0;
    rgba.copy(raw, y * (size * 4 + 1) + 1, y * size * 4, (y + 1) * size * 4);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const sig = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  return Buffer.concat([
    sig,
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", zlib.deflateSync(raw, { level: 9 })),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

function smoothstep(edge0, edge1, x) {
  const t = clamp((x - edge0) / (edge1 - edge0), 0, 1);
  return t * t * (3 - 2 * t);
}

// Rounded square SDF
function sdRoundedBox(px, py, bx, by, r) {
  const qx = Math.abs(px) - bx + r;
  const qy = Math.abs(py) - by + r;
  return (
    Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) +
    Math.min(Math.max(qx, qy), 0) -
    r
  );
}

// Geometric Optical Eclipse Shutter icon:
// Deep obsidian rounded-squircle badge with a crisp amber-gold optical ring and offset blackout shutter disc.
function renderIcon(size) {
  const rgba = Buffer.alloc(size * size * 4);
  const ss = 4; // 4x4 supersampling for razor-sharp edges at 16px..256px
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let rAcc = 0,
        gAcc = 0,
        bAcc = 0,
        aAcc = 0;
      for (let sy = 0; sy < ss; sy++) {
        for (let sx = 0; sx < ss; sx++) {
          const u = ((x + (sx + 0.5) / ss) / size) * 2 - 1;
          const v = ((y + (sy + 0.5) / ss) / size) * 2 - 1;

          const bgDist = sdRoundedBox(u, v, 0.9, 0.9, 0.36);
          const bgAlpha = 1 - smoothstep(-0.015, 0.015, bgDist);
          if (bgAlpha <= 0) continue;

          // Base dark obsidian gradient
          const grad = clamp((u * 0.3 + v * 0.7 + 1) * 0.5, 0, 1);
          let r = 16 + grad * 6;
          let g = 19 + grad * 7;
          let b = 26 + grad * 9;

          // Subtle specular top-edge rim
          const rim =
            smoothstep(-0.06, -0.01, bgDist) * (1 - smoothstep(-0.01, 0.02, bgDist));
          const rimLight = clamp(0.65 - v * 0.45, 0.15, 0.95);
          r += rim * 70 * rimLight;
          g += rim * 76 * rimLight;
          b += rim * 88 * rimLight;

          // Luminous outer optical aperture circle (amber gold #F0B44C -> #F8D07A)
          const outerD = Math.hypot(u, v) - 0.52;
          const outerCov = 1 - smoothstep(-0.015, 0.015, outerD);

          // Offset shutter disc creating a sleek geometric eclipse aperture (pure optical shutter)
          const shutterD = Math.hypot(u - 0.19, v + 0.12) - 0.43;
          const shutterCov = 1 - smoothstep(-0.015, 0.015, shutterD);

          // Luminous ring portion = outer circle minus offset shutter disc
          const glowCov = outerCov * (1 - shutterCov);
          const warmT = clamp((v + 0.55) / 1.1, 0, 1);
          const gr = 247 - warmT * 14;
          const gg = 204 - warmT * 36;
          const gb = 114 - warmT * 46;

          r = r * (1 - glowCov) + gr * glowCov;
          g = g * (1 - glowCov) + gg * glowCov;
          b = b * (1 - glowCov) + gb * glowCov;

          // Darkened shutter interior slightly deeper black with faint ring edge
          const innerDark = outerCov * shutterCov;
          r = r * (1 - innerDark * 0.65) + 8 * innerDark * 0.65;
          g = g * (1 - innerDark * 0.65) + 10 * innerDark * 0.65;
          b = b * (1 - innerDark * 0.65) + 14 * innerDark * 0.65;

          rAcc += clamp(r, 0, 255) * bgAlpha;
          gAcc += clamp(g, 0, 255) * bgAlpha;
          bAcc += clamp(b, 0, 255) * bgAlpha;
          aAcc += bgAlpha;
        }
      }
      const n = ss * ss;
      const a = aAcc / n;
      const idx = (y * size + x) * 4;
      if (a > 0) {
        rgba[idx] = Math.round(rAcc / aAcc);
        rgba[idx + 1] = Math.round(gAcc / aAcc);
        rgba[idx + 2] = Math.round(bAcc / aAcc);
        rgba[idx + 3] = Math.round(a * 255);
      }
    }
  }
  return encodePng(size, rgba);
}

function encodeIco(pngEntries) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(pngEntries.length, 4);

  const dir = Buffer.alloc(pngEntries.length * 16);
  let offset = 6 + dir.length;
  pngEntries.forEach(({ size, png }, i) => {
    const base = i * 16;
    dir[base] = size === 256 ? 0 : size;
    dir[base + 1] = size === 256 ? 0 : size;
    dir[base + 2] = 0;
    dir[base + 3] = 0;
    dir.writeUInt16LE(1, base + 4);
    dir.writeUInt16LE(32, base + 6);
    dir.writeUInt32LE(png.length, base + 8);
    dir.writeUInt32LE(offset, base + 12);
    offset += png.length;
  });

  return Buffer.concat([header, dir, ...pngEntries.map((e) => e.png)]);
}

const outDir = path.resolve("src-tauri/icons");
fs.mkdirSync(outDir, { recursive: true });

const p16 = renderIcon(16);
const p32 = renderIcon(32);
const p48 = renderIcon(48);
const p128 = renderIcon(128);
const p256 = renderIcon(256);

fs.writeFileSync(path.join(outDir, "32x32.png"), p32);
fs.writeFileSync(path.join(outDir, "128x128.png"), p128);
fs.writeFileSync(path.join(outDir, "icon.png"), p256);
fs.writeFileSync(
  path.join(outDir, "icon.ico"),
  encodeIco([
    { size: 16, png: p16 },
    { size: 32, png: p32 },
    { size: 48, png: p48 },
    { size: 256, png: p256 },
  ])
);

console.log("Generated icons in", outDir);
