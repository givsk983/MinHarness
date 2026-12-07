package com.minharness.app;

import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.Context;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.pdf.PdfRenderer;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.CalendarContract;
import android.provider.ContactsContract;
import android.util.Base64;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.TimeZone;

/**
 * Pure Android SDK (API 29+) read-only personal data helpers invoked by resident DeviceBridge:
 * - CalendarContract.Instances (expands recurring calendar events)
 * - ContactsContract.CommonDataKinds (keyword-only search; never full export)
 * - android.graphics.pdf.PdfRenderer (renders local PDF page to JPEG for vision model fallback)
 */
public final class PersonalDataBridge {
    private PersonalDataBridge() {}

    public static JSONObject queryCalendarEvents(
        Context ctx,
        long startMs,
        long endMs,
        String query,
        int limit
    ) {
        JSONObject out = new JSONObject();
        try {
            if (ctx == null) {
                out.put("ok", false);
                out.put("error", "Context unavailable for calendar query");
                return out;
            }
            ContentResolver resolver = ctx.getContentResolver();
            if (resolver == null) {
                out.put("ok", false);
                out.put("error", "ContentResolver unavailable");
                return out;
            }

            long safeStart = startMs;
            long safeEnd = endMs > safeStart ? endMs : safeStart + 7L * 86_400_000L;
            int cap = Math.max(1, Math.min(30, limit));
            String qLower = query != null ? query.trim().toLowerCase(Locale.ROOT) : "";

            Uri.Builder builder = CalendarContract.Instances.CONTENT_URI.buildUpon();
            ContentUris.appendId(builder, safeStart);
            ContentUris.appendId(builder, safeEnd);

            String[] projection = new String[] {
                CalendarContract.Instances.EVENT_ID,
                CalendarContract.Instances.TITLE,
                CalendarContract.Instances.BEGIN,
                CalendarContract.Instances.END,
                CalendarContract.Instances.ALL_DAY,
                CalendarContract.Instances.EVENT_LOCATION,
                CalendarContract.Instances.DESCRIPTION,
                CalendarContract.Instances.CALENDAR_DISPLAY_NAME
            };

            JSONArray events = new JSONArray();
            SimpleDateFormat isoLocal = new SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssXXX", Locale.US);
            isoLocal.setTimeZone(TimeZone.getDefault());

            Cursor c = null;
            try {
                c = resolver.query(
                    builder.build(),
                    projection,
                    null,
                    null,
                    CalendarContract.Instances.BEGIN + " ASC"
                );
                if (c != null) {
                    while (c.moveToNext() && events.length() < cap) {
                        long eventId = c.getLong(0);
                        String title = nonNull(c.getString(1));
                        long begin = c.getLong(2);
                        long end = c.getLong(3);
                        boolean allDay = c.getInt(4) != 0;
                        String location = nonNull(c.getString(5));
                        String description = nonNull(c.getString(6));
                        String calendarName = nonNull(c.getString(7));

                        if (!qLower.isEmpty()) {
                            String hay = (title + "\n" + location + "\n" + description + "\n" + calendarName)
                                .toLowerCase(Locale.ROOT);
                            if (!hay.contains(qLower)) {
                                continue;
                            }
                        }

                        JSONObject item = new JSONObject();
                        item.put("event_id", eventId);
                        item.put("title", title);
                        item.put("begin_ms", begin);
                        item.put("end_ms", end);
                        item.put("begin_iso", isoLocal.format(new Date(begin)));
                        item.put("end_iso", isoLocal.format(new Date(end)));
                        item.put("all_day", allDay);
                        if (!location.isEmpty()) item.put("location", location);
                        if (!description.isEmpty()) item.put("description", clip(description, 400));
                        if (!calendarName.isEmpty()) item.put("calendar", calendarName);
                        events.put(item);
                    }
                }
            } finally {
                if (c != null) {
                    try {
                        c.close();
                    } catch (Throwable ignored) {
                    }
                }
            }

            out.put("ok", true);
            out.put("count", events.length());
            out.put("events", events);
            return out;
        } catch (SecurityException se) {
            return errJson("calendar permission denied (grant READ_CALENDAR): " + se.getMessage());
        } catch (Throwable t) {
            return errJson(t.getClass().getSimpleName() + ": " + t.getMessage());
        }
    }

