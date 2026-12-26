/* Pure zero-dependency ISO/IEC 18004 QR Code encoder & inline SVG renderer.
 * Supports Byte Mode for Versions 2-7 and Error Correction Levels L / M.
 * Builds DOM SVG nodes via createElementNS with strict integer coordinates.
 */
(function (root) {
  'use strict';

  const MIN_VERSION = 2;
  const MAX_VERSION = 7;
  const QUIET_ZONE = 4;

  const FORMAT_GENERATOR = 0x537;
  const FORMAT_MASK = 0x5412;
  const VERSION_GENERATOR = 0x1F25;
  const RS_PRIMITIVE = 0x11D;

  const TOTAL_CODEWORDS = [0, 0, 44, 70, 100, 134, 172, 196];
  const ECC_SPEC = {
    L: {
      formatBits: 1,
      ecPerBlock: [0, 0, 10, 15, 20, 26, 18, 20],
      blocks: [0, 0, 1, 1, 1, 1, 2, 2],
    },
    M: {
      formatBits: 0,
      ecPerBlock: [0, 0, 16, 26, 18, 24, 16, 18],
      blocks: [0, 0, 1, 1, 2, 2, 4, 4],
    },
  };
  const ALIGNMENT_CENTERS = [
    [],
    [],
    [6, 18],
    [6, 22],
    [6, 26],
    [6, 30],
    [6, 34],
    [6, 22, 38],
  ];

  const GF_EXP = new Uint8Array(512);
  const GF_LOG = new Uint8Array(256);
  (function initGf() {
    let val = 1;
    for (let i = 0; i < 255; i++) {
      GF_EXP[i] = val;
      GF_LOG[val] = i;
      val <<= 1;
      if (val & 0x100) val ^= RS_PRIMITIVE;
    }
    for (let i = 255; i < GF_EXP.length; i++) {
      GF_EXP[i] = GF_EXP[i - 255];
    }
  })();

  function normalizeEcc(ecc) {
    const key = String(ecc || 'M').toUpperCase();
    if (key !== 'L' && key !== 'M') {
      throw new RangeError('Unsupported QR ECC level: ' + key);
    }
    return key;
  }

  function encodeUtf8(text) {
    if (typeof text !== 'string' || text.length === 0) {
      throw new TypeError('QR payload must be a non-empty string');
    }
    if (typeof TextEncoder !== 'undefined') {
      return new TextEncoder().encode(text);
    }
    // Fallback UTF-8 encoder for minimal JS runtimes without TextEncoder.
    const out = [];
    for (let i = 0; i < text.length; i++) {
      let cp = text.codePointAt(i);
      if (cp > 0xFFFF) i++;
      if (cp <= 0x7F) {
        out.push(cp);
      } else if (cp <= 0x7FF) {
        out.push(0xC0 | (cp >> 6), 0x80 | (cp & 0x3F));
      } else if (cp <= 0xFFFF) {
        out.push(0xE0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3F), 0x80 | (cp & 0x3F));
      } else {
        out.push(
          0xF0 | (cp >> 18),
          0x80 | ((cp >> 12) & 0x3F),
          0x80 | ((cp >> 6) & 0x3F),
          0x80 | (cp & 0x3F)
        );
      }
    }
    return Uint8Array.from(out);
  }

  function dataCodewords(version, ecc) {
    const spec = ECC_SPEC[ecc];
    return TOTAL_CODEWORDS[version] - spec.ecPerBlock[version] * spec.blocks[version];
  }

  function byteCapacity(version, ecc) {
    if (version < MIN_VERSION || version > MAX_VERSION) {
      throw new RangeError('Unsupported QR version: ' + version);
    }
    return dataCodewords(version, normalizeEcc(ecc)) - 2;
  }

  function maxByteCapacity(ecc) {
    return byteCapacity(MAX_VERSION, normalizeEcc(ecc));
  }

  function chooseEcc(utf8) {
    if (!utf8 || utf8.length === 0) {
      throw new TypeError('QR payload must not be empty');
    }
    if (utf8.length <= maxByteCapacity('M')) return 'M';
    if (utf8.length <= maxByteCapacity('L')) return 'L';
    throw new RangeError(
      'QR payload too long (' + utf8.length + ' bytes); max Version 7 capacity is ' + maxByteCapacity('L') + ' bytes'
    );
  }

  function selectVersion(byteLen, ecc) {
    for (let v = MIN_VERSION; v <= MAX_VERSION; v++) {
      if (byteLen <= byteCapacity(v, ecc)) return v;
    }
    throw new RangeError(
      'QR payload too long (' + byteLen + ' bytes) for ECC ' + ecc + ' (max ' + maxByteCapacity(ecc) + ' bytes in Version ' + MAX_VERSION + ')'
    );
  }

  function gfMul(a, b) {
    if (a === 0 || b === 0) return 0;
    return GF_EXP[GF_LOG[a] + GF_LOG[b]];
  }

  function rsGeneratorPoly(degree) {
    const poly = new Uint8Array(degree);
    poly[degree - 1] = 1;
    let root = 1;
    for (let i = 0; i < degree; i++) {
      for (let j = 0; j < degree; j++) {
        poly[j] = gfMul(poly[j], root);
        if (j + 1 < degree) poly[j] ^= poly[j + 1];
      }
      root = gfMul(root, 2);
    }
    return poly;
  }

  function rsComputeRemainder(data, generator) {
    const rem = new Uint8Array(generator.length);
    for (let k = 0; k < data.length; k++) {
      const factor = data[k] ^ rem[0];
      rem.copyWithin(0, 1);
      rem[rem.length - 1] = 0;
      for (let i = 0; i < generator.length; i++) {
        rem[i] ^= gfMul(generator[i], factor);
      }
    }
    return rem;
  }

  function appendBits(bits, pos, value, length) {
    for (let i = length - 1; i >= 0; i--) {
      bits[pos++] = (value >>> i) & 1;
    }
    return pos;
  }

  function buildDataCodewords(utf8, dataCwCount) {
    const totalBits = dataCwCount * 8;
    const bits = new Uint8Array(totalBits);
    let pos = 0;
    pos = appendBits(bits, pos, 0b0100, 4);
    pos = appendBits(bits, pos, utf8.length, 8);
    for (let i = 0; i < utf8.length; i++) {
      pos = appendBits(bits, pos, utf8[i], 8);
    }
    const termLen = Math.min(4, totalBits - pos);
    pos = appendBits(bits, pos, 0, termLen);
    const alignPad = (8 - (pos % 8)) % 8;
    pos = appendBits(bits, pos, 0, alignPad);

    const out = new Uint8Array(dataCwCount);
    const byteCount = pos / 8;
    for (let i = 0; i < byteCount; i++) {
      let v = 0;
      for (let b = 0; b < 8; b++) {
        v = (v << 1) | bits[i * 8 + b];
      }
      out[i] = v;
    }
    for (let i = byteCount; i < dataCwCount; i++) {
      out[i] = ((i - byteCount) & 1) === 0 ? 0xEC : 0x11;
    }
    return out;
  }

  function interleaveWithEcc(dataCw, version, ecc) {
    const spec = ECC_SPEC[ecc];
    const blocks = spec.blocks[version];
    const ecLen = spec.ecPerBlock[version];
    const dataPerBlock = dataCw.length / blocks;
    if (dataPerBlock !== Math.floor(dataPerBlock)) {
      throw new Error('Unexpected uneven block split for V' + version + ' ECC ' + ecc);
    }

    const generator = rsGeneratorPoly(ecLen);
    const dataBlocks = [];
    const ecBlocks = [];
    for (let b = 0; b < blocks; b++) {
      const slice = dataCw.subarray(b * dataPerBlock, (b + 1) * dataPerBlock);
      dataBlocks.push(slice);
      ecBlocks.push(rsComputeRemainder(slice, generator));
    }

    const result = new Uint8Array(TOTAL_CODEWORDS[version]);
    let k = 0;
    for (let i = 0; i < dataPerBlock; i++) {
      for (let b = 0; b < blocks; b++) {
        result[k++] = dataBlocks[b][i];
      }
    }
    for (let i = 0; i < ecLen; i++) {
      for (let b = 0; b < blocks; b++) {
        result[k++] = ecBlocks[b][i];
      }
    }
    return result;
  }

  function setFn(modules, isFunction, size, x, y, dark) {
    const idx = y * size + x;
    modules[idx] = dark ? 1 : 0;
    isFunction[idx] = 1;
  }

  function drawFinder(modules, isFunction, size, cx, cy) {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const x = cx + dx;
        const y = cy + dy;
        if (x < 0 || x >= size || y < 0 || y >= size) continue;
        const dist = Math.max(Math.abs(dx), Math.abs(dy));
        setFn(modules, isFunction, size, x, y, dist !== 2 && dist !== 4);
      }
    }
  }

  function drawAlignment(modules, isFunction, size, cx, cy) {
    for (let dy = -2; dy <= 2; dy++) {
      for (let dx = -2; dx <= 2; dx++) {
        const dist = Math.max(Math.abs(dx), Math.abs(dy));
        setFn(modules, isFunction, size, cx + dx, cy + dy, dist !== 1);
      }
    }
  }

  function computeFormatBits(ecc, mask) {
    const data = (ECC_SPEC[ecc].formatBits << 3) | mask;
    let rem = data;
    for (let i = 0; i < 10; i++) {
      rem = (rem << 1) ^ (((rem >>> 9) & 1) * FORMAT_GENERATOR);
    }
    return ((data << 10) | rem) ^ FORMAT_MASK;
  }

  function computeVersionBits(version) {
    let rem = version;
    for (let i = 0; i < 12; i++) {
      rem = (rem << 1) ^ (((rem >>> 11) & 1) * VERSION_GENERATOR);
    }
    return (version << 12) | rem;
  }

  function drawFunctionPatterns(modules, isFunction, version, size) {
    for (let i = 0; i < size; i++) {
      setFn(modules, isFunction, size, 6, i, (i & 1) === 0);
      setFn(modules, isFunction, size, i, 6, (i & 1) === 0);
    }

    drawFinder(modules, isFunction, size, 3, 3);
    drawFinder(modules, isFunction, size, size - 4, 3);
    drawFinder(modules, isFunction, size, 3, size - 4);

    const centers = ALIGNMENT_CENTERS[version];
    const last = centers.length - 1;
    for (let i = 0; i < centers.length; i++) {
      for (let j = 0; j < centers.length; j++) {
        if ((i === 0 && j === 0) || (i === 0 && j === last) || (i === last && j === 0)) continue;
        drawAlignment(modules, isFunction, size, centers[j], centers[i]);
      }
    }

    for (let i = 0; i <= 5; i++) setFn(modules, isFunction, size, 8, i, false);
    setFn(modules, isFunction, size, 8, 7, false);
    setFn(modules, isFunction, size, 8, 8, false);
    setFn(modules, isFunction, size, 7, 8, false);
    for (let i = 9; i < 15; i++) setFn(modules, isFunction, size, 14 - i, 8, false);
    for (let i = 0; i < 8; i++) setFn(modules, isFunction, size, size - 1 - i, 8, false);
    for (let i = 8; i < 15; i++) setFn(modules, isFunction, size, 8, size - 15 + i, false);
    setFn(modules, isFunction, size, 8, size - 8, true);

    if (version >= 7) {
      const verBits = computeVersionBits(version);
      for (let i = 0; i < 18; i++) {
        const bit = ((verBits >>> i) & 1) !== 0;
        const a = size - 11 + (i % 3);
        const b = Math.floor(i / 3);
        setFn(modules, isFunction, size, b, a, bit);
        setFn(modules, isFunction, size, a, b, bit);
      }
    }
  }

  function drawFormatBits(modules, size, ecc, mask) {
    const bits = computeFormatBits(ecc, mask);
    for (let i = 0; i <= 5; i++) modules[i * size + 8] = (bits >>> i) & 1;
    modules[7 * size + 8] = (bits >>> 6) & 1;
    modules[8 * size + 8] = (bits >>> 7) & 1;
    modules[8 * size + 7] = (bits >>> 8) & 1;
    for (let i = 9; i < 15; i++) modules[8 * size + (14 - i)] = (bits >>> i) & 1;
    for (let i = 0; i < 8; i++) modules[8 * size + (size - 1 - i)] = (bits >>> i) & 1;
    for (let i = 8; i < 15; i++) modules[(size - 15 + i) * size + 8] = (bits >>> i) & 1;
    modules[(size - 8) * size + 8] = 1;
  }

  function drawCodewords(modules, isFunction, data, size) {
    let bitIdx = 0;
    const totalBits = data.length * 8;
    for (let right = size - 1; right >= 1; right -= 2) {
      if (right === 6) right = 5;
      for (let vert = 0; vert < size; vert++) {
        for (let j = 0; j < 2; j++) {
          const x = right - j;
          const upward = ((right + 1) & 2) === 0;
          const y = upward ? size - 1 - vert : vert;
          const idx = y * size + x;
          if (!isFunction[idx] && bitIdx < totalBits) {
            modules[idx] = (data[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1;
            bitIdx++;
          }
        }
      }
    }
  }

  function maskPredicate(mask, x, y) {
    switch (mask) {
      case 0: return ((x + y) & 1) === 0;
      case 1: return (y & 1) === 0;
      case 2: return (x % 3) === 0;
      case 3: return ((x + y) % 3) === 0;
      case 4: return (((y >>> 1) + Math.floor(x / 3)) & 1) === 0;
      case 5: return ((x * y) % 2) + ((x * y) % 3) === 0;
      case 6: return ((((x * y) % 2) + ((x * y) % 3)) & 1) === 0;
      case 7: return ((((x + y) & 1) + ((x * y) % 3)) & 1) === 0;
      default: throw new RangeError('Invalid QR mask: ' + mask);
    }
  }

  function applyMask(modules, isFunction, size, mask) {
    for (let y = 0; y < size; y++) {
      const row = y * size;
      for (let x = 0; x < size; x++) {
        const idx = row + x;
        if (!isFunction[idx] && maskPredicate(mask, x, y)) {
          modules[idx] ^= 1;
        }
      }
    }
  }

  function isDarkQuiet(modules, size, x, y) {
    if (x < 0 || x >= size || y < 0 || y >= size) return 0;
    return modules[y * size + x];
  }

  function matchesFinderRatio(modules, size, startX, startY, dx, dy, leadingWhite) {
    const pattern = leadingWhite ? 0b00001011101 : 0b10111010000;
    for (let i = 0; i < 11; i++) {
      const expected = (pattern >>> (10 - i)) & 1;
      if (isDarkQuiet(modules, size, startX + i * dx, startY + i * dy) !== expected) {
        return false;
      }
    }
    return true;
  }

  function computePenalty(modules, size) {
    let penalty = 0;
    for (let y = 0; y < size; y++) {
      let runColor = modules[y * size];
      let runLen = 1;
      for (let x = 1; x < size; x++) {
        const cur = modules[y * size + x];
        if (cur === runColor) {
          runLen++;
        } else {
          if (runLen >= 5) penalty += 3 + (runLen - 5);
          runColor = cur;
          runLen = 1;
        }
      }
      if (runLen >= 5) penalty += 3 + (runLen - 5);
    }
    for (let x = 0; x < size; x++) {
      let runColor = modules[x];
      let runLen = 1;
      for (let y = 1; y < size; y++) {
        const cur = modules[y * size + x];
        if (cur === runColor) {
          runLen++;
        } else {
          if (runLen >= 5) penalty += 3 + (runLen - 5);
          runColor = cur;
          runLen = 1;
        }
      }
      if (runLen >= 5) penalty += 3 + (runLen - 5);
    }

    for (let y = 0; y < size - 1; y++) {
      for (let x = 0; x < size - 1; x++) {
        const c = modules[y * size + x];
        if (
          c === modules[y * size + x + 1] &&
          c === modules[(y + 1) * size + x] &&
          c === modules[(y + 1) * size + x + 1]
        ) {
          penalty += 3;
        }
      }
    }

    for (let y = 0; y < size; y++) {
      for (let x = -4; x <= size - 7; x++) {
        if (matchesFinderRatio(modules, size, x, y, 1, 0, true)) penalty += 40;
        if (matchesFinderRatio(modules, size, x, y, 1, 0, false)) penalty += 40;
      }
    }
    for (let x = 0; x < size; x++) {
      for (let y = -4; y <= size - 7; y++) {
        if (matchesFinderRatio(modules, size, x, y, 0, 1, true)) penalty += 40;
        if (matchesFinderRatio(modules, size, x, y, 0, 1, false)) penalty += 40;
      }
    }

    let dark = 0;
    for (let i = 0; i < modules.length; i++) dark += modules[i];
    const total = size * size;
    const k = Math.floor(Math.abs(dark * 20 - total * 10) / total);
    penalty += k * 10;
    return penalty;
  }

  function encodeBytes(utf8, ecc) {
    if (!utf8 || utf8.length === 0) {
      throw new TypeError('QR payload must not be empty');
    }
    const level = normalizeEcc(ecc);
    const version = selectVersion(utf8.length, level);
    const size = 4 * version + 17;
    const dataCw = buildDataCodewords(utf8, dataCodewords(version, level));
    const allCw = interleaveWithEcc(dataCw, version, level);

    const baseModules = new Uint8Array(size * size);
    const isFunction = new Uint8Array(size * size);
    drawFunctionPatterns(baseModules, isFunction, version, size);
    drawCodewords(baseModules, isFunction, allCw, size);

    let bestMask = 0;
    let bestPenalty = Infinity;
    let bestModules = null;

    for (let mask = 0; mask < 8; mask++) {
      const candidate = baseModules.slice();
      applyMask(candidate, isFunction, size, mask);
      drawFormatBits(candidate, size, level, mask);
      const penalty = computePenalty(candidate, size);
      if (penalty < bestPenalty) {
        bestPenalty = penalty;
        bestMask = mask;
        bestModules = candidate;
      }
    }

    return {
      version: version,
      ecc: level,
      mask: bestMask,
      size: size,
      modules: bestModules,
    };
  }

  function encode(text, ecc) {
    return encodeBytes(encodeUtf8(text), normalizeEcc(ecc));
  }

  function encodeAuto(text) {
    const utf8 = encodeUtf8(text);
    return encodeBytes(utf8, chooseEcc(utf8));
  }

  function buildPathData(qr) {
    const size = qr.size | 0;
    const mods = qr.modules;
    const parts = [];
    for (let y = 0; y < size; y++) {
      const py = (y + QUIET_ZONE) | 0;
      const row = y * size;
      let x = 0;
      while (x < size) {
        if (!mods[row + x]) {
          x++;
          continue;
        }
        const start = x;
        while (x < size && mods[row + x]) x++;
        const px = (start + QUIET_ZONE) | 0;
        const w = (x - start) | 0;
        parts.push('M' + px + ' ' + py + 'h' + w + 'v1h-' + w + 'z');
      }
    }
    return parts.join('');
  }

  function sanitizePixelSize(raw) {
    const n = Number(raw);
    if (!Number.isFinite(n) || n <= 0) return 208;
    return Math.max(64, Math.min(1024, Math.round(n)));
  }

  function renderMatrixSvgElement(qr, opts) {
    if (!root || !root.document || typeof root.document.createElementNS !== 'function') {
      throw new Error('DOM createElementNS is unavailable in this environment');
    }
    const ns = 'http://www.w3.org/2000/svg';
    const total = (qr.size + QUIET_ZONE * 2) | 0;
    const px = sanitizePixelSize(opts && opts.pixelSize);

    const svg = root.document.createElementNS(ns, 'svg');
    svg.setAttribute('xmlns', ns);
    svg.setAttribute('viewBox', '0 0 ' + total + ' ' + total);
    svg.setAttribute('width', String(px));
    svg.setAttribute('height', String(px));
    svg.setAttribute('shape-rendering', 'crispEdges');
    svg.setAttribute('role', 'img');
    svg.setAttribute('aria-label', 'Pairing QR Code');
    svg.style.display = 'block';
    svg.style.maxWidth = '100%';
    svg.style.height = 'auto';
    svg.style.borderRadius = '6px';

    const bg = root.document.createElementNS(ns, 'rect');
    bg.setAttribute('x', '0');
    bg.setAttribute('y', '0');
    bg.setAttribute('width', String(total));
    bg.setAttribute('height', String(total));
    bg.setAttribute('fill', '#FFFFFF');
    svg.appendChild(bg);

    const path = root.document.createElementNS(ns, 'path');
    path.setAttribute('d', buildPathData(qr));
    path.setAttribute('fill', '#000000');
    svg.appendChild(path);

    return svg;
  }

  function renderSvgElement(text, opts) {
    const qr = (opts && opts.ecc) ? encode(text, opts.ecc) : encodeAuto(text);
    return renderMatrixSvgElement(qr, opts);
  }

  function renderSvgMarkup(text, opts) {
    const qr = (opts && opts.ecc) ? encode(text, opts.ecc) : encodeAuto(text);
    const total = (qr.size + QUIET_ZONE * 2) | 0;
    const px = sanitizePixelSize(opts && opts.pixelSize);
    const d = buildPathData(qr);
    return (
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ' + total + ' ' + total + '" ' +
      'width="' + px + '" height="' + px + '" shape-rendering="crispEdges" role="img" aria-label="Pairing QR Code">' +
      '<rect x="0" y="0" width="' + total + '" height="' + total + '" fill="#FFFFFF"/>' +
      '<path d="' + d + '" fill="#000000"/>' +
      '</svg>'
    );
  }

  function toBitString(qr) {
    let s = '';
    for (let i = 0; i < qr.modules.length; i++) {
      s += qr.modules[i] ? '1' : '0';
    }
    return s;
  }

  const api = {
    MIN_VERSION: MIN_VERSION,
    MAX_VERSION: MAX_VERSION,
    QUIET_ZONE: QUIET_ZONE,
    byteCapacity: byteCapacity,
    maxByteCapacity: maxByteCapacity,
    encodeBytes: encodeBytes,
    encode: encode,
    encodeAuto: encodeAuto,
    buildPathData: buildPathData,
    renderMatrixSvgElement: renderMatrixSvgElement,
    renderSvgElement: renderSvgElement,
    renderSvgMarkup: renderSvgMarkup,
    toBitString: toBitString,
    _internal: {
      computeFormatBits: computeFormatBits,
      computeVersionBits: computeVersionBits,
      rsGeneratorPoly: rsGeneratorPoly,
      rsComputeRemainder: rsComputeRemainder,
      gfMul: gfMul,
      dataCodewords: dataCodewords,
    },
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.QrRender = api;
  }
})(typeof window !== 'undefined' ? window : globalThis);
