package com.frank.voxperch;

import android.os.CancellationSignal;
import android.view.translation.TranslationCapability;
import android.view.translation.TranslationContext;
import android.view.translation.TranslationManager;
import android.view.translation.TranslationRequest;
import android.view.translation.TranslationRequestValue;
import android.view.translation.TranslationResponse;
import android.view.translation.TranslationResponseValue;
import android.view.translation.TranslationSpec;
import com.google.android.gms.tasks.Task;
import com.google.mlkit.common.model.DownloadConditions;
import com.google.mlkit.common.model.RemoteModelManager;
import com.google.mlkit.nl.translate.TranslateLanguage;
import com.google.mlkit.nl.translate.TranslateRemoteModel;
import com.google.mlkit.nl.translate.Translation;
import com.google.mlkit.nl.translate.Translator;
import com.google.mlkit.nl.translate.TranslatorOptions;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;

final class Translations {
    record State(String value, String engine, String hint, TranslationCapability system) {}
    record Pair(String from, String to) {}
    private final MainActivity activity;
    private final Executor main;
    private final ExecutorService worker = Executors.newSingleThreadExecutor();
    private final Map<Pair, State> capabilities = new HashMap<>();
    private final TranslationManager system;
    private Pair loadedPair;
    private Translator offline;
    private CompletableFuture<String> systemRequest;
    private boolean closed;

    Translations(MainActivity activity) {
        this.activity = activity;
        main = activity.getMainExecutor();
        system = activity.getSystemService(TranslationManager.class);
    }

    // This service is optional and the platform requires this synchronous query off the UI thread.
    private TranslationCapability installed(Pair pair) {
        if (system == null) return null;
        int text = TranslationSpec.DATA_FORMAT_TEXT;
        try {
            for (TranslationCapability cap : system.getOnDeviceTranslationCapabilities(text, text)) {
                if (cap.getState() == TranslationCapability.STATE_ON_DEVICE
                    && pair.from.equals(cap.getSourceSpec().getLocale().getLanguage())
                    && pair.to.equals(cap.getTargetSpec().getLocale().getLanguage())
                    && (cap.getSupportedTranslationFlags() & TranslationRequest.FLAG_TRANSLATION_RESULT) != 0) {
                    return cap;
                }
            }
        } catch (RuntimeException unavailable) {
            // Some Android installations expose TranslationManager without a local provider.
        }
        return null;
    }

    private static <T> CompletableFuture<T> future(Task<T> task, String error) {
        CompletableFuture<T> result = new CompletableFuture<>();
        task.addOnCompleteListener(done -> {
            if (done.isSuccessful()) result.complete(done.getResult());
            else result.completeExceptionally(new IllegalStateException(error));
        });
        return result;
    }

    private static TranslateRemoteModel model(String lang) {
        return new TranslateRemoteModel.Builder(lang).build();
    }

    private static CompletableFuture<Boolean> present(String lang) {
        // ML Kit stores non-English <-> English models. There is no separate English package.
        if (lang.equals(TranslateLanguage.ENGLISH)) return CompletableFuture.completedFuture(true);
        return future(RemoteModelManager.getInstance().isModelDownloaded(model(lang)), "无法查询离线翻译包。");
    }

    private CompletableFuture<State> offlineState(Pair pair) {
        String from = TranslateLanguage.fromLanguageTag(pair.from);
        String to = TranslateLanguage.fromLanguageTag(pair.to);
        if (from == null || to == null)
            return CompletableFuture.completedFuture(new State("unavailable", "本机翻译", "暂不支持该翻译组合。", null));
        return present(from).thenCombine(present(to), (a, b) -> a && b
            ? new State("ready", "ML Kit 离线翻译", "", null)
            : new State("downloadable", "ML Kit 离线翻译", "请先下载所选语言的离线翻译包。", null));
    }

    CompletableFuture<State> status(Pair pair) {
        if (pair.from.equals(pair.to))
            return CompletableFuture.completedFuture(new State("ready", "同语种，仅转写", "", null));
        return CompletableFuture.supplyAsync(() -> installed(pair), worker)
            .completeOnTimeout(null, 4, TimeUnit.SECONDS)
            .thenComposeAsync(cap -> cap == null ? offlineState(pair) :
                CompletableFuture.completedFuture(new State("ready", "Android 本机翻译", "", cap)), main)
            .exceptionally(e -> new State("unavailable", "本机翻译", "查询离线翻译包失败，请重试。", null))
            .thenApplyAsync(info -> {
                if (!closed) capabilities.put(pair, info);
                return info;
            }, main);
    }

