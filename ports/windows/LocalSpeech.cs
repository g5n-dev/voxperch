using System.Speech.AudioFormat;
using System.Speech.Recognition;
using NAudio.CoreAudioApi;
using NAudio.Wave;

namespace VoxPerch;

internal sealed class UserFault(string message) : Exception(message);

internal sealed class LocalSpeech(Action<LocalSpeech, object> publish, Action<LocalSpeech, string> failed) : IDisposable
{
    private SpeechRecognitionEngine? engine;
    private WasapiLoopbackCapture? playback;
    private LoopbackStream? stream;
    private volatile bool closing;

    private static RecognizerInfo? Find(string locale)
    {
        // Do not silently substitute another language or an arbitrary third-party SAPI engine.
        return SpeechRecognitionEngine.InstalledRecognizers().FirstOrDefault(info =>
            string.Equals(info.Culture.Name, locale, StringComparison.OrdinalIgnoreCase)
            && (info.Name.Contains("Microsoft", StringComparison.OrdinalIgnoreCase)
                || info.Description.Contains("Microsoft", StringComparison.OrdinalIgnoreCase)
                || info.Id.StartsWith("MS-", StringComparison.OrdinalIgnoreCase)
                || (info.AdditionalInfo.TryGetValue("Vendor", out var vendor)
                    && vendor.Contains("Microsoft", StringComparison.OrdinalIgnoreCase))));
    }

    private static string InstallHint(string locale)
    {
        string language = locale switch {
            "ja-JP" => "日语（日本語）", "zh-CN" => "中文（简体）", "zh-TW" => "中文（繁体）",
            "en-US" => "英语（美国）", "en-GB" => "英语（英国）", "ko-KR" => "韩语",
            "de-DE" => "德语", "fr-FR" => "法语", _ => "所选语言"
        };
        return $"打开 Windows 的「语言和区域」，添加{language}，在「语言选项」下载「语音识别」，完成后重启应用。若仍不可用，此系统可能没有对应的桌面听写引擎。";
    }

    public static bool CanLoopback()
    {
        try {
            using var devices = new MMDeviceEnumerator();
            return devices.HasDefaultAudioEndpoint(DataFlow.Render, Role.Multimedia);
        } catch { return false; }
    }

    public static object Status(string locale, TranslationState translation)
    {
        bool ready;
        try { ready = Find(locale) != null; } catch { ready = false; }
        return new {
            speech = ready ? "ready" : "downloadable",
            speechEngine = "Windows 本机听写",
            speechHint = ready ? "" : InstallHint(locale),
            systemAudio = CanLoopback(),
            compact = true,
            translation = translation.Status,
            translationEngine = translation.Engine,
            translationHint = translation.Hint
        };
    }

    public void Start(string locale, string audio)
    {
        if (audio is not ("system" or "mic")) throw new UserFault("请选择系统声音或麦克风。");
        try {
            var info = Find(locale) ?? throw new UserFault(InstallHint(locale));
            engine = new SpeechRecognitionEngine(info);
            engine.LoadGrammar(new DictationGrammar());
        } catch (UserFault) { throw; }
          catch { throw new UserFault("无法启动本机听写。" + InstallHint(locale)); }

        engine.SpeechHypothesized += (_, e) => Publish("partial", e.Result.Text);
        engine.SpeechRecognized += (_, e) => Publish("final", e.Result.Text);
        engine.SpeechRecognitionRejected += (_, _) => Publish("partial", "");
        engine.AudioLevelUpdated += (_, e) => {
            if (!closing) publish(this, new { @event = "level", level = e.AudioLevel / 100.0 });
        };
        engine.RecognizeCompleted += (_, e) => {
            if (closing) return;
            if (audio == "mic" && e.Error is UnauthorizedAccessException)
                failed(this, PermissionGuide.MicAccess);
            else
                failed(this, e.Error == null ? "本机听写已结束，请重新开始。" : "本机听写中断，请检查语言包和音频设备。");
        };
        try {
            if (audio == "system") {
                playback = new WasapiLoopbackCapture();
                stream = new LoopbackStream(playback.WaveFormat);
                playback.DataAvailable += (_, e) => stream.Push(e.Buffer, e.BytesRecorded);
                playback.RecordingStopped += (_, _) => {
                    if (!closing) failed(this, "系统声音已断开，请检查音频输出设备后重试。");
                };
                engine.SetInputToAudioStream(stream,
                    new SpeechAudioFormatInfo(LoopbackStream.Rate, AudioBitsPerSample.Sixteen, AudioChannel.Mono));
                playback.StartRecording();
            } else {
                engine.SetInputToDefaultAudioDevice();
            }
            engine.RecognizeAsync(RecognizeMode.Multiple);
        } catch {
            throw new UserFault(audio == "system"
                ? "无法读取系统声音，请检查 Windows 的默认播放设备及其共享模式。"
                : PermissionGuide.MicAccess);
        }
    }

    private void Publish(string kind, string text)
    {
        if (!closing) publish(this, new { @event = kind, text });
    }

    public void Dispose()
    {
        if (closing) return;
        closing = true;
        // Wake SAPI before waiting for its cancellation, including when playback has gone silent.
        stream?.Complete();
        try { engine?.RecognizeAsyncCancel(); } catch { }
        try { playback?.StopRecording(); } catch { }
        try { playback?.Dispose(); } catch { }
        try { engine?.Dispose(); } catch { }
        stream?.Dispose();
    }
}
