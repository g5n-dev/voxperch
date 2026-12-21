package com.frank.voxperch;

import java.util.List;
import org.junit.Test;
import static org.junit.Assert.*;

public final class PolicyTest {
    @Test public void onlyLocalBundledPaths() {
        assertEquals("index.html", Policy.asset(Policy.HOME));
        assertEquals("assets/scene-K_3.js", Policy.asset(Policy.ORIGIN + "assets/scene-K_3.js"));
        assertNull(Policy.asset("http://appassets.androidplatform.net/index.html"));
        assertNull(Policy.asset("https://appassets.androidplatform.net.evil.example/index.html"));
        assertNull(Policy.asset("file:///android_asset/index.html"));
        assertNull(Policy.asset("content://somewhere/index.html"));
        assertNull(Policy.asset(Policy.ORIGIN + "assets/../index.html"));
        assertNull(Policy.asset(Policy.ORIGIN + "%2F..%2Findex.html"));
        assertNull(Policy.asset(Policy.ORIGIN + "index.html?other"));
    }

    @Test public void noImplicitMicrophone() {
        assertTrue(Policy.micOnly("mic"));
        assertFalse(Policy.micOnly("system"));
        assertFalse(Policy.micOnly(""));
        assertFalse(Policy.micOnly(null));
    }

    @Test public void localeTagsRespectDialect() {
        assertEquals("ja", Policy.language("ja-JP"));
        assertTrue(Policy.supports("ja-JP", List.of("ja")));
        assertTrue(Policy.supports("ja-JP", List.of("ja_JP")));
        assertFalse(Policy.supports("zh-TW", List.of("zh-CN", "zh-Hans")));
        assertFalse(Policy.supports("zh-CN", List.of("zh-Hant-TW", "zh-Hant")));
        assertFalse(Policy.supports("en-GB", List.of("en-US")));
    }

    @Test public void missingJapaneseOffersDownload() {
        assertEquals("downloadable", Policy.speechState("ja-JP", List.of("zh-CN"), List.of(), List.of("ja")));
        assertEquals("checking", Policy.speechState("ja-JP", List.of(), List.of("ja-JP"), List.of("ja")));
        assertEquals("ready", Policy.speechState("ja-JP", List.of("ja-JP"), List.of(), List.of()));
    }

    @Test public void unlistedLanguageIsNeverReportedReady() {
        assertEquals("unavailable", Policy.speechState("ja-JP", List.of(), List.of(), List.of()));
        assertEquals("unavailable", Policy.speechState("ja-JP", List.of("en"), List.of("en"), List.of("ko")));
    }

    @Test public void normalizesCalendarLineEndingsAndRetainsFoldedLines() {
        String file = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:讨论\n 材料\nEND:VEVENT\nEND:VCALENDAR";
        String expected = file.replace("\n","\r\n") + "\r\n";
        assertEquals(expected, Policy.calendarFile(file));
        assertEquals(expected, Policy.calendarFile(expected));
        assertThrows(IllegalArgumentException.class, () -> Policy.calendarFile(file + "\n" + file));
        assertThrows(IllegalArgumentException.class, () -> Policy.calendarFile("BEGIN:VCALENDAR\nEND:VCALENDAR"));
    }
}
