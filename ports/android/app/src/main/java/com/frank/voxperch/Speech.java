package com.frank.voxperch;

import android.Manifest;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.speech.ModelDownloadListener;
import android.speech.RecognitionListener;
import android.speech.RecognitionSupport;
import android.speech.RecognitionSupportCallback;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;

import static android.speech.SpeechRecognizer.*;

final class Speech {
    static final int MIC_PERMISSION = 100;
    private static final String MIC_ACCESS =
        "mic-access|请在「VoxPerch」的应用信息中打开「权限」，允许使用麦克风。";
    record State(String value, String hint, boolean settings, boolean canTry) {}
    private static final State SETTINGS = new State("downloadable",
        "请打开系统语音输入设置，启用本机识别服务并安装离线语音包。", true, false);
    private static final State UNKNOWN = new State("checking",
        "系统服务没有返回离线包列表。开始时仅尝试本机识别。", false, true);
    private final MainActivity activity;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Set<String> missing = new HashSet<>();
    private final Set<SpeechRecognizer> queries = new HashSet<>();
    private SpeechRecognizer active;
    private Runnable readyTimeout;
    private CompletableFuture<Boolean> starting;
    private String language;
    private int generation;
    private int errors;
    private boolean closed;

    Speech(MainActivity activity) { this.activity = activity; }

