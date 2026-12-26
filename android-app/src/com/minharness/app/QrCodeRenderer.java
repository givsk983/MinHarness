package com.minharness.app;

import android.graphics.Bitmap;
import android.graphics.Color;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;

/**
 * Pure zero-dependency ISO/IEC 18004 QR Code encoder and crisp Bitmap renderer.
 * Supports Byte Mode for Versions 2-7 and Error Correction Levels L / M.
 */
public final class QrCodeRenderer {
    public static final int MIN_VERSION = 2;
    public static final int MAX_VERSION = 7;
    public static final int QUIET_ZONE_MODULES = 4;
    private static final int MAX_BITMAP_PX = 2048;

    private static final int FORMAT_GENERATOR = 0x537;
    private static final int FORMAT_MASK = 0x5412;
    private static final int VERSION_GENERATOR = 0x1F25;
    private static final int RS_PRIMITIVE = 0x11D;

    // Indexed by version (entries 0 and 1 unused).
    private static final int[] TOTAL_CODEWORDS = { 0, 0, 44, 70, 100, 134, 172, 196 };
    private static final int[] EC_CODEWORDS_PER_BLOCK_L = { 0, 0, 10, 15, 20, 26, 18, 20 };
    private static final int[] NUM_BLOCKS_L = { 0, 0, 1, 1, 1, 1, 2, 2 };
    private static final int[] EC_CODEWORDS_PER_BLOCK_M = { 0, 0, 16, 26, 18, 24, 16, 18 };
    private static final int[] NUM_BLOCKS_M = { 0, 0, 1, 1, 2, 2, 4, 4 };
    private static final int[][] ALIGNMENT_CENTERS = {
        {},
        {},
        { 6, 18 },
        { 6, 22 },
        { 6, 26 },
        { 6, 30 },
        { 6, 34 },
        { 6, 22, 38 }
    };

    private static final int[] GF_EXP = new int[512];
    private static final int[] GF_LOG = new int[256];

    static {
        int val = 1;
        for (int i = 0; i < 255; i++) {
            GF_EXP[i] = val;
            GF_LOG[val] = i;
            val <<= 1;
            if ((val & 0x100) != 0) {
                val ^= RS_PRIMITIVE;
            }
        }
        for (int i = 255; i < GF_EXP.length; i++) {
            GF_EXP[i] = GF_EXP[i - 255];
        }
    }

    public enum Ecc {
        /** ~7% error correction capacity. */
        L(1),
        /** ~15% error correction capacity. */
        M(0);

        public final int formatBits;

        Ecc(int formatBits) {
            this.formatBits = formatBits;
        }
    }

    public static final class QrMatrix {
        public final int version;
        public final Ecc ecc;
        public final int mask;
        public final int size;
        private final boolean[] modules;

        QrMatrix(int version, Ecc ecc, int mask, int size, boolean[] modules) {
            this.version = version;
            this.ecc = ecc;
            this.mask = mask;
            this.size = size;
            this.modules = modules;
        }

        public boolean get(int x, int y) {
            if (x < 0 || x >= size || y < 0 || y >= size) {
                throw new IndexOutOfBoundsException("QR coordinate out of bounds: (" + x + "," + y + ") for size " + size);
            }
            return modules[y * size + x];
        }

        public String toBitString() {
            StringBuilder sb = new StringBuilder(modules.length);
            for (boolean m : modules) {
                sb.append(m ? '1' : '0');
            }
            return sb.toString();
        }
    }

    private QrCodeRenderer() {}

    public static int maxByteCapacity(Ecc ecc) {
        if (ecc == null) {
            throw new IllegalArgumentException("ECC level must not be null");
        }
        return dataCodewords(MAX_VERSION, ecc) - 2;
    }

    public static int byteCapacity(int version, Ecc ecc) {
        if (version < MIN_VERSION || version > MAX_VERSION) {
            throw new IllegalArgumentException("Unsupported QR version: " + version);
        }
        if (ecc == null) {
            throw new IllegalArgumentException("ECC level must not be null");
        }
        // Byte mode uses 4 mode bits + 8 length bits (12 bits -> 2 bytes reserved before byte payload boundary).
        return dataCodewords(version, ecc) - 2;
    }

