package com.frank.voxperch;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Bundle;
import android.provider.CalendarContract;
import android.provider.Settings;
import android.view.WindowInsets;
import android.webkit.JavascriptInterface;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import androidx.core.view.WindowCompat;
import org.json.JSONException;
import org.json.JSONObject;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.net.URLConnection;
import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;
import java.util.concurrent.TimeoutException;

public final class MainActivity extends Activity {
    private WebView web;
    private Speech speech;
    private Translations translations;
    private boolean resumedOnce;
    private boolean closed;
    private static final int SAVE_TEXT = 101;
    private static final int SAVE_CALENDAR = 102;
    private CompletableFuture<Boolean> exporting;
    private String documentText;
    private static final String BRIDGE = "VoxPerchNative";
    private static final Map<String, String> HEADERS = Map.of(
        "Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; "
            + "img-src 'self' data:; font-src 'self'; frame-src 'none'; object-src 'none'; connect-src 'self'; "
            + "base-uri 'none'; form-action 'none'; frame-ancestors 'none'; worker-src 'none'",
        "X-Content-Type-Options", "nosniff", "Cache-Control", "no-store");

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        speech = new Speech(this);
        translations = new Translations(this);
        WindowCompat.setDecorFitsSystemWindows(getWindow(), false);
        FrameLayout root = new FrameLayout(this);
        web = new WebView(this);
        web.setBackgroundColor(Color.rgb(17, 21, 27));
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom);
            return insets;
        });
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        settings.setJavaScriptCanOpenWindowsAutomatically(false);
        web.setWebViewClient(new LocalAssets());
        web.addJavascriptInterface(new Bridge(), BRIDGE);
        root.addView(web);
        setContentView(root);
        web.loadUrl(Policy.HOME);
    }

    private final class LocalAssets extends WebViewClient {
        @Override public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            return true; // No link, external intent or frame navigation is needed.
        }

        @Override public void onPageStarted(WebView view, String url, Bitmap icon) {
            if (!Policy.HOME.equals(url)) {
                view.removeJavascriptInterface(BRIDGE);
                view.stopLoading();
                speech.stop(null);
                finish();
            }
        }

        @Override public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
            String path = Policy.asset(request.getUrl().toString());
            if (path != null && "GET".equals(request.getMethod())
                    && (!request.isForMainFrame() || path.equals("index.html"))) {
                String type = URLConnection.guessContentTypeFromName(path);
                if (path.endsWith(".js")) type = "text/javascript";
                if (path.endsWith(".css")) type = "text/css";
                if (path.endsWith(".svg")) type = "image/svg+xml";
                if (path.endsWith(".webp")) type = "image/webp";
                if (path.endsWith(".html")) type = "text/html";
                if (type == null) type = "application/octet-stream";
                try {
                    return new WebResourceResponse(type, type.startsWith("text/") ? "UTF-8" : null,
                        200, "OK", HEADERS, getAssets().open(path));
                } catch (IOException missing) { /* Return a local error, never go out to the network. */ }
            }
            return new WebResourceResponse("text/plain", "UTF-8", 403, "Forbidden", HEADERS,
                new ByteArrayInputStream(new byte[0]));
        }
    }

    public final class Bridge {
        @JavascriptInterface public void postMessage(String json) {
            if (json == null || json.length() > 4_000_000) return;
            try {
                JSONObject request = new JSONObject(json);
                int id = request.getInt("id");
                runOnUiThread(() -> {
                    if (closed || !Policy.HOME.equals(web.getUrl())) return;
                    try {
                        handle(request).whenCompleteAsync((value, error) -> {
                            if (error == null) send(Map.of("id", id, "result", value));
                            else fail(id, error);
                        }, getMainExecutor());
                    } catch (RuntimeException | JSONException e) {
                        fail(id, e);
                    }
                });
            } catch (JSONException ignored) { /* A malformed request has no reply id. */ }
        }
    }

    private CompletableFuture<?> handle(JSONObject request) throws JSONException {
        String method = request.getString("method");
        if ("stop".equals(method)) {
            speech.stop(null);
            return CompletableFuture.completedFuture(true);
        }
        if ("openPermissionGuide".equals(method)) {
            if (!"mic".equals(request.optString("kind")))
                throw new IllegalArgumentException("仅支持打开麦克风权限设置。");
            try {
                startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", getPackageName(), null)));
                return CompletableFuture.completedFuture(true);
            } catch (ActivityNotFoundException | SecurityException unavailable) {
                throw new IllegalStateException("请在系统设置中找到「VoxPerch」，进入「权限」检查麦克风。");
            }
        }
        if ("exportTxt".equals(method)) return saveFile(request.getString("text"), SAVE_TEXT);
        if ("notesStatus".equals(method)) {
            String calendar = canOpen(calendarEditor()) ? "editor"
                : canOpen(document(SAVE_CALENDAR)) ? "ics" : "none";
            return CompletableFuture.completedFuture(new JSONObject(Map.of(
                "available", false, "engine", "本机提取",
                "hint", "当前 Android 版在本机提取原文要点，无需下载生成模型。",
                "calendar", calendar)));
        }
        if ("summarizeNotes".equals(method))
            throw new IllegalStateException("当前 Android 版使用本机提取式纪要。");
        if ("calendarDraft".equals(method)) return calendarDraft(request);
        String source = request.getString("source");
        String target = request.getString("target");
        if (!source.matches("[a-z]{2,3}(-[A-Za-z]{2,4}){0,2}") || !target.matches("zh|en|ja"))
            throw new IllegalArgumentException("请选择有效的语言。");
        Translations.Pair pair = new Translations.Pair(Policy.language(source), target);
        return switch (method) {
            case "status" -> speech.status(source).thenCombine(translations.status(pair), (s, t) ->
                new JSONObject(Map.of("speech", s.value(), "translation", t.value(),
                    "systemAudio", false, "speechEngine", "Android 本机识别",
                    "translationEngine", t.engine(), "speechHint", s.hint(), "translationHint", t.hint())));
            case "downloadSpeech" -> speech.download(source);
            case "downloadTranslation" -> translations.download(pair);
            case "start" -> speech.start(source, request.getString("audio"));
            case "translate" -> translations.translate(pair, request.getString("text"));
            default -> throw new IllegalArgumentException("此设备不支持这项操作。");
        };
    }

    private boolean canOpen(Intent intent) {
        return intent.resolveActivity(getPackageManager()) != null;
    }

    private static Intent calendarEditor() {
        return new Intent(Intent.ACTION_INSERT, CalendarContract.Events.CONTENT_URI);
    }

    private CompletableFuture<Boolean> calendarDraft(JSONObject request) throws JSONException {
        String title = request.getString("title").strip();
        String note = request.optString("note");
        long start = request.getLong("startMs");
        long end = request.getLong("endMs");
        if (title.isBlank() || title.length() > 512 || note.length() > 20000 || start <= 0 || end <= start)
            throw new IllegalArgumentException("请检查日程标题、说明和起止时间。");
        Intent editor = calendarEditor();
        if (canOpen(editor)) {
            editor.putExtra(CalendarContract.Events.TITLE, title)
                .putExtra(CalendarContract.Events.DESCRIPTION, note)
                .putExtra(CalendarContract.EXTRA_EVENT_BEGIN_TIME, start)
                .putExtra(CalendarContract.EXTRA_EVENT_END_TIME, end);
            try {
                startActivity(editor);
                // This reports only that the user can review the draft. Never write to the provider.
                return CompletableFuture.completedFuture(true);
            } catch (ActivityNotFoundException | SecurityException changed) {
                throw new IllegalStateException("无法打开日历，请重新检查系统日历应用。");
            }
        }
        if (!canOpen(document(SAVE_CALENDAR))) throw new IllegalStateException("设备没有可用的日历或文件保存器。");
        return saveFile(Policy.calendarFile(request.getString("text")), SAVE_CALENDAR);
    }

    private static Intent document(int code) {
        boolean calendar = code == SAVE_CALENDAR;
        return new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType(calendar ? "text/calendar" : "text/plain")
            .putExtra(Intent.EXTRA_TITLE, calendar ? "VoxPerch.ics" : "VoxPerch.txt");
    }

    private CompletableFuture<Boolean> saveFile(String text, int code) {
        if (exporting != null || text.isBlank()) throw new IllegalStateException("当前无法导出文件。");
        startActivityForResult(document(code), code);
        documentText = text;
        exporting = new CompletableFuture<>();
        return exporting;
    }

    @Override protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if ((code != SAVE_TEXT && code != SAVE_CALENDAR) || exporting == null) return;
        CompletableFuture<Boolean> pending = exporting;
        String text = documentText;
        exporting = null;
        documentText = null;
        if (result != RESULT_OK || data == null || data.getData() == null) {
            if (code == SAVE_CALENDAR) pending.complete(false);
            else pending.completeExceptionally(new IllegalStateException("已取消保存。"));
            return;
        }
        var uri = data.getData();
        CompletableFuture.runAsync(() -> {
            try (OutputStream stream = getContentResolver().openOutputStream(uri, "wt")) {
                if (stream == null) throw new IOException();
                stream.write(text.getBytes(StandardCharsets.UTF_8));
            } catch (IOException | RuntimeException error) {
                pending.completeExceptionally(new IllegalStateException("保存文件失败。"));
                return;
            }
            pending.complete(true);
        });
    }

    private void fail(int id, Throwable error) {
        while (error instanceof CompletionException && error.getCause() != null) error = error.getCause();
        String hint = "本机服务暂不可用，请重试。";
        if (error instanceof TimeoutException) hint = "本机服务响应超时，请重试。";
        else if ((error instanceof IllegalStateException || error instanceof IllegalArgumentException)
            && error.getMessage() != null && error.getMessage().matches(".*[一-龥].*")) hint = error.getMessage();
        send(Map.of("id", id, "error", hint));
    }

    void event(String kind, String text) {
        if ("stopped".equals(kind)) translations.releaseModel();
        send(text == null ? Map.of("event", kind) : Map.of("event", kind, "text", text));
    }

    void level(float level) {
        if (Float.isFinite(level)) send(Map.of("event", "level", "level", level));
    }

    private void send(Map<String, ?> payload) {
        if (!closed && Policy.HOME.equals(web.getUrl()))
            web.evaluateJavascript("window.__vpNativeMessage?.(" + new JSONObject(payload) + ")", null);
    }

    @Override public void onRequestPermissionsResult(int code, String[] names, int[] grants) {
        super.onRequestPermissionsResult(code, names, grants);
        if (!closed && code == Speech.MIC_PERMISSION)
            speech.permission(grants.length > 0 && grants[0] == PackageManager.PERMISSION_GRANTED);
    }

    @Override protected void onResume() {
        super.onResume();
        if (resumedOnce) event("refresh", null);
        resumedOnce = true;
    }

    @Override protected void onStop() {
        speech.stop(null);
        super.onStop();
    }

    @Override protected void onDestroy() {
        closed = true;
        speech.close();
        translations.close();
        web.removeJavascriptInterface(BRIDGE);
        web.destroy();
        super.onDestroy();
    }
}
