package com.minharness.app;

import android.content.ContentResolver;
import android.content.Context;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.net.Uri;
import android.provider.OpenableColumns;
import android.util.Base64;
import org.json.JSONObject;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;

/**
 * Reads shared or picked Android Content URIs into MinHarness TaskAttachment JSON payloads
 * using only standard Android SDK APIs (zero third-party dependencies).
 */
final class AttachmentHelper {
    private static final int MAX_IMAGE_DIM = 1600;
    private static final int MAX_TEXT_BYTES = 200 * 1024;
    private static final int MAX_IMAGE_BYTES = 12 * 1024 * 1024;

    private AttachmentHelper() {}

    static JSONObject fromUri(Context ctx, Uri uri) {
        if (ctx == null || uri == null) return null;
        ContentResolver cr = ctx.getContentResolver();
        String name = resolveDisplayName(cr, uri);
        String mime = cr.getType(uri);
        if (mime == null || mime.trim().isEmpty()) {
            mime = guessMimeFromName(name);
        }
        String mimeLow = mime.toLowerCase();

        try {
            if (mimeLow.startsWith("image/")) {
                return readScaledImageAttachment(cr, uri, name);
            }
            if (isLikelyTextMime(mimeLow, name)) {
                return readTextAttachment(cr, uri, name, mime);
            }
            // Fallback probe: inspect prefix bytes to see if file is UTF-8 plain text/code
            JSONObject probed = readTextAttachment(cr, uri, name, "text/plain");
            if (probed != null) {
                return probed;
            }
        } catch (Exception ignored) {
        }
        return null;
    }

    static JSONObject fromBitmap(Bitmap bitmap, String name) {
        if (bitmap == null) return null;
        try {
            Bitmap scaled = bitmap;
            int w = bitmap.getWidth();
            int h = bitmap.getHeight();
            int maxSide = Math.max(w, h);
            if (maxSide > MAX_IMAGE_DIM) {
                float ratio = (float) MAX_IMAGE_DIM / (float) maxSide;
                int nw = Math.max(1, Math.round(w * ratio));
                int nh = Math.max(1, Math.round(h * ratio));
                scaled = Bitmap.createScaledBitmap(bitmap, nw, nh, true);
            }
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            scaled.compress(Bitmap.CompressFormat.JPEG, 82, baos);
            if (scaled != bitmap) {
                scaled.recycle();
            }
            byte[] jpeg = baos.toByteArray();
            JSONObject obj = new JSONObject();
            obj.put("name", ensureImageExtension(name == null || name.trim().isEmpty() ? "camera_photo" : name.trim()));
            obj.put("mime_type", "image/jpeg");
            obj.put("data_base64", Base64.encodeToString(jpeg, Base64.NO_WRAP));
            return obj;
        } catch (Exception ignored) {
            return null;
        }
    }

    static String formatChipLabel(JSONObject att) {
        if (att == null) return "附件";
        String name = att.optString("name", "附件");
        String mime = att.optString("mime_type", "").toLowerCase();
        String prefix = mime.startsWith("image/") ? "[图片] " : "[文件] ";
        String shortName = name.length() > 16 ? (name.substring(0, 14) + "…") : name;
        return prefix + shortName;
    }

    private static JSONObject readScaledImageAttachment(ContentResolver cr, Uri uri, String name) throws Exception {
        BitmapFactory.Options bounds = new BitmapFactory.Options();
        bounds.inJustDecodeBounds = true;
        try (InputStream is = cr.openInputStream(uri)) {
            if (is == null) return null;
            BitmapFactory.decodeStream(is, null, bounds);
        }
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
            // Raw byte fallback if BitmapFactory cannot probe dimensions
            byte[] raw = readCappedBytes(cr, uri, MAX_IMAGE_BYTES);
            if (raw == null || raw.length == 0) return null;
            JSONObject obj = new JSONObject();
            obj.put("name", ensureImageExtension(name));
            obj.put("mime_type", "image/jpeg");
            obj.put("data_base64", Base64.encodeToString(raw, Base64.NO_WRAP));
            return obj;
        }

        int sample = 1;
        int longest = Math.max(bounds.outWidth, bounds.outHeight);
        while (longest / sample > MAX_IMAGE_DIM * 2) {
            sample *= 2;
        }
        BitmapFactory.Options opts = new BitmapFactory.Options();
        opts.inSampleSize = sample;
        Bitmap decoded;
        try (InputStream is = cr.openInputStream(uri)) {
            if (is == null) return null;
            decoded = BitmapFactory.decodeStream(is, null, opts);
        }
        if (decoded == null) return null;