    public static Ecc chooseEcc(byte[] utf8Bytes) {
        if (utf8Bytes == null || utf8Bytes.length == 0) {
            throw new IllegalArgumentException("QR payload must not be empty");
        }
        if (utf8Bytes.length <= maxByteCapacity(Ecc.M)) {
            return Ecc.M;
        }
        if (utf8Bytes.length <= maxByteCapacity(Ecc.L)) {
            return Ecc.L;
        }
        throw new IllegalArgumentException(
            "QR payload too long (" + utf8Bytes.length + " bytes); max Version 7 capacity is " + maxByteCapacity(Ecc.L) + " bytes"
        );
    }

    public static QrMatrix encodeAuto(String text) {
        if (text == null || text.isEmpty()) {
            throw new IllegalArgumentException("QR payload must not be empty");
        }
        byte[] utf8 = text.getBytes(StandardCharsets.UTF_8);
        return encodeBytes(utf8, chooseEcc(utf8));
    }

    public static QrMatrix encode(String text, Ecc ecc) {
        if (text == null || text.isEmpty()) {
            throw new IllegalArgumentException("QR payload must not be empty");
        }
        if (ecc == null) {
            throw new IllegalArgumentException("ECC level must not be null");
        }
        return encodeBytes(text.getBytes(StandardCharsets.UTF_8), ecc);
    }

    public static QrMatrix encodeBytes(byte[] utf8, Ecc ecc) {
        if (utf8 == null || utf8.length == 0) {
            throw new IllegalArgumentException("QR payload must not be empty");
        }
        if (ecc == null) {
            throw new IllegalArgumentException("ECC level must not be null");
        }
        int version = selectVersion(utf8.length, ecc);
        int size = 4 * version + 17;
        int dataCwCount = dataCodewords(version, ecc);
        byte[] dataCw = buildDataCodewords(utf8, dataCwCount);
        byte[] allCw = interleaveWithEcc(dataCw, version, ecc);

        boolean[] baseModules = new boolean[size * size];
        boolean[] isFunction = new boolean[size * size];
        drawFunctionPatterns(baseModules, isFunction, version, size);
        drawCodewords(baseModules, isFunction, allCw, size);

        int bestMask = 0;
        int bestPenalty = Integer.MAX_VALUE;
        boolean[] bestModules = null;

        for (int mask = 0; mask < 8; mask++) {
            boolean[] candidate = Arrays.copyOf(baseModules, baseModules.length);
            applyMask(candidate, isFunction, size, mask);
            drawFormatBits(candidate, size, ecc, mask);
            int penalty = computePenalty(candidate, size);
            if (penalty < bestPenalty) {
                bestPenalty = penalty;
                bestMask = mask;
                bestModules = candidate;
            }
        }
        return new QrMatrix(version, ecc, bestMask, size, bestModules);
    }

    public static Bitmap renderBitmapAuto(String text, int targetPx) {
        return renderMatrix(encodeAuto(text), targetPx);
    }

    public static Bitmap renderBitmap(String text, Ecc ecc, int targetPx) {
        return renderMatrix(encode(text, ecc), targetPx);
    }

    public static Bitmap renderMatrix(QrMatrix qr, int targetPx) {
        if (qr == null) {
            throw new IllegalArgumentException("QR matrix must not be null");
        }
        if (targetPx <= 0) {
            throw new IllegalArgumentException("QR targetPx must be positive: " + targetPx);
        }
        int totalModules = qr.size + QUIET_ZONE_MODULES * 2;
        int safeTarget = Math.min(targetPx, MAX_BITMAP_PX);
        int scale = Math.max(1, safeTarget / totalModules);
        int dim = totalModules * scale;
        if (dim > MAX_BITMAP_PX) {
            scale = Math.max(1, MAX_BITMAP_PX / totalModules);
            dim = totalModules * scale;
        }
        int[] pixels = new int[dim * dim];
        Arrays.fill(pixels, Color.WHITE);

        for (int y = 0; y < qr.size; y++) {
            int pyBase = (y + QUIET_ZONE_MODULES) * scale;
            for (int x = 0; x < qr.size; x++) {
                if (!qr.modules[y * qr.size + x]) {
                    continue;
                }
                int pxBase = (x + QUIET_ZONE_MODULES) * scale;
                for (int dy = 0; dy < scale; dy++) {
                    int rowOffset = (pyBase + dy) * dim + pxBase;
                    Arrays.fill(pixels, rowOffset, rowOffset + scale, Color.BLACK);
                }
            }
        }
        return Bitmap.createBitmap(pixels, dim, dim, Bitmap.Config.ARGB_8888);
    }