    public static JSONObject searchContacts(Context ctx, String query, int limit) {
        try {
            if (query == null || query.trim().isEmpty()) {
                return errJson("contacts_search requires a non-empty query; full contacts export is forbidden");
            }
            if (ctx == null) {
                return errJson("Context unavailable for contacts search");
            }
            ContentResolver resolver = ctx.getContentResolver();
            if (resolver == null) {
                return errJson("ContentResolver unavailable");
            }

            String q = query.trim();
            String likeArg = "%" + q + "%";
            int cap = Math.max(1, Math.min(10, limit));

            Map<String, ContactEntry> map = new LinkedHashMap<>();

            // 1. Search by phone number or display name
            Cursor cp = null;
            try {
                cp = resolver.query(
                    ContactsContract.CommonDataKinds.Phone.CONTENT_URI,
                    new String[] {
                        ContactsContract.CommonDataKinds.Phone.CONTACT_ID,
                        ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME,
                        ContactsContract.CommonDataKinds.Phone.NUMBER
                    },
                    ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME + " LIKE ? OR "
                        + ContactsContract.CommonDataKinds.Phone.NUMBER + " LIKE ?",
                    new String[] { likeArg, likeArg },
                    ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME + " ASC"
                );
                if (cp != null) {
                    while (cp.moveToNext()) {
                        String contactId = nonNull(cp.getString(0));
                        String name = nonNull(cp.getString(1));
                        String phone = nonNull(cp.getString(2));
                        String key = contactId.isEmpty() ? name : contactId;
                        ContactEntry entry = map.get(key);
                        if (entry == null) {
                            if (map.size() >= cap) continue;
                            entry = new ContactEntry(name);
                            map.put(key, entry);
                        }
                        if (!phone.isEmpty()) entry.phones.add(phone);
                    }
                }
            } finally {
                if (cp != null) {
                    try {
                        cp.close();
                    } catch (Throwable ignored) {
                    }
                }
            }

            // 2. Search by email address or display name
            Cursor ce = null;
            try {
                ce = resolver.query(
                    ContactsContract.CommonDataKinds.Email.CONTENT_URI,
                    new String[] {
                        ContactsContract.CommonDataKinds.Email.CONTACT_ID,
                        ContactsContract.CommonDataKinds.Email.DISPLAY_NAME,
                        ContactsContract.CommonDataKinds.Email.ADDRESS
                    },
                    ContactsContract.CommonDataKinds.Email.DISPLAY_NAME + " LIKE ? OR "
                        + ContactsContract.CommonDataKinds.Email.ADDRESS + " LIKE ?",
                    new String[] { likeArg, likeArg },
                    ContactsContract.CommonDataKinds.Email.DISPLAY_NAME + " ASC"
                );
                if (ce != null) {
                    while (ce.moveToNext()) {
                        String contactId = nonNull(ce.getString(0));
                        String name = nonNull(ce.getString(1));
                        String email = nonNull(ce.getString(2));
                        String key = contactId.isEmpty() ? name : contactId;
                        ContactEntry entry = map.get(key);
                        if (entry == null) {
                            if (map.size() >= cap) continue;
                            entry = new ContactEntry(name);
                            map.put(key, entry);
                        }
                        if (!email.isEmpty()) entry.emails.add(email);
                    }
                }
            } finally {
                if (ce != null) {
                    try {
                        ce.close();
                    } catch (Throwable ignored) {
                    }
                }
            }

            JSONArray arr = new JSONArray();
            for (ContactEntry entry : map.values()) {
                JSONObject item = new JSONObject();
                item.put("display_name", entry.displayName);
                JSONArray phones = new JSONArray();
                for (String p : entry.phones) phones.put(p);
                JSONArray emails = new JSONArray();
                for (String e : entry.emails) emails.put(e);
                item.put("phones", phones);
                item.put("emails", emails);
                arr.put(item);
                if (arr.length() >= cap) break;
            }

            JSONObject out = new JSONObject();
            out.put("ok", true);
            out.put("count", arr.length());
            out.put("contacts", arr);
            return out;
        } catch (SecurityException se) {
            return errJson("contacts permission denied (grant READ_CONTACTS): " + se.getMessage());
        } catch (Throwable t) {
            return errJson(t.getClass().getSimpleName() + ": " + t.getMessage());
        }
    }

