'use strict';

const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const QrRender = require('../crates/mh-daemon/web/qr-render.js');

const ROOT = path.resolve(__dirname, '..');
const QR_JAVA = path.join(ROOT, 'android-app/src/com/minharness/app/QrCodeRenderer.java');
const QR_JS = path.join(ROOT, 'crates/mh-daemon/web/qr-render.js');

const TOTAL_CODEWORDS = [0, 0, 44, 70, 100, 134, 172, 196];
const ECC_SPEC = {
  L: { formatBits: 1, ecPerBlock: [0, 0, 10, 15, 20, 26, 18, 20], blocks: [0, 0, 1, 1, 1, 1, 2, 2], maxBytes: 154 },
  M: { formatBits: 0, ecPerBlock: [0, 0, 16, 26, 18, 24, 16, 18], blocks: [0, 0, 1, 1, 2, 2, 4, 4], maxBytes: 122 },
};
const ALIGNMENT_CENTERS = [
  [], [], [6, 18], [6, 22], [6, 26], [6, 30], [6, 34], [6, 22, 38],
];

// Independent GF(256) evaluator for RS syndrome verification.
const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
(function initGf() {
  let v = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = v;
    GF_LOG[v] = i;
    v <<= 1;
    if (v & 0x100) v ^= 0x11D;
  }
  for (let i = 255; i < GF_EXP.length; i++) GF_EXP[i] = GF_EXP[i - 255];
})();

function gfMul(a, b) {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function gfPow(base, exp) {
  if (exp === 0) return 1;
  if (base === 0) return 0;
  return GF_EXP[(GF_LOG[base] * exp) % 255];
}

function polyEval(codeword, x) {
  let y = 0;
  for (let i = 0; i < codeword.length; i++) {
    y = gfMul(y, x) ^ codeword[i];
  }
  return y;
}

function bchRemainder(val, gen, degree) {
  let r = val << degree;
  for (let i = 31; i >= degree; i--) {
    if ((r >>> i) & 1) r ^= gen << (i - degree);
  }
  return r;
}

function hammingDistance(a, b) {
  let x = a ^ b;
  let c = 0;
  while (x) {
    c += x & 1;
    x >>>= 1;
  }
  return c;
}

function testFormatAndVersionInfo() {
  // Known ISO/IEC 18004 format value: ECC M (00), mask 0 (000) -> 0x5412
  assert.equal(QrRender._internal.computeFormatBits('M', 0), 0x5412);

  const allFmt = [];
  for (const ecc of ['L', 'M']) {
    for (let mask = 0; mask < 8; mask++) {
      const f = QrRender._internal.computeFormatBits(ecc, mask);
      const unmasked = f ^ 0x5412;
      assert.equal(bchRemainder(unmasked >>> 10, 0x537, 10), unmasked & 0x3FF, `format BCH ${ecc}/${mask}`);
      assert.equal((unmasked >>> 13) & 3, ECC_SPEC[ecc].formatBits);
      assert.equal((unmasked >>> 10) & 7, mask);
      allFmt.push(f);
    }
  }
  // Minimum distance of BCH(15, 5) code is 7.
  for (let i = 0; i < allFmt.length; i++) {
    for (let j = i + 1; j < allFmt.length; j++) {
      assert.ok(hammingDistance(allFmt[i], allFmt[j]) >= 7, 'format code Hamming distance >= 7');
    }
  }

  // Known ISO/IEC 18004 Annex D Version 7 version info: 0x07C94
  const v7 = QrRender._internal.computeVersionBits(7);
  assert.equal(v7, 0x07C94, 'Version 7 BCH(18,6) version info must be 0x07C94');
  assert.equal(bchRemainder(7, 0x1F25, 12), v7 & 0xFFF);
}

function parseSvgToMatrix(svg) {
  const vbMatch = svg.match(/^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" viewBox="0 0 (\d+) (\d+)" width="(\d+)" height="(\d+)" shape-rendering="crispEdges" role="img" aria-label="Pairing QR Code"><rect x="0" y="0" width="(\d+)" height="(\d+)" fill="#FFFFFF"\/><path d="([Mh v0-9z-]*)" fill="#000000"\/><\/svg>$/);
  assert.ok(vbMatch, 'SVG must match strict integer-coordinate schema');
  const total = Number(vbMatch[1]);
  assert.equal(total, Number(vbMatch[2]));
  assert.equal(total, Number(vbMatch[5]));
  assert.equal(total, Number(vbMatch[6]));
  const size = total - 8;
  assert.ok(size >= 25 && size <= 45 && (size - 17) % 4 === 0, `unexpected symbol size ${size}`);

  const full = new Uint8Array(total * total);
  const d = vbMatch[7];
  const cmdRe = /M(\d+) (\d+)h(\d+)v1h-(\d+)z/g;
  let consumed = 0;
  let m;
  while ((m = cmdRe.exec(d)) !== null) {
    assert.equal(m.index, consumed, 'unexpected token in SVG path');
    consumed += m[0].length;
    const x = Number(m[1]);
    const y = Number(m[2]);
    const w = Number(m[3]);
    assert.equal(w, Number(m[4]), 'rect close width mismatch');
    assert.ok(w >= 1);
    assert.ok(x >= 4 && x + w <= total - 4, `dark module violates horizontal 4-module quiet zone: x=${x}, w=${w}`);
    assert.ok(y >= 4 && y < total - 4, `dark module violates vertical 4-module quiet zone: y=${y}`);
    for (let dx = 0; dx < w; dx++) {
      full[y * total + x + dx] = 1;
    }
  }
  assert.equal(consumed, d.length, 'SVG path contains trailing garbage');

  const modules = new Uint8Array(size * size);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      modules[y * size + x] = full[(y + 4) * total + (x + 4)];
    }
  }
  return { size, modules };
}