    private static int selectVersion(int byteLen, Ecc ecc) {
        for (int v = MIN_VERSION; v <= MAX_VERSION; v++) {
            if (byteLen <= byteCapacity(v, ecc)) {
                return v;
            }
        }
        throw new IllegalArgumentException(
            "QR payload too long (" + byteLen + " bytes) for ECC " + ecc + " (max " + maxByteCapacity(ecc) + " bytes in Version " + MAX_VERSION + ")"
        );
    }

    private static int dataCodewords(int version, Ecc ecc) {
        int ecPerBlock = (ecc == Ecc.L) ? EC_CODEWORDS_PER_BLOCK_L[version] : EC_CODEWORDS_PER_BLOCK_M[version];
        int blocks = (ecc == Ecc.L) ? NUM_BLOCKS_L[version] : NUM_BLOCKS_M[version];
        return TOTAL_CODEWORDS[version] - ecPerBlock * blocks;
    }

    private static byte[] buildDataCodewords(byte[] utf8, int dataCwCount) {
        int totalBits = dataCwCount * 8;
        int[] bits = new int[totalBits];
        int pos = 0;
        pos = appendBits(bits, pos, 0b0100, 4); // Byte mode indicator
        pos = appendBits(bits, pos, utf8.length, 8); // Character count (V1-V9 byte mode = 8 bits)
        for (byte b : utf8) {
            pos = appendBits(bits, pos, b & 0xFF, 8);
        }
        int terminatorLen = Math.min(4, totalBits - pos);
        pos = appendBits(bits, pos, 0, terminatorLen);
        int alignPad = (8 - (pos % 8)) % 8;
        pos = appendBits(bits, pos, 0, alignPad);

        byte[] out = new byte[dataCwCount];
        int byteCount = pos / 8;
        for (int i = 0; i < byteCount; i++) {
            int v = 0;
            for (int b = 0; b < 8; b++) {
                v = (v << 1) | bits[i * 8 + b];
            }
            out[i] = (byte) v;
        }
        for (int i = byteCount; i < dataCwCount; i++) {
            out[i] = (byte) (((i - byteCount) & 1) == 0 ? 0xEC : 0x11);
        }
        return out;
    }

    private static int appendBits(int[] bits, int pos, int value, int length) {
        for (int i = length - 1; i >= 0; i--) {
            bits[pos++] = (value >>> i) & 1;
        }
        return pos;
    }

    private static byte[] interleaveWithEcc(byte[] dataCw, int version, Ecc ecc) {
        int blocks = (ecc == Ecc.L) ? NUM_BLOCKS_L[version] : NUM_BLOCKS_M[version];
        int ecLen = (ecc == Ecc.L) ? EC_CODEWORDS_PER_BLOCK_L[version] : EC_CODEWORDS_PER_BLOCK_M[version];
        int dataPerBlock = dataCw.length / blocks;
        if (dataPerBlock * blocks != dataCw.length) {
            throw new IllegalStateException("Unexpected uneven block split for V" + version + " ECC " + ecc);
        }

        byte[][] dataBlocks = new byte[blocks][dataPerBlock];
        byte[][] ecBlocks = new byte[blocks][ecLen];
        int[] generator = rsGeneratorPoly(ecLen);
        for (int b = 0; b < blocks; b++) {
            System.arraycopy(dataCw, b * dataPerBlock, dataBlocks[b], 0, dataPerBlock);
            ecBlocks[b] = rsComputeRemainder(dataBlocks[b], generator);
        }

        byte[] result = new byte[TOTAL_CODEWORDS[version]];
        int k = 0;
        for (int i = 0; i < dataPerBlock; i++) {
            for (int b = 0; b < blocks; b++) {
                result[k++] = dataBlocks[b][i];
            }
        }
        for (int i = 0; i < ecLen; i++) {
            for (int b = 0; b < blocks; b++) {
                result[k++] = ecBlocks[b][i];
            }
        }
        return result;
    }

