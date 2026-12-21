package com.frank.voxperch;

import android.os.Bundle;
import android.os.Looper;
import android.speech.RecognitionSupport;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.view.ViewGroup;
import android.webkit.WebView;
import java.util.ArrayList;
import java.util.List;
import org.junit.*;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowSpeechRecognizer;
import org.robolectric.shadows.ShadowWebView;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, manifest = Config.NONE)
public class MobileTest {
    private ActivityController<MainActivity> controller;
    private MainActivity app;
    private ShadowWebView view;
    private MainActivity.Bridge bridge;

    @Before public void open() {
        controller = Robolectric.buildActivity(MainActivity.class).setup().windowFocusChanged(true);
        app = controller.get();
        shadowOf(app.getApplication()).denyPermissions(android.Manifest.permission.RECORD_AUDIO);

        ViewGroup content = app.findViewById(android.R.id.content);
        WebView screen = (WebView) ((ViewGroup)content.getChildAt(0)).getChildAt(0);
        view = shadowOf(screen);
        bridge = (MainActivity.Bridge) view.getJavascriptInterface("VoxPerchNative");
        assertEquals(Policy.HOME, screen.getUrl());
        assertNotNull(bridge);
        assertFalse(screen.getSettings().getAllowFileAccess());
        assertFalse(screen.getSettings().getAllowContentAccess());
        ShadowSpeechRecognizer.setIsOnDeviceRecognitionAvailable(true);
    }

    private void send(String method, String audio) {
        bridge.postMessage("{\"id\":1,\"method\":\"" + method
            + "\",\"source\":\"ja-JP\",\"target\":\"ja\",\"audio\":\"" + audio + "\"}");
        shadowOf(Looper.getMainLooper()).idle();
    }

    private ShadowSpeechRecognizer current() {
        return shadowOf(ShadowSpeechRecognizer.getLatestSpeechRecognizer());
    }

    private void respond(boolean installed) {
        var response = new RecognitionSupport.Builder().addSupportedOnDeviceLanguage("ja-JP");
        if (installed) response.addInstalledOnDeviceLanguage("ja-JP");
        current().triggerSupportResult(response.build());
        shadowOf(Looper.getMainLooper()).idle();
    }

    @After public void close() { controller.pause().stop().destroy(); }

    @Test public void microphoneGuideOnlyOpensAppDetailsAndRefreshesOnReturn() {
        bridge.postMessage("""
            {"id":8,"method":"openPermissionGuide","kind":"mic","package":"other.app"}
            """);
        shadowOf(Looper.getMainLooper()).idle();
        var intent = shadowOf(app).getNextStartedActivity();
        assertNotNull(intent);
        assertEquals(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, intent.getAction());
        assertEquals("package:" + app.getPackageName(), intent.getDataString());
        assertTrue(view.getLastEvaluatedJavascript().contains("\"result\":true"));
        controller.pause().stop().restart().start().resume();
        shadowOf(Looper.getMainLooper()).idle();
        assertTrue(view.getLastEvaluatedJavascript().contains("\"event\":\"refresh\""));
        assertNull(shadowOf(app).getLastRequestedPermission());
        assertNull(ShadowSpeechRecognizer.getLatestSpeechRecognizer());
    }

    @Test public void otherPermissionGuidesAreRejectedWithoutOpeningSettings() {
        for (String kind : List.of("speech", "system", "calendar", "")) {
            bridge.postMessage("{\"id\":9,\"method\":\"openPermissionGuide\",\"kind\":\"" + kind + "\"}");
            shadowOf(Looper.getMainLooper()).idle();
            assertTrue(view.getLastEvaluatedJavascript().contains("仅支持打开麦克风权限设置"));
            assertNull(shadowOf(app).getNextStartedActivity());
            assertNull(shadowOf(app).getLastRequestedPermission());
        }
    }

    @Test public void deniedMicrophoneHasAnActionableCodeAndWaitsForTheUser() {
        send("start", "mic");
        // Drain the initial runtime permission dialog opened by the user's start action.
        assertNotNull(shadowOf(app).getLastRequestedPermission());
        shadowOf(app).getNextStartedActivity();
        app.onRequestPermissionsResult(Speech.MIC_PERMISSION, new String[]{android.Manifest.permission.RECORD_AUDIO},
            new int[]{android.content.pm.PackageManager.PERMISSION_DENIED});
        shadowOf(Looper.getMainLooper()).idle();
        assertTrue(view.getLastEvaluatedJavascript().contains("mic-access|"));
        assertNull(shadowOf(app).getNextStartedActivity());
        assertNull(ShadowSpeechRecognizer.getLatestSpeechRecognizer());
    }

