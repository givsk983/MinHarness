package com.minharness.app;

import android.graphics.Typeface;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.style.BackgroundColorSpan;
import android.text.style.ForegroundColorSpan;
import android.text.style.RelativeSizeSpan;
import android.text.style.StyleSpan;
import android.text.style.TypefaceSpan;

/**
 * Zero-dependency lightweight Markdown-to-Spannable renderer for assistant replies.
 * Handles headings (# / ## / ###), bold (**text**), inline code (`code`), fenced code blocks, and bullet lists.
 */
public final class MarkdownRenderer {
    public static CharSequence render(String md) {
        if (md == null || md.isEmpty()) return "";
        SpannableStringBuilder out = new SpannableStringBuilder();
        String[] lines = md.replace("\r\n", "\n").split("\n", -1);
        boolean inCodeBlock = false;

        for (int i = 0; i < lines.length; i++) {
            String line = lines[i];
            String trimmed = line.trim();

            if (trimmed.startsWith("```")) {
                inCodeBlock = !inCodeBlock;
                continue;
            }

            if (out.length() > 0) {
                out.append('\n');
            }

            int lineStart = out.length();
            if (inCodeBlock) {
                out.append(line);
                int lineEnd = out.length();
                out.setSpan(new TypefaceSpan("monospace"), lineStart, lineEnd, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                out.setSpan(new RelativeSizeSpan(0.88f), lineStart, lineEnd, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                out.setSpan(new BackgroundColorSpan(Theme.CODE_BG), lineStart, lineEnd, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                out.setSpan(new ForegroundColorSpan(Theme.TEXT_SOFT), lineStart, lineEnd, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                continue;
            }

            // Headings
            if (trimmed.startsWith("### ")) {
                appendInline(out, trimmed.substring(4));
                int end = out.length();
                out.setSpan(new StyleSpan(Typeface.BOLD), lineStart, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                out.setSpan(new RelativeSizeSpan(1.06f), lineStart, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                continue;
            }
            if (trimmed.startsWith("## ")) {
                appendInline(out, trimmed.substring(3));
                int end = out.length();
                out.setSpan(new StyleSpan(Typeface.BOLD), lineStart, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                out.setSpan(new RelativeSizeSpan(1.12f), lineStart, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                continue;
            }
            if (trimmed.startsWith("# ")) {
                appendInline(out, trimmed.substring(2));
                int end = out.length();
                out.setSpan(new StyleSpan(Typeface.BOLD), lineStart, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                out.setSpan(new RelativeSizeSpan(1.2f), lineStart, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                continue;
            }

            // Bullet items
            if (trimmed.startsWith("- ") || trimmed.startsWith("* ")) {
                out.append("• ");
                appendInline(out, trimmed.substring(2));
                continue;
            }

            appendInline(out, line);
        }
        return out;
    }

    private static void appendInline(SpannableStringBuilder out, String text) {
        int len = text.length();
        int idx = 0;
        while (idx < len) {
            // Bold **...**
            if (idx + 1 < len && text.charAt(idx) == '*' && text.charAt(idx + 1) == '*') {
                int close = text.indexOf("**", idx + 2);
                if (close > idx + 2) {
                    int s = out.length();
                    out.append(text, idx + 2, close);
                    out.setSpan(new StyleSpan(Typeface.BOLD), s, out.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    idx = close + 2;
                    continue;
                }
            }
            // Inline code `...`
            if (text.charAt(idx) == '`') {
                int close = text.indexOf('`', idx + 1);
                if (close > idx + 1) {
                    int s = out.length();
                    out.append(text, idx + 1, close);
                    int e = out.length();
                    out.setSpan(new TypefaceSpan("monospace"), s, e, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    out.setSpan(new RelativeSizeSpan(0.9f), s, e, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    out.setSpan(new BackgroundColorSpan(Theme.CODE_BG), s, e, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                    idx = close + 1;
                    continue;
                }
            }
            out.append(text.charAt(idx));
            idx++;
        }
    }
}