    private static int gfMul(int a, int b) {
        if (a == 0 || b == 0) {
            return 0;
        }
        return GF_EXP[GF_LOG[a] + GF_LOG[b]];
    }

    private static int[] rsGeneratorPoly(int degree) {
        int[] poly = new int[degree];
        poly[degree - 1] = 1;
        int root = 1;
        for (int i = 0; i < degree; i++) {
            for (int j = 0; j < degree; j++) {
                poly[j] = gfMul(poly[j], root);
                if (j + 1 < degree) {
                    poly[j] ^= poly[j + 1];
                }
            }
            root = gfMul(root, 2);
        }
        return poly;
    }

    private static byte[] rsComputeRemainder(byte[] data, int[] generator) {
        int[] rem = new int[generator.length];
        for (byte b : data) {
            int factor = (b & 0xFF) ^ rem[0];
            System.arraycopy(rem, 1, rem, 0, rem.length - 1);
            rem[rem.length - 1] = 0;
            for (int i = 0; i < generator.length; i++) {
                rem[i] ^= gfMul(generator[i], factor);
            }
        }
        byte[] out = new byte[generator.length];
        for (int i = 0; i < rem.length; i++) {
            out[i] = (byte) rem[i];
        }
        return out;
    }

    private static void setFunction(boolean[] modules, boolean[] isFunction, int size, int x, int y, boolean dark) {
        int idx = y * size + x;
        modules[idx] = dark;
        isFunction[idx] = true;
    }

    private static void drawFunctionPatterns(boolean[] modules, boolean[] isFunction, int version, int size) {
        // Timing patterns
        for (int i = 0; i < size; i++) {
            setFunction(modules, isFunction, size, 6, i, (i & 1) == 0);
            setFunction(modules, isFunction, size, i, 6, (i & 1) == 0);
        }

        // Three finder patterns + separators
        drawFinderPattern(modules, isFunction, size, 3, 3);
        drawFinderPattern(modules, isFunction, size, size - 4, 3);
        drawFinderPattern(modules, isFunction, size, 3, size - 4);

        // Alignment patterns (skip corners overlapping finder patterns)
        int[] centers = ALIGNMENT_CENTERS[version];
        int last = centers.length - 1;
        for (int i = 0; i < centers.length; i++) {
            for (int j = 0; j < centers.length; j++) {
                if ((i == 0 && j == 0) || (i == 0 && j == last) || (i == last && j == 0)) {
                    continue;
                }
                drawAlignmentPattern(modules, isFunction, size, centers[j], centers[i]);
            }
        }

        // Reserve format info modules (written per mask later)
        for (int i = 0; i <= 5; i++) {
            setFunction(modules, isFunction, size, 8, i, false);
        }
        setFunction(modules, isFunction, size, 8, 7, false);
        setFunction(modules, isFunction, size, 8, 8, false);
        setFunction(modules, isFunction, size, 7, 8, false);
        for (int i = 9; i < 15; i++) {
            setFunction(modules, isFunction, size, 14 - i, 8, false);
        }
        for (int i = 0; i < 8; i++) {
            setFunction(modules, isFunction, size, size - 1 - i, 8, false);
        }
        for (int i = 8; i < 15; i++) {
            setFunction(modules, isFunction, size, 8, size - 15 + i, false);
        }
        // Dark module
        setFunction(modules, isFunction, size, 8, size - 8, true);

        // Version info (Version >= 7 only)
        if (version >= 7) {
            int verBits = computeVersionBits(version);
            for (int i = 0; i < 18; i++) {
                boolean bit = ((verBits >>> i) & 1) != 0;
                int a = size - 11 + (i % 3);
                int b = i / 3;
                setFunction(modules, isFunction, size, b, a, bit);
                setFunction(modules, isFunction, size, a, b, bit);
            }
        }
    }