    @Test public void statusDoesNotRecordOrDownload() {
        send("status","mic");
        var query = current();
        respond(false);
        String reply = view.getLastEvaluatedJavascript();
        assertTrue(reply, reply.contains("\"speech\":\"downloadable\""));
        assertTrue(reply.contains("\"systemAudio\":false"));
        assertNull(query.getLatestModelDownloadIntent());
        assertNull(query.getLastRecognizerIntent());
        assertNull(shadowOf(app).getLastRequestedPermission());
    }

    @Test public void explicitDownloadForJapanese() {
        send("downloadSpeech","mic");
        respond(false);
        assertEquals("ja-JP", current().getLatestModelDownloadIntent()
            .getStringExtra(RecognizerIntent.EXTRA_LANGUAGE));
        assertNull(shadowOf(app).getLastRequestedPermission());
    }

    @Test public void refusesSystemWithoutMic() {
        send("start","system");
        String reply = view.getLastEvaluatedJavascript();
        assertTrue(reply, reply.contains("只支持麦克风"));
        assertNull(shadowOf(app).getLastRequestedPermission());
    }

    @Test public void onlyStartsAfterGrantAndReady() {
        send("start","mic");
        assertNotNull(view.getLastEvaluatedJavascript(),shadowOf(app).getLastRequestedPermission());
        app.onRequestPermissionsResult(Speech.MIC_PERMISSION, new String[]{"android.permission.RECORD_AUDIO"},
            new int[]{android.content.pm.PackageManager.PERMISSION_GRANTED});
        shadowOf(Looper.getMainLooper()).idle();
        respond(true);
        var recognizer = current();
        assertTrue(recognizer.getLastRecognizerIntent().getBooleanExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE,false));
        recognizer.triggerOnReadyForSpeech(new Bundle());
        shadowOf(Looper.getMainLooper()).idle();
        assertTrue(view.getLastEvaluatedJavascript().contains("\"result\":true"));
        Bundle result = new Bundle();
        result.putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, new ArrayList<>(List.of("こんにちは")));
        recognizer.triggerOnPartialResults(result);
        assertTrue(view.getLastEvaluatedJavascript().contains("\"event\":\"partial\""));
        recognizer.triggerOnResults(result);
        assertTrue(view.getLastEvaluatedJavascript().contains("こんにちは"));
        assertTrue(view.getLastEvaluatedJavascript().contains("\"event\":\"final\""));
        send("stop","mic");
        assertTrue(recognizer.isDestroyed());
    }

    private ShadowSpeechRecognizer secondRound() {
        shadowOf(app.getApplication()).grantPermissions(android.Manifest.permission.RECORD_AUDIO);
        send("start", "mic");
        respond(true);
        var first = current();
        first.triggerOnReadyForSpeech(new Bundle());
        shadowOf(Looper.getMainLooper()).idle();
        Bundle result = new Bundle();
        result.putStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION, new ArrayList<>(List.of("こんにちは")));
        first.triggerOnResults(result);
        var clock = shadowOf(Looper.getMainLooper());
        clock.idleFor(java.time.Duration.ofMillis(299));
        assertSame(first, current());
        clock.idleFor(java.time.Duration.ofMillis(1));
        assertNotSame(first, current());
        return current();
    }

    @Test public void missingReadyAfterRestartStopsOnlyThatSession() {
        var next = secondRound();
        var clock = shadowOf(Looper.getMainLooper());
        clock.idleFor(java.time.Duration.ofMillis(11999));
        assertFalse(next.isDestroyed());
        clock.idleFor(java.time.Duration.ofMillis(1));
        assertTrue(next.isDestroyed());
        assertTrue(view.getLastEvaluatedJavascript().contains("\"event\":\"stopped\""));
    }

    @Test public void healthySecondRoundIsNotStoppedByTheReadyTimeout() {
        var next = secondRound();
        next.triggerOnReadyForSpeech(new Bundle());
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(13));
        assertFalse(next.isDestroyed());
        send("stop", "mic");
        assertTrue(next.isDestroyed());
    }

    @Test public void missingProviderOpensSettingsOnlyOnRequest() {
        ShadowSpeechRecognizer.setIsOnDeviceRecognitionAvailable(false);
        send("status","mic");
        String reply = view.getLastEvaluatedJavascript();
        assertTrue(reply, reply.contains("系统语音输入设置"));
        assertNull(shadowOf(app).getNextStartedActivity());
        send("downloadSpeech","mic");
        assertEquals(android.provider.Settings.ACTION_VOICE_INPUT_SETTINGS,
            shadowOf(app).getNextStartedActivity().getAction());
        assertNull(shadowOf(app).getLastRequestedPermission());
    }

    @Test public void cancelledPermissionRequestCannotStartLater() {
        send("start","mic");
        send("stop","mic");
        app.onRequestPermissionsResult(Speech.MIC_PERMISSION, new String[]{"android.permission.RECORD_AUDIO"},
            new int[]{android.content.pm.PackageManager.PERMISSION_GRANTED});
        shadowOf(Looper.getMainLooper()).idle();
        assertNull(ShadowSpeechRecognizer.getLatestSpeechRecognizer());
    }

    @Test public void textExportOpensSystemPicker() {
        bridge.postMessage("{\"id\":2,\"method\":\"exportTxt\",\"text\":\"你好\"}");
        shadowOf(Looper.getMainLooper()).idle();
        var request = shadowOf(app).getNextStartedActivity();
        assertEquals(android.content.Intent.ACTION_CREATE_DOCUMENT, request.getAction());
        assertEquals("text/plain", request.getType());
        assertNull(shadowOf(app).getLastRequestedPermission());
    }

    private static final String DRAFT = """
        {"id":3,"method":"calendarDraft","title":"素材审阅","note":"检查第 2 版",
         "startMs":1797710400000,"endMs":1797714000000,
         "text":"BEGIN:VCALENDAR\\nBEGIN:VEVENT\\nSUMMARY:素材审阅\\nEND:VEVENT\\nEND:VCALENDAR"}
        """;

    private void handler(android.content.Intent intent) {
        var info = new android.content.pm.ResolveInfo();
        info.activityInfo = new android.content.pm.ActivityInfo();
        info.activityInfo.packageName = "app.calendar";
        info.activityInfo.name = "Editor";
        info.activityInfo.exported = true;
        info.activityInfo.applicationInfo = new android.content.pm.ApplicationInfo();
        info.activityInfo.applicationInfo.packageName = "app.calendar";
        shadowOf(app.getPackageManager()).addResolveInfoForIntent(intent, info);
    }

    private String notesStatus() {
        bridge.postMessage("{\"id\":2,\"method\":\"notesStatus\"}");
        shadowOf(Looper.getMainLooper()).idle();
        assertNull(shadowOf(app).getNextStartedActivity());
        assertNull(shadowOf(app).getLastRequestedPermission());
        return view.getLastEvaluatedJavascript();
    }

    @Test public void calendarEditorReceivesDraftWithoutWritingProvider() {
        var uri = android.provider.CalendarContract.Events.CONTENT_URI;
        handler(new android.content.Intent(android.content.Intent.ACTION_INSERT, uri));
        var state = notesStatus();
        assertTrue(state, state.contains("\"available\":false"));
        assertTrue(state, state.contains("\"calendar\":\"editor\""));
        bridge.postMessage(DRAFT);
        shadowOf(Looper.getMainLooper()).idle();
        var request = shadowOf(app).getNextStartedActivity();
        assertEquals(android.content.Intent.ACTION_INSERT, request.getAction());
        assertEquals(uri, request.getData());
        assertEquals("素材审阅", request.getStringExtra(android.provider.CalendarContract.Events.TITLE));
        assertEquals("检查第 2 版", request.getStringExtra(android.provider.CalendarContract.Events.DESCRIPTION));
        assertEquals(1797710400000L, request.getLongExtra(android.provider.CalendarContract.EXTRA_EVENT_BEGIN_TIME, 0));
        assertEquals(1797714000000L, request.getLongExtra(android.provider.CalendarContract.EXTRA_EVENT_END_TIME, 0));
        assertTrue(view.getLastEvaluatedJavascript().contains("\"result\":true"));
        assertNull(shadowOf(app).getLastRequestedPermission());
    }

    @Test public void absentCalendarOffersFileAndAllowsCancellation() {
        handler(new android.content.Intent(android.content.Intent.ACTION_CREATE_DOCUMENT)
            .addCategory(android.content.Intent.CATEGORY_OPENABLE).setType("text/calendar"));
        var state = notesStatus();
        assertTrue(state, state.contains("\"calendar\":\"ics\""));
        bridge.postMessage(DRAFT);
        shadowOf(Looper.getMainLooper()).idle();
        var picker = shadowOf(app).getNextStartedActivityForResult();
        assertEquals("text/calendar", picker.intent.getType());
        assertEquals("VoxPerch.ics", picker.intent.getStringExtra(android.content.Intent.EXTRA_TITLE));
        app.onActivityResult(picker.requestCode, android.app.Activity.RESULT_CANCELED, null);
        shadowOf(Looper.getMainLooper()).idle();
        assertTrue(view.getLastEvaluatedJavascript().contains("\"result\":false"));
        assertNull(shadowOf(app).getLastRequestedPermission());
    }

    @Test public void invalidTimeCannotLaunchCalendar() {
        bridge.postMessage(DRAFT.replace("1797714000000", "1"));
        shadowOf(Looper.getMainLooper()).idle();
        assertNull(shadowOf(app).getNextStartedActivity());
        assertTrue(view.getLastEvaluatedJavascript().contains("起止时间"));
    }
}