    private Intent intent(String source) {
        return new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE, source)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
            .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true);
    }

    private SpeechRecognizer open() {
        if (closed || !SpeechRecognizer.isOnDeviceRecognitionAvailable(activity)) {
            throw new IllegalStateException("设备未提供本机语音识别服务。");
        }
        return SpeechRecognizer.createOnDeviceSpeechRecognizer(activity);
    }

    private void release(SpeechRecognizer recognizer) {
        if (queries.remove(recognizer)) recognizer.destroy();
    }

    CompletableFuture<State> status(String source) {
        if (active != null && source.equals(language))
            return CompletableFuture.completedFuture(new State("ready", "", false, true));
        State unknown = missing.contains(source)
            ? new State("downloadable", "请安装 " + source + " 离线语音包。", false, false) : UNKNOWN;
        CompletableFuture<State> result = new CompletableFuture<>();
        try {
            SpeechRecognizer check = open();
            queries.add(check);
            result.whenCompleteAsync((value, error) -> release(check), activity.getMainExecutor());
            check.checkRecognitionSupport(intent(source), activity.getMainExecutor(), new RecognitionSupportCallback() {
                @Override public void onSupportResult(RecognitionSupport support) {
                    if (closed || result.isDone()) return;
                    String value = Policy.speechState(source, support.getInstalledOnDeviceLanguages(),
                        support.getPendingOnDeviceLanguages(), support.getSupportedOnDeviceLanguages());
                    switch (value) {
                        case "ready":
                            missing.remove(source);
                            result.complete(new State(value, "", false, true));
                            break;
                        case "checking":
                            result.complete(new State(value, "系统正在准备 " + source + " 语音包。", false, false));
                            break;
                        case "downloadable":
                            result.complete(new State(value, "请下载 " + source + " 本机语音包。", false, false));
                            break;
                        default:
                            result.complete(new State("downloadable",
                                "此服务未列出 " + source + "。请在系统语音输入设置中查看其他离线包。", true, false));
                    }
                }
                @Override public void onError(int code) {
                    if (code == ERROR_LANGUAGE_UNAVAILABLE)
                        result.complete(new State("downloadable", "请下载 " + source + " 离线语音包。", false, false));
                    else if (code == ERROR_LANGUAGE_NOT_SUPPORTED) result.complete(SETTINGS);
                    else result.complete(unknown);
                }
            });
        } catch (SecurityException ignored) {
            result.complete(unknown);
        } catch (RuntimeException ignored) {
            result.complete(SETTINGS);
        }
        return result.completeOnTimeout(unknown, 4, TimeUnit.SECONDS);
    }

    private void settings() {
        for (String action : List.of(Settings.ACTION_VOICE_INPUT_SETTINGS, Settings.ACTION_INPUT_METHOD_SETTINGS,
                                     Settings.ACTION_SETTINGS)) {
            try { activity.startActivity(new Intent(action)); return; }
            catch (ActivityNotFoundException | SecurityException ignored) {}
        }
        throw new IllegalStateException("请从系统设置中打开语音输入，安装离线语音包。");
    }

    CompletableFuture<Boolean> download(String source) {
        return status(source).thenApplyAsync(state -> {
            if (closed) throw new IllegalStateException("应用已关闭。");
            if (state.settings()) { settings(); return true; }
            if (state.value().equals("ready")) return true;
            if (state.value().equals("checking") && !state.canTry()) throw new IllegalStateException(state.hint());
            try {
                SpeechRecognizer download = open();
                queries.add(download);
                main.postDelayed(() -> release(download), 180_000);
                if (Build.VERSION.SDK_INT >= 34) {
                    download.triggerModelDownload(intent(source), activity.getMainExecutor(), new ModelDownloadListener() {
                        @Override public void onProgress(int progress) {}
                        @Override public void onSuccess() { finish(null); }
                        @Override public void onScheduled() { finish(null); }
                        @Override public void onError(int error) {
                            finish("系统未能确认 " + source + " 语音包下载，请在系统语音输入设置中检查离线语言包。");
                        }
                        private void finish(String error) {
                            if (closed) return;
                            release(download);
                            if (error != null) activity.event("error", error);
                            activity.event("refresh", null);
                        }
                    });
                } else {
                    download.triggerModelDownload(intent(source));
                }
                // API 33 has no completion callback. API 34+ may only report a scheduled download.
                for (long delay : new long[]{3500, 15000, 60000}) {
                    main.postDelayed(() -> activity.event("refresh", null), delay);
                }
            } catch (RuntimeException noDownload) {
                settings();
            }
            return true;
        }, activity.getMainExecutor());
    }

    CompletableFuture<Boolean> start(String source, String audio) {
        if (!Policy.micOnly(audio))
            throw new IllegalArgumentException("Android 版只支持麦克风。请明确选择麦克风后再开始。");
        if (language != null) throw new IllegalStateException("语音识别已启动。");
        if (closed || !activity.hasWindowFocus()) throw new IllegalStateException("请在前台启动字幕。");
        language = source;
        errors = 0;
        generation++;
        CompletableFuture<Boolean> result = new CompletableFuture<>();
        starting = result;
        if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
            checkStart();
        else activity.requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, MIC_PERMISSION);
        return result;
    }

    void permission(boolean granted) {
        if (starting == null) return;
        if (granted) checkStart();
        else stop(MIC_ACCESS);
    }

    private void checkStart() {
        int ticket = generation;
        status(language).thenAcceptAsync(state -> {
            if (closed || ticket != generation || starting == null) return;
            if (!state.canTry()) {
                stop(state.hint());
                activity.event("refresh", null);
                return;
            }
            listen(ticket);
        }, activity.getMainExecutor());
    }

    private void clearReadyTimeout() {
        if (readyTimeout != null) main.removeCallbacks(readyTimeout);
        readyTimeout = null;
    }

    private void listen(int ticket) {
        if (closed || ticket != generation) return;
        try {
            SpeechRecognizer recognizer = open();
            active = recognizer;
            recognizer.setRecognitionListener(new RecognitionListener() {
                private boolean valid() { return !closed && active == recognizer && ticket == generation; }
                private void restart(long delayMs) {
                    clearReadyTimeout();
                    active = null;
                    recognizer.destroy();
                    main.postDelayed(() -> listen(ticket), delayMs);
                }
                @Override public void onReadyForSpeech(Bundle params) {
                    if (!valid()) return;
                    clearReadyTimeout();
                    if (starting != null) {
                        starting.complete(true);
                        starting = null;
                    }
                }
                @Override public void onBeginningOfSpeech() { onReadyForSpeech(null); }
                @Override public void onRmsChanged(float rms) {
                    if (valid()) activity.level(Math.max(0, Math.min(1, (rms + 2) / 14)));
                }
                @Override public void onBufferReceived(byte[] buffer) {}
                @Override public void onEndOfSpeech() {}
                @Override public void onEvent(int type, Bundle data) {}
                @Override public void onPartialResults(Bundle data) {
                    if (!valid()) return;
                    onReadyForSpeech(null);
                    text(data, "partial");
                }
                @Override public void onResults(Bundle data) {
                    if (!valid()) return;
                    onReadyForSpeech(null);
                    errors = 0;
                    text(data, "final");
                    restart(300);
                }
                @Override public void onError(int code) {
                    if (!valid()) return;
                    if (code == ERROR_SPEECH_TIMEOUT || code == ERROR_NO_MATCH) {
                        onReadyForSpeech(null);
                        activity.event("partial", "");
                        restart(450);
                    } else if (code == ERROR_RECOGNIZER_BUSY && ++errors < 3) {
                        restart(750L * errors);
                    } else if (code == ERROR_LANGUAGE_NOT_SUPPORTED || code == ERROR_LANGUAGE_UNAVAILABLE) {
                        missing.add(language);
                        stop("无法使用 " + language + " 本机识别，请先安装对应离线语音包。");
                        activity.event("refresh", null);
                    } else if (code == ERROR_INSUFFICIENT_PERMISSIONS) {
                        stop(MIC_ACCESS);
                    } else {
                        stop("本机语音服务已中断（" + code + "），请检查麦克风和离线语音包。");
                    }
                }
            });
            // Each restart creates a fresh recognizer; the initial start promise only covers round one.
            readyTimeout = () -> {
                if (ticket == generation && active == recognizer) stop("本机语音服务未响应，请重试。");
            };
            main.postDelayed(readyTimeout, 12000);
            recognizer.startListening(intent(language));
        } catch (SecurityException denied) {
            stop(MIC_ACCESS);
        } catch (RuntimeException error) {
            stop("无法启动本机语音服务，请检查语音输入设置。");
        }
    }

    private void text(Bundle result, String kind) {
        List<String> values = result.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        if (values != null && !values.isEmpty() && values.get(0) != null)
            activity.event(kind, values.get(0));
    }

    void stop(String error) {
        clearReadyTimeout();
        generation++;
        boolean running = language != null;
        language = null;
        SpeechRecognizer old = active;
        active = null;
        if (old != null) {
            old.cancel();
            old.destroy();
        }
        if (starting != null) {
            starting.completeExceptionally(new IllegalStateException(error == null ? "已取消启动。" : error));
            starting = null;
        } else if (error != null) activity.event("error", error);
        if (running) activity.event("stopped", null);
    }

    void close() {
        closed = true;
        main.removeCallbacksAndMessages(null);
        stop(null);
        queries.forEach(SpeechRecognizer::destroy);
        queries.clear();
    }
}