    private static void drawFinderPattern(boolean[] modules, boolean[] isFunction, int size, int cx, int cy) {
        for (int dy = -4; dy <= 4; dy++) {
            for (int dx = -4; dx <= 4; dx++) {
                int x = cx + dx;
                int y = cy + dy;
                if (x < 0 || x >= size || y < 0 || y >= size) {
                    continue;
                }
                int dist = Math.max(Math.abs(dx), Math.abs(dy));
                boolean dark = (dist != 2 && dist != 4);
                setFunction(modules, isFunction, size, x, y, dark);
            }
        }
    }

    private static void drawAlignmentPattern(boolean[] modules, boolean[] isFunction, int size, int cx, int cy) {
        for (int dy = -2; dy <= 2; dy++) {
            for (int dx = -2; dx <= 2; dx++) {
                int dist = Math.max(Math.abs(dx), Math.abs(dy));
                setFunction(modules, isFunction, size, cx + dx, cy + dy, dist != 1);
            }
        }
    }

    private static int computeFormatBits(Ecc ecc, int mask) {
        int data = (ecc.formatBits << 3) | mask;
        int rem = data;
        for (int i = 0; i < 10; i++) {
            rem = (rem << 1) ^ (((rem >>> 9) & 1) * FORMAT_GENERATOR);
        }
        return ((data << 10) | rem) ^ FORMAT_MASK;
    }

    private static int computeVersionBits(int version) {
        int rem = version;
        for (int i = 0; i < 12; i++) {
            rem = (rem << 1) ^ (((rem >>> 11) & 1) * VERSION_GENERATOR);
        }
        return (version << 12) | rem;
    }

    private static void drawFormatBits(boolean[] modules, int size, Ecc ecc, int mask) {
        int bits = computeFormatBits(ecc, mask);
        for (int i = 0; i <= 5; i++) {
            modules[i * size + 8] = ((bits >>> i) & 1) != 0;
        }
        modules[7 * size + 8] = ((bits >>> 6) & 1) != 0;
        modules[8 * size + 8] = ((bits >>> 7) & 1) != 0;
        modules[8 * size + 7] = ((bits >>> 8) & 1) != 0;
        for (int i = 9; i < 15; i++) {
            modules[8 * size + (14 - i)] = ((bits >>> i) & 1) != 0;
        }
        for (int i = 0; i < 8; i++) {
            modules[8 * size + (size - 1 - i)] = ((bits >>> i) & 1) != 0;
        }
        for (int i = 8; i < 15; i++) {
            modules[(size - 15 + i) * size + 8] = ((bits >>> i) & 1) != 0;
        }
        modules[(size - 8) * size + 8] = true;
    }