function maskBit(mask, x, y) {
  switch (mask) {
    case 0: return ((x + y) & 1) === 0;
    case 1: return (y & 1) === 0;
    case 2: return (x % 3) === 0;
    case 3: return ((x + y) % 3) === 0;
    case 4: return (((y >>> 1) + Math.floor(x / 3)) & 1) === 0;
    case 5: return ((x * y) % 2) + ((x * y) % 3) === 0;
    case 6: return ((((x * y) % 2) + ((x * y) % 3)) & 1) === 0;
    case 7: return ((((x + y) & 1) + ((x * y) % 3)) & 1) === 0;
    default: throw new Error(`bad mask ${mask}`);
  }
}

function buildFunctionMask(version, size) {
  const fn = new Uint8Array(size * size);
  const mark = (x, y) => { fn[y * size + x] = 1; };
  for (let i = 0; i < size; i++) { mark(6, i); mark(i, 6); }
  const markFinder = (cx, cy) => {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const x = cx + dx, y = cy + dy;
        if (x >= 0 && x < size && y >= 0 && y < size) mark(x, y);
      }
    }
  };
  markFinder(3, 3);
  markFinder(size - 4, 3);
  markFinder(3, size - 4);
  const centers = ALIGNMENT_CENTERS[version];
  const last = centers.length - 1;
  for (let i = 0; i < centers.length; i++) {
    for (let j = 0; j < centers.length; j++) {
      if ((i === 0 && j === 0) || (i === 0 && j === last) || (i === last && j === 0)) continue;
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) mark(centers[j] + dx, centers[i] + dy);
      }
    }
  }
  for (let i = 0; i <= 5; i++) mark(8, i);
  mark(8, 7); mark(8, 8); mark(7, 8);
  for (let i = 9; i < 15; i++) mark(14 - i, 8);
  for (let i = 0; i < 8; i++) mark(size - 1 - i, 8);
  for (let i = 8; i < 15; i++) mark(8, size - 15 + i);
  mark(8, size - 8);
  if (version >= 7) {
    for (let i = 0; i < 18; i++) {
      const a = size - 11 + (i % 3);
      const b = Math.floor(i / 3);
      mark(b, a);
      mark(a, b);
    }
  }
  return fn;
}