    public static JSONObject renderPdfPage(
        String filePath,
        int pageIndex,
        int maxWidth,
        int quality
    ) {
        if (filePath == null || filePath.trim().isEmpty()) {
            return errJson("pdf_render_page requires file_path");
        }
        File f = new File(filePath.trim());
        if (!f.exists() || !f.isFile()) {
            return errJson("PDF file not found: " + filePath);
        }

        ParcelFileDescriptor pfd = null;
        PdfRenderer renderer = null;
        PdfRenderer.Page page = null;
        Bitmap bmp = null;
        try {
            pfd = ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY);
            renderer = new PdfRenderer(pfd);
            int total = renderer.getPageCount();
            if (total <= 0) {
                return errJson("PDF has 0 pages");
            }
            if (pageIndex < 0 || pageIndex >= total) {
                return errJson("page index " + pageIndex + " out of range (total pages: " + total + ")");
            }
            page = renderer.openPage(pageIndex);
            int targetMaxW = Math.max(480, Math.min(2048, maxWidth));
            int pw = Math.max(1, page.getWidth());
            int ph = Math.max(1, page.getHeight());
            float scale = Math.min(2.0f, (float) targetMaxW / (float) pw);
            int outW = Math.max(1, Math.round(pw * scale));
            int outH = Math.max(1, Math.round(ph * scale));

            bmp = Bitmap.createBitmap(outW, outH, Bitmap.Config.ARGB_8888);
            Canvas canvas = new Canvas(bmp);
            canvas.drawColor(Color.WHITE);
            page.render(bmp, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY);

            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            int q = Math.max(50, Math.min(95, quality));
            bmp.compress(Bitmap.CompressFormat.JPEG, q, baos);
            String b64 = Base64.encodeToString(baos.toByteArray(), Base64.NO_WRAP);

            JSONObject out = new JSONObject();
            out.put("ok", true);
            out.put("page_count", total);
            out.put("page_index", pageIndex);
            out.put("width", outW);
            out.put("height", outH);
            out.put("mime", "image/jpeg");
            out.put("b64", b64);
            return out;
        } catch (Throwable t) {
            return errJson(t.getClass().getSimpleName() + ": " + t.getMessage());
        } finally {
            if (bmp != null) {
                try {
                    bmp.recycle();
                } catch (Throwable ignored) {
                }
            }
            if (page != null) {
                try {
                    page.close();
                } catch (Throwable ignored) {
                }
            }
            if (renderer != null) {
                try {
                    renderer.close();
                } catch (Throwable ignored) {
                }
            }
            if (pfd != null) {
                try {
                    pfd.close();
                } catch (Throwable ignored) {
                }
            }
        }
    }

    private static final class ContactEntry {
        final String displayName;
        final Set<String> phones = new LinkedHashSet<>();
        final Set<String> emails = new LinkedHashSet<>();

        ContactEntry(String displayName) {
            this.displayName = displayName;
        }
    }

    private static String nonNull(String s) {
        return s == null ? "" : s.trim();
    }

    private static String clip(String s, int maxChars) {
        if (s.length() <= maxChars) return s;
        return s.substring(0, maxChars) + "...";
    }

    private static JSONObject errJson(String msg) {
        JSONObject out = new JSONObject();
        try {
            out.put("ok", false);
            out.put("error", msg);
        } catch (Throwable ignored) {
        }
        return out;
    }
}