    private static void drawCodewords(boolean[] modules, boolean[] isFunction, byte[] data, int size) {
        int bitIdx = 0;
        int totalBits = data.length * 8;
        for (int right = size - 1; right >= 1; right -= 2) {
            if (right == 6) {
                right = 5;
            }
            for (int vert = 0; vert < size; vert++) {
                for (int j = 0; j < 2; j++) {
                    int x = right - j;
                    boolean upward = ((right + 1) & 2) == 0;
                    int y = upward ? (size - 1 - vert) : vert;
                    int idx = y * size + x;
                    if (!isFunction[idx] && bitIdx < totalBits) {
                        modules[idx] = ((data[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1) != 0;
                        bitIdx++;
                    }
                }
            }
        }
    }

    private static boolean maskPredicate(int mask, int x, int y) {
        switch (mask) {
            case 0: return ((x + y) & 1) == 0;
            case 1: return (y & 1) == 0;
            case 2: return (x % 3) == 0;
            case 3: return ((x + y) % 3) == 0;
            case 4: return (((y >>> 1) + (x / 3)) & 1) == 0;
            case 5: return ((x * y) % 2) + ((x * y) % 3) == 0;
            case 6: return ((((x * y) % 2) + ((x * y) % 3)) & 1) == 0;
            case 7: return ((((x + y) & 1) + ((x * y) % 3)) & 1) == 0;
            default: throw new IllegalArgumentException("Invalid QR mask: " + mask);
        }
    }

    private static void applyMask(boolean[] modules, boolean[] isFunction, int size, int mask) {
        for (int y = 0; y < size; y++) {
            int row = y * size;
            for (int x = 0; x < size; x++) {
                int idx = row + x;
                if (!isFunction[idx] && maskPredicate(mask, x, y)) {
                    modules[idx] = !modules[idx];
                }
            }
        }
    }

    private static boolean isDarkWithQuietZone(boolean[] modules, int size, int x, int y) {
        if (x < 0 || x >= size || y < 0 || y >= size) {
            return false;
        }
        return modules[y * size + x];
    }

    private static boolean matchesFinderRatio(boolean[] modules, int size, int startX, int startY, int dx, int dy, boolean leadingWhite) {
        // Check 11-module finder-like pattern: 00001011101 (leadingWhite=true) or 10111010000 (false).
        int pattern = leadingWhite ? 0b00001011101 : 0b10111010000;
        for (int i = 0; i < 11; i++) {
            boolean expected = ((pattern >>> (10 - i)) & 1) != 0;
            if (isDarkWithQuietZone(modules, size, startX + i * dx, startY + i * dy) != expected) {
                return false;
            }
        }
        return true;
    }

    private static int computePenalty(boolean[] modules, int size) {
        int penalty = 0;

        // Rule N1: adjacent same-color runs of length >= 5 (rows & columns).
        for (int y = 0; y < size; y++) {
            boolean runColor = modules[y * size];
            int runLen = 1;
            for (int x = 1; x < size; x++) {
                boolean cur = modules[y * size + x];
                if (cur == runColor) {
                    runLen++;
                } else {
                    if (runLen >= 5) {
                        penalty += 3 + (runLen - 5);
                    }
                    runColor = cur;
                    runLen = 1;
                }
            }
            if (runLen >= 5) {
                penalty += 3 + (runLen - 5);
            }
        }
        for (int x = 0; x < size; x++) {
            boolean runColor = modules[x];
            int runLen = 1;
            for (int y = 1; y < size; y++) {
                boolean cur = modules[y * size + x];
                if (cur == runColor) {
                    runLen++;
                } else {
                    if (runLen >= 5) {
                        penalty += 3 + (runLen - 5);
                    }
                    runColor = cur;
                    runLen = 1;
                }
            }
            if (runLen >= 5) {
                penalty += 3 + (runLen - 5);
            }
        }

        // Rule N2: 2x2 blocks of identical color.
        for (int y = 0; y < size - 1; y++) {
            for (int x = 0; x < size - 1; x++) {
                boolean c = modules[y * size + x];
                if (c == modules[y * size + x + 1]
                        && c == modules[(y + 1) * size + x]
                        && c == modules[(y + 1) * size + x + 1]) {
                    penalty += 3;
                }
            }
        }

        // Rule N3: finder-like 1:1:3:1:1 patterns with 4 light modules on either side.
        for (int y = 0; y < size; y++) {
            for (int x = -4; x <= size - 7; x++) {
                if (matchesFinderRatio(modules, size, x, y, 1, 0, true)) {
                    penalty += 40;
                }
                if (matchesFinderRatio(modules, size, x, y, 1, 0, false)) {
                    penalty += 40;
                }
            }
        }
        for (int x = 0; x < size; x++) {
            for (int y = -4; y <= size - 7; y++) {
                if (matchesFinderRatio(modules, size, x, y, 0, 1, true)) {
                    penalty += 40;
                }
                if (matchesFinderRatio(modules, size, x, y, 0, 1, false)) {
                    penalty += 40;
                }
            }
        }

        // Rule N4: balance of dark modules around 50% using pure integer arithmetic.
        int dark = 0;
        for (boolean m : modules) {
            if (m) {
                dark++;
            }
        }
        int total = size * size;
        int k = Math.abs(dark * 20 - total * 10) / total;
        penalty += k * 10;
        return penalty;
    }
}
