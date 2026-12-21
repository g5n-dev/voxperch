package com.frank.voxperch;

import java.util.Collection;
import java.util.Locale;

final class Policy {
    static final String ORIGIN = "https://appassets.androidplatform.net/";
    static final String HOME = ORIGIN + "index.html";

    // Use the raw URL. Never decode a second time or redirect to network/file content.
    static String asset(String url) {
        if (!url.startsWith(ORIGIN)) return null;
        String path = url.substring(ORIGIN.length());
        if (!path.matches("[a-zA-Z0-9_./-]+") || path.contains("..") || path.startsWith("/")
            || path.contains("//") || path.startsWith(".")) return null;
        return path;
    }

    static String language(String tag) {
        return Locale.forLanguageTag(tag.replace('_', '-')).getLanguage();
    }

    static boolean supports(String requested, Collection<String> installed) {
        Locale want = Locale.forLanguageTag(requested);
        for (String raw : installed) {
            Locale found = Locale.forLanguageTag(raw.replace('_', '-'));
            if (!want.getLanguage().equals(found.getLanguage())) continue;
            if (!found.getCountry().isEmpty() && !want.getCountry().isEmpty()
                && !found.getCountry().equals(want.getCountry())) continue;
            if (!want.getScript().isEmpty() && !found.getScript().isEmpty()
                && !want.getScript().equals(found.getScript())) continue;
            if ("zh".equals(want.getLanguage())) {
                if ("CN".equals(want.getCountry()) && "Hant".equals(found.getScript())) continue;
                if ("TW".equals(want.getCountry()) && "Hans".equals(found.getScript())) continue;
            }
            return true;
        }
        return false;
    }

    static boolean micOnly(String audio) {
        return "mic".equals(audio);
    }

    static String calendarFile(String value) {
        String file = value.replace("\r\n", "\n").replace('\r', '\n').stripTrailing();
        int event = file.indexOf("\nBEGIN:VEVENT\n");
        int end = file.indexOf("\nEND:VEVENT\n");
        if (!file.startsWith("BEGIN:VCALENDAR\n") || !file.endsWith("\nEND:VCALENDAR")
            || event < 0 || end <= event || event != file.lastIndexOf("\nBEGIN:VEVENT\n")
            || end != file.lastIndexOf("\nEND:VEVENT\n") || file.indexOf('\0') >= 0)
            throw new IllegalArgumentException("日程内容无效，请重新创建。");
        return file.replace("\n", "\r\n") + "\r\n";
    }

    static String speechState(String source, Collection<String> installed,
                              Collection<String> pending, Collection<String> downloadable) {
        if (supports(source, installed)) return "ready";
        if (supports(source, pending)) return "checking";
        if (supports(source, downloadable)) return "downloadable";
        return "unavailable";
    }
}