function decodeAndVerifyMatrix(size, modules, expectedText) {
  const version = (size - 17) / 4;
  assert.ok(version >= 2 && version <= 7);

  // 1. Verify finder patterns + white separators
  const checkFinder = (cx, cy) => {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const x = cx + dx, y = cy + dy;
        if (x < 0 || x >= size || y < 0 || y >= size) continue;
        const dist = Math.max(Math.abs(dx), Math.abs(dy));
        const want = (dist !== 2 && dist !== 4) ? 1 : 0;
        assert.equal(modules[y * size + x], want, `finder mismatch at (${x},${y})`);
      }
    }
  };
  checkFinder(3, 3);
  checkFinder(size - 4, 3);
  checkFinder(3, size - 4);

  // 2. Verify timing patterns (outside finders)
  for (let i = 8; i < size - 8; i++) {
    assert.equal(modules[i * size + 6], (i & 1) === 0 ? 1 : 0, `vertical timing at y=${i}`);
    assert.equal(modules[6 * size + i], (i & 1) === 0 ? 1 : 0, `horizontal timing at x=${i}`);
  }

  // 3. Verify dark module
  assert.equal(modules[(size - 8) * size + 8], 1, 'dark module must be black');

  // 4. Verify alignment patterns
  const centers = ALIGNMENT_CENTERS[version];
  const last = centers.length - 1;
  for (let i = 0; i < centers.length; i++) {
    for (let j = 0; j < centers.length; j++) {
      if ((i === 0 && j === 0) || (i === 0 && j === last) || (i === last && j === 0)) continue;
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) {
          const want = Math.max(Math.abs(dx), Math.abs(dy)) !== 1 ? 1 : 0;
          assert.equal(modules[(centers[i] + dy) * size + (centers[j] + dx)], want, `alignment mismatch V${version}`);
        }
      }
    }
  }

  // 5. Verify version info (V7)
  if (version >= 7) {
    let ver1 = 0, ver2 = 0;
    for (let i = 0; i < 18; i++) {
      const a = size - 11 + (i % 3);
      const b = Math.floor(i / 3);
      ver1 |= modules[a * size + b] << i;
      ver2 |= modules[b * size + a] << i;
    }
    assert.equal(ver1, ver2, 'version info copies must match');
    assert.equal(ver1, 0x07C94, 'version info V7 exact');
  }

  // 6. Read both copies of format info & verify BCH(15,5)
  let fmt1 = 0;
  for (let i = 0; i <= 5; i++) fmt1 |= modules[i * size + 8] << i;
  fmt1 |= modules[7 * size + 8] << 6;
  fmt1 |= modules[8 * size + 8] << 7;
  fmt1 |= modules[8 * size + 7] << 8;
  for (let i = 9; i < 15; i++) fmt1 |= modules[8 * size + (14 - i)] << i;

  let fmt2 = 0;
  for (let i = 0; i < 8; i++) fmt2 |= modules[8 * size + (size - 1 - i)] << i;
  for (let i = 8; i < 15; i++) fmt2 |= modules[(size - 15 + i) * size + 8] << i;

  assert.equal(fmt1, fmt2, 'both format info copies must match');
  const rawFmt = fmt1 ^ 0x5412;
  assert.equal(bchRemainder(rawFmt >>> 10, 0x537, 10), rawFmt & 0x3FF, 'format info BCH valid');
  const ecBits = (rawFmt >>> 13) & 3;
  const mask = (rawFmt >>> 10) & 7;
  const ecc = ecBits === 1 ? 'L' : (ecBits === 0 ? 'M' : null);
  assert.ok(ecc, `unexpected ecBits ${ecBits}`);

  // 7. Count data modules and read unmasked zig-zag bitstream
  const isFn = buildFunctionMask(version, size);
  let dataModuleCount = 0;
  for (let i = 0; i < isFn.length; i++) if (!isFn[i]) dataModuleCount++;
  assert.equal(Math.floor(dataModuleCount / 8), TOTAL_CODEWORDS[version], `V${version} codeword capacity`);
  assert.equal(dataModuleCount % 8, version === 7 ? 0 : 7, `V${version} remainder bits`);

  const cw = new Uint8Array(TOTAL_CODEWORDS[version]);
  let bitIdx = 0;
  const totalBits = cw.length * 8;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let vert = 0; vert < size; vert++) {
      for (let j = 0; j < 2; j++) {
        const x = right - j;
        const upward = ((right + 1) & 2) === 0;
        const y = upward ? size - 1 - vert : vert;
        const idx = y * size + x;
        if (!isFn[idx] && bitIdx < totalBits) {
          const bit = modules[idx] ^ (maskBit(mask, x, y) ? 1 : 0);
          cw[bitIdx >>> 3] |= bit << (7 - (bitIdx & 7));
          bitIdx++;
        }
      }
    }
  }
  assert.equal(bitIdx, totalBits);

  // 8. De-interleave & verify RS syndrome == 0 at all generator roots α^0..α^(ecLen-1)
  const spec = ECC_SPEC[ecc];
  const blocks = spec.blocks[version];
  const ecLen = spec.ecPerBlock[version];
  const dataCwCount = TOTAL_CODEWORDS[version] - blocks * ecLen;
  const dataPerBlock = dataCwCount / blocks;

  const dataStream = new Uint8Array(dataCwCount);
  for (let b = 0; b < blocks; b++) {
    const block = new Uint8Array(dataPerBlock + ecLen);
    for (let i = 0; i < dataPerBlock; i++) {
      const val = cw[i * blocks + b];
      block[i] = val;
      dataStream[b * dataPerBlock + i] = val;
    }
    for (let i = 0; i < ecLen; i++) {
      block[dataPerBlock + i] = cw[dataCwCount + i * blocks + b];
    }
    for (let rootExp = 0; rootExp < ecLen; rootExp++) {
      const root = gfPow(2, rootExp);
      assert.equal(polyEval(block, root), 0, `RS syndrome != 0 for V${version}-${ecc} block ${b} root ${rootExp}`);
    }
  }

  // 9. Decode Byte Mode payload & confirm exact UTF-8 round-trip
  let pos = 0;
  const readBits = (n) => {
    let v = 0;
    for (let i = 0; i < n; i++) {
      v = (v << 1) | ((dataStream[pos >>> 3] >>> (7 - (pos & 7))) & 1);
      pos++;
    }
    return v;
  };
  assert.equal(readBits(4), 0b0100, 'mode indicator must be byte mode (0100)');
  const len = readBits(8);
  const payload = new Uint8Array(len);
  for (let i = 0; i < len; i++) payload[i] = readBits(8);
  const decoded = new TextDecoder('utf-8', { fatal: true }).decode(payload);
  assert.equal(decoded, expectedText, 'decoded QR payload must match input byte-for-byte');
  return { version, ecc, mask, byteLen: len };
}