    CompletableFuture<Boolean> download(Pair pair) {
        return status(pair).thenComposeAsync(info -> {
            if (closed || !activity.hasWindowFocus()) throw new IllegalStateException("请从前台下载翻译包。");
            if (info.value.equals("ready")) return CompletableFuture.completedFuture(true);
            if (!info.value.equals("downloadable")) throw new IllegalStateException(info.hint);
            // This path is invoked only by the explicit language-pack button.
            RemoteModelManager manager = RemoteModelManager.getInstance();
            DownloadConditions conditions = new DownloadConditions.Builder().build();
            CompletableFuture<Void> chain = CompletableFuture.completedFuture(null);
            for (String language : List.of(pair.from, pair.to)) {
                chain = chain.thenComposeAsync(v -> present(language).thenComposeAsync(found -> {
                    if (found) return CompletableFuture.completedFuture(null);
                    if (closed) throw new IllegalStateException("应用已关闭。");
                    return future(manager.download(model(language), conditions),
                        "离线翻译包下载失败（" + language + "），请检查网络与剩余空间。");
                }, main), main);
            }
            return chain.thenApplyAsync(v -> {
                activity.event("refresh", null);
                return true;
            }, main);
        }, main);
    }

    CompletableFuture<String> translate(Pair pair, String text) {
        if (pair.from.equals(pair.to)) return CompletableFuture.completedFuture(text);
        State info = capabilities.get(pair);
        if (info == null || !info.value.equals("ready"))
            throw new IllegalStateException("请先检查并下载离线翻译包。");
        if (info.system != null) return platform(info.system, text);
        if (!pair.equals(loadedPair)) {
            releaseModel();
            TranslatorOptions options = new TranslatorOptions.Builder()
                .setSourceLanguage(pair.from).setTargetLanguage(pair.to).build();
            offline = Translation.getClient(options);
            loadedPair = pair;
        }
        return future(offline.translate(text), "离线翻译失败，请检查语言包。")
            .orTimeout(20, TimeUnit.SECONDS);
    }

    private CompletableFuture<String> platform(TranslationCapability cap, String text) {
        CompletableFuture<String> result = new CompletableFuture<>();
        TranslationContext context = new TranslationContext.Builder(cap.getSourceSpec(), cap.getTargetSpec()).build();
        TranslationRequest request = new TranslationRequest.Builder()
            .setFlags(TranslationRequest.FLAG_TRANSLATION_RESULT)
            .setTranslationRequestValues(List.of(TranslationRequestValue.forText(text))).build();
        system.createOnDeviceTranslator(context, main, translator -> {
            if (translator == null) {
                result.completeExceptionally(new IllegalStateException("本机翻译服务暂不可用。"));
                return;
            }
            if (closed || result.isDone()) {
                translator.destroy();
                result.cancel(false);
                return;
            }
            CancellationSignal cancellation = new CancellationSignal();
            result.whenCompleteAsync((value, error) -> {
                if (error != null) cancellation.cancel();
                translator.destroy();
            }, main);
            try {
                translator.translate(request, cancellation, main, response -> {
                    TranslationResponseValue item = response == null ? null : response.getTranslationResponseValues().get(0);
                    if (item == null || item.getText() == null
                        || response.getTranslationStatus() != TranslationResponse.TRANSLATION_STATUS_SUCCESS
                        || item.getStatusCode() != TranslationResponseValue.STATUS_SUCCESS) {
                        result.completeExceptionally(new IllegalStateException("本机翻译未能返回译文。"));
                    } else result.complete(item.getText().toString());
                });
            } catch (RuntimeException error) {
                result.completeExceptionally(new IllegalStateException("本机翻译服务暂不可用。"));
            }
        });
        systemRequest = result;
        result.whenCompleteAsync((value, error) -> {
            if (systemRequest == result) systemRequest = null;
        }, main);
        return result.orTimeout(20, TimeUnit.SECONDS);
    }

    void releaseModel() {
        // Triggers the per-request cancellation signal, or destroys a translator still opening.
        if (systemRequest != null) systemRequest.cancel(false);
        systemRequest = null;
        if (offline != null) offline.close();
        offline = null;
        loadedPair = null;
    }

    void close() {
        closed = true;
        releaseModel();
        worker.shutdownNow();
        capabilities.clear();
    }
}