        Bitmap scaled = decoded;
        int w = decoded.getWidth();
        int h = decoded.getHeight();
        int maxSide = Math.max(w, h);
        if (maxSide > MAX_IMAGE_DIM) {
            float ratio = (float) MAX_IMAGE_DIM / (float) maxSide;
            int nw = Math.max(1, Math.round(w * ratio));
            int nh = Math.max(1, Math.round(h * ratio));
            scaled = Bitmap.createScaledBitmap(decoded, nw, nh, true);
            if (scaled != decoded) {
                decoded.recycle();
            }
        }
        ByteArrayOutputStream baos = new ByteArrayOutputStream();
        scaled.compress(Bitmap.CompressFormat.JPEG, 82, baos);
        scaled.recycle();
        byte[] jpeg = baos.toByteArray();

        JSONObject obj = new JSONObject();
        obj.put("name", ensureImageExtension(name));
        obj.put("mime_type", "image/jpeg");
        obj.put("data_base64", Base64.encodeToString(jpeg, Base64.NO_WRAP));
        return obj;
    }

    private static JSONObject readTextAttachment(ContentResolver cr, Uri uri, String name, String mime) throws Exception {
        byte[] raw = readCappedBytes(cr, uri, MAX_TEXT_BYTES);
        if (raw == null) return null;
        if (!looksLikeText(raw)) return null;
        String text = new String(raw, StandardCharsets.UTF_8);
        JSONObject obj = new JSONObject();
        obj.put("name", name);
        obj.put("mime_type", mime != null && !mime.isEmpty() ? mime : "text/plain");
        obj.put("text_content", text);
        return obj;
    }

    private static byte[] readCappedBytes(ContentResolver cr, Uri uri, int cap) throws Exception {
        try (InputStream is = cr.openInputStream(uri)) {
            if (is == null) return null;
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            int total = 0;
            int n;
            while (total < cap && (n = is.read(buf, 0, Math.min(buf.length, cap - total))) != -1) {
                out.write(buf, 0, n);
                total += n;
            }
            return out.toByteArray();
        }
    }

    private static boolean looksLikeText(byte[] bytes) {
        if (bytes.length == 0) return true;
        int checkLen = Math.min(bytes.length, 4096);
        int suspicious = 0;
        for (int i = 0; i < checkLen; i++) {
            int b = bytes[i] & 0xFF;
            if (b == 0) return false;
            if (b < 0x09 || (b > 0x0D && b < 0x20)) {
                suspicious++;
            }
        }
        return suspicious * 100 <= checkLen * 8;
    }

    private static String resolveDisplayName(ContentResolver cr, Uri uri) {
        try (Cursor c = cr.query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (idx >= 0) {
                    String n = c.getString(idx);
                    if (n != null && !n.trim().isEmpty()) return n.trim();
                }
            }
        } catch (Exception ignored) {
        }
        String last = uri.getLastPathSegment();
        if (last != null && !last.trim().isEmpty()) {
            int slash = last.lastIndexOf('/');
            return slash >= 0 ? last.substring(slash + 1) : last;
        }
        return "attachment";
    }

    private static String guessMimeFromName(String name) {
        String low = name.toLowerCase();
        if (low.endsWith(".png")) return "image/png";
        if (low.endsWith(".jpg") || low.endsWith(".jpeg")) return "image/jpeg";
        if (low.endsWith(".webp")) return "image/webp";
        if (low.endsWith(".json")) return "application/json";
        if (low.endsWith(".md")) return "text/markdown";
        if (low.endsWith(".xml")) return "text/xml";
        if (low.endsWith(".csv")) return "text/csv";
        if (low.endsWith(".log") || low.endsWith(".txt") || low.endsWith(".rs")
            || low.endsWith(".java") || low.endsWith(".kt") || low.endsWith(".py")
            || low.endsWith(".sh") || low.endsWith(".toml") || low.endsWith(".yaml")
            || low.endsWith(".yml") || low.endsWith(".js") || low.endsWith(".ts")) {
            return "text/plain";
        }
        return "application/octet-stream";
    }

    private static boolean isLikelyTextMime(String mimeLow, String name) {
        if (mimeLow.startsWith("text/")) return true;
        if (mimeLow.contains("json") || mimeLow.contains("xml") || mimeLow.contains("yaml")
            || mimeLow.contains("javascript") || mimeLow.contains("x-sh")) {
            return true;
        }
        return guessMimeFromName(name).startsWith("text/") || guessMimeFromName(name).contains("json");
    }

    private static String ensureImageExtension(String name) {
        String low = name.toLowerCase();
        if (low.endsWith(".jpg") || low.endsWith(".jpeg") || low.endsWith(".png") || low.endsWith(".webp")) {
            return name;
        }
        return name + ".jpg";
    }
}