function testErrorRejection() {
  assert.throws(() => QrRender.encode('', 'M'));
  assert.throws(() => QrRender.encode('', 'L'));
  assert.throws(() => QrRender.encode(null, 'M'));
  assert.throws(() => QrRender.encode('abc', 'H'));
  assert.throws(() => QrRender.encode('a'.repeat(123), 'M'));
  assert.throws(() => QrRender.encode('a'.repeat(155), 'L'));
  assert.throws(() => QrRender.encodeAuto('a'.repeat(155)));
  assert.throws(() => QrRender.encodeAuto('中'.repeat(52))); // 156 UTF-8 bytes
}

function buildVectors() {
  const vectors = [
    { name: 'short_v2_M', text: 'A', ecc: 'M', expectVer: 2 },
    { name: 'pair_local_http', text: 'http://127.0.0.1:18080/#pair=K7M9-P2QX-4R8N', ecc: 'AUTO' },
    { name: 'pair_tailscale_https', text: 'https://pixel-9-pro.tail123456.ts.net:18080/#pair=AB12-CD34-EF56', ecc: 'AUTO' },
    { name: 'pair_ipv6_https', text: 'https://[fd7a:115c:a1e0::1234]:18080/#pair=ZX98-CV76-BN54', ecc: 'AUTO' },
    { name: 'html_special_chars', text: 'https://host.local/#pair=<script>"\'&test=1', ecc: 'AUTO' },
    { name: 'utf8_cjk_emoji', text: 'MinHarness 配对链接 🔐 #pair=K7M9-P2QX-4R8N', ecc: 'AUTO' },
    { name: 'v7_auto_fallback_L', text: 'https://very-long-device-hostname.tailnet-example.ts.net:18080/portal/entry/subpath?from=qr&mode=pair#pair=K7M9-P2QX-4R8N-EXTRA-0123456789ABCDEF', ecc: 'AUTO', expectEcc: 'L', expectVer: 7 },
    { name: 'v7_M_max_122', text: 'M'.repeat(122), ecc: 'M', expectVer: 7 },
    { name: 'v7_L_max_154', text: 'L'.repeat(154), ecc: 'L', expectVer: 7 },
  ];
  // Exact boundary coverage for every single version V2-V7, ECC L and M.
  const caps = {
    L: [32, 53, 78, 106, 134, 154],
    M: [26, 42, 62, 84, 106, 122],
  };
  for (const ecc of ['L', 'M']) {
    caps[ecc].forEach((cap, idx) => {
      const v = idx + 2;
      vectors.push({ name: `cap_V${v}_${ecc}_${cap}`, text: String(v).repeat(cap), ecc, expectVer: v });
      if (v < 7) {
        vectors.push({ name: `cap_V${v}_plus1_${ecc}_${cap + 1}`, text: 'x'.repeat(cap + 1), ecc, expectVer: v + 1 });
      }
    });
  }
  return vectors;
}

function testJavaCrossCheck(vectors) {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'mh_qr_check_'));
  try {
    const bmpDir = path.join(tmpDir, 'src/android/graphics');
    const outDir = path.join(tmpDir, 'classes');
    fs.mkdirSync(bmpDir, { recursive: true });
    fs.mkdirSync(outDir, { recursive: true });

    fs.writeFileSync(path.join(bmpDir, 'Color.java'), `
package android.graphics;
public final class Color {
    public static final int WHITE = 0xFFFFFFFF;
    public static final int BLACK = 0xFF000000;
}
`);
    fs.writeFileSync(path.join(bmpDir, 'Bitmap.java'), `
package android.graphics;
public final class Bitmap {
    public enum Config { ARGB_8888 }
    private final int width;
    private final int height;
    private final int[] pixels;
    private Bitmap(int[] pixels, int width, int height) {
        this.pixels = pixels;
        this.width = width;
        this.height = height;
    }
    public static Bitmap createBitmap(int[] colors, int width, int height, Config config) {
        return new Bitmap(colors.clone(), width, height);
    }
    public int getWidth() { return width; }
    public int getHeight() { return height; }
    public int getPixel(int x, int y) { return pixels[y * width + x]; }
}
`);
    fs.writeFileSync(path.join(tmpDir, 'src/QrCrossCheck.java'), `
import com.minharness.app.QrCodeRenderer;
import android.graphics.Bitmap;
import android.graphics.Color;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.Base64;

public final class QrCrossCheck {
    private static void assertThrows(Runnable r, String label) {
        try {
            r.run();
        } catch (IllegalArgumentException expected) {
            return;
        }
        throw new AssertionError("Expected IllegalArgumentException for " + label);
    }

    public static void main(String[] args) throws Exception {
        // Boundary and error checks on Java encoder + Bitmap renderer
        assertThrows(() -> QrCodeRenderer.encode("", QrCodeRenderer.Ecc.M), "empty M");
        assertThrows(() -> QrCodeRenderer.encode(null, QrCodeRenderer.Ecc.L), "null L");
        assertThrows(() -> QrCodeRenderer.encode("a".repeat(123), QrCodeRenderer.Ecc.M), "overflow M");
        assertThrows(() -> QrCodeRenderer.encode("a".repeat(155), QrCodeRenderer.Ecc.L), "overflow L");
        assertThrows(() -> QrCodeRenderer.encodeAuto("a".repeat(155)), "overflow auto");
        assertThrows(() -> QrCodeRenderer.renderBitmapAuto("ok", 0), "targetPx=0");
        assertThrows(() -> QrCodeRenderer.renderBitmapAuto("ok", -10), "targetPx=-10");

        // Verify Bitmap pixels, quiet zone, integer scaling & clamping
        String sample = "http://127.0.0.1:18080/#pair=K7M9-P2QX-4R8N";
        QrCodeRenderer.QrMatrix m = QrCodeRenderer.encodeAuto(sample);
        Bitmap bmp = QrCodeRenderer.renderMatrix(m, 300);
        int totalModules = m.size + 8;
        int expectedScale = 300 / totalModules;
        int expectedDim = totalModules * expectedScale;
        if (bmp.getWidth() != expectedDim || bmp.getHeight() != expectedDim) {
            throw new AssertionError("Unexpected bitmap size: " + bmp.getWidth() + "x" + bmp.getHeight());
        }
        for (int y = 0; y < expectedDim; y++) {
            for (int x = 0; x < expectedDim; x++) {
                int mx = x / expectedScale - 4;
                int my = y / expectedScale - 4;
                boolean wantDark = mx >= 0 && mx < m.size && my >= 0 && my < m.size && m.get(mx, my);
                int want = wantDark ? Color.BLACK : Color.WHITE;
                if (bmp.getPixel(x, y) != want) {
                    throw new AssertionError("Bitmap pixel mismatch at (" + x + "," + y + ")");
                }
            }
        }
        Bitmap tiny = QrCodeRenderer.renderMatrix(m, 1);
        if (tiny.getWidth() != totalModules) throw new AssertionError("tiny bitmap must fall back to scale=1");
        Bitmap clamped = QrCodeRenderer.renderMatrix(m, 4096);
        if (clamped.getWidth() > 2048 || clamped.getHeight() > 2048) throw new AssertionError("huge targetPx must clamp");

        BufferedReader br = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        String line;
        while ((line = br.readLine()) != null) {
            if (line.isEmpty()) continue;
            String[] parts = line.split("\\t", 2);
            String mode = parts[0];
            String text = new String(Base64.getDecoder().decode(parts[1]), StandardCharsets.UTF_8);
            QrCodeRenderer.QrMatrix qr = "AUTO".equals(mode)
                ? QrCodeRenderer.encodeAuto(text)
                : QrCodeRenderer.encode(text, QrCodeRenderer.Ecc.valueOf(mode));
            System.out.println(qr.version + "\\t" + qr.ecc.name() + "\\t" + qr.mask + "\\t" + qr.size + "\\t" + qr.toBitString());
        }
    }
}
`);

    const javaHome = fs.existsSync(path.join(ROOT, '.tools/jdk17/Contents/Home/bin/javac'))
      ? path.join(ROOT, '.tools/jdk17/Contents/Home/bin')
      : '';
    const javac = javaHome ? path.join(javaHome, 'javac') : 'javac';
    const javaBin = javaHome ? path.join(javaHome, 'java') : 'java';

    execFileSync(javac, [
      '--release', '11',
      '-d', outDir,
      path.join(bmpDir, 'Color.java'),
      path.join(bmpDir, 'Bitmap.java'),
      QR_JAVA,
      path.join(tmpDir, 'src/QrCrossCheck.java'),
    ], { stdio: 'inherit' });

    const stdin = vectors
      .map(v => `${v.ecc}\t${Buffer.from(v.text, 'utf8').toString('base64')}`)
      .join('\n') + '\n';

    const stdout = execFileSync(javaBin, ['-cp', outDir, 'QrCrossCheck'], {
      input: stdin,
      encoding: 'utf8',
    });
    const rows = stdout.trim().split('\n');
    assert.equal(rows.length, vectors.length, 'Java output line count mismatch');

    vectors.forEach((v, idx) => {
      const jsQr = v.ecc === 'AUTO' ? QrRender.encodeAuto(v.text) : QrRender.encode(v.text, v.ecc);
      const [jv, jecc, jmask, jsize, jbits] = rows[idx].split('\t');
      assert.equal(Number(jv), jsQr.version, `version mismatch on ${v.name}`);
      assert.equal(jecc, jsQr.ecc, `ecc mismatch on ${v.name}`);
      assert.equal(Number(jmask), jsQr.mask, `mask mismatch on ${v.name}`);
      assert.equal(Number(jsize), jsQr.size, `size mismatch on ${v.name}`);
      assert.equal(jbits, QrRender.toBitString(jsQr), `matrix bitstring mismatch on ${v.name}`);
    });
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

function main() {
  const jsSource = fs.readFileSync(QR_JS, 'utf8');
  assert.ok(!/\binnerHTML\b|\bouterHTML\b|\bdocument\.write\b/.test(jsSource), 'qr-render.js must not use innerHTML/outerHTML/document.write');

  testFormatAndVersionInfo();
  testErrorRejection();

  const vectors = buildVectors();
  const seenVersions = new Set();
  for (const v of vectors) {
    const qr = v.ecc === 'AUTO' ? QrRender.encodeAuto(v.text) : QrRender.encode(v.text, v.ecc);
    if (v.expectVer) assert.equal(qr.version, v.expectVer, `${v.name} version`);
    if (v.expectEcc) assert.equal(qr.ecc, v.expectEcc, `${v.name} ecc`);
    const svg = QrRender.renderSvgMarkup(v.text, v.ecc === 'AUTO' ? { pixelSize: 208 } : { ecc: v.ecc, pixelSize: 208 });
    assert.ok(!svg.includes('<script') && !svg.includes('javascript:'), 'SVG must not contain script markup');
    const parsed = parseSvgToMatrix(svg);
    assert.equal(parsed.size, qr.size);
    const decoded = decodeAndVerifyMatrix(parsed.size, parsed.modules, v.text);
    assert.equal(decoded.version, qr.version);
    assert.equal(decoded.ecc, qr.ecc);
    assert.equal(decoded.mask, qr.mask);
    seenVersions.add(decoded.version);
  }
  assert.deepEqual([...seenVersions].sort((a, b) => a - b), [2, 3, 4, 5, 6, 7]);

  testJavaCrossCheck(vectors);

  console.log({
    ok: true,
    vectors: vectors.length,
    versionsCovered: [...seenVersions].sort((a, b) => a - b),
    javaJsBitExact: true,
    svgQuietZoneAndRoundTrip: true,
    bchAndRsSyndromesZero: true,
  });
}

main();
