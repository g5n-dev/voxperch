using System.Diagnostics;
using System.Text;
using System.Runtime.InteropServices;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;

namespace VoxPerch;

internal static class Program
{
    [STAThread]
    private static void Main()
    {
        ApplicationConfiguration.Initialize();
        Application.Run(new CaptionWindow());
    }
}

internal sealed class CaptionWindow : Form
{
    private const string Host = "voxperch.invalid";
    private const string Page = "https://" + Host + "/index.html";
    private readonly WebView2 view = new() { Dock = DockStyle.Fill };
    private readonly SemaphoreSlim gate = new(1, 1);
    private LocalSpeech? active;
    private volatile bool closing;
    private bool closed, compact;
    private CancellationTokenSource? liveTranslation;
    private CancellationTokenSource? summary;
    private Rectangle previous;
    private FormWindowState previousState;
    private readonly System.Windows.Forms.Timer resizeTimer = new() { Interval = 15 };
    private readonly Stopwatch animation = new();
    private Rectangle from, to;
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool SystemParametersInfoW(uint action, uint param, out int value, uint flags);
    private sealed record Request(long Id, string Method, string? Source, string? Audio,
        bool Enabled, string? Target, string? Text, bool Translate, string? Kind);
#if LOCAL_TRANSLATOR
    private readonly ILocalTranslator? translator = new WindowsTranslation();
#else
    private readonly ILocalTranslator? translator = null;
#endif

    public CaptionWindow()
    {
        Text = "VoxPerch";
        StartPosition = FormStartPosition.CenterScreen;
        ClientSize = LogicalToDeviceUnits(new Size(960, 600));
        MinimumSize = SizeFromClientSize(LogicalToDeviceUnits(new Size(720, 520)));
        Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        Controls.Add(view);
        resizeTimer.Tick += (_, _) => StepTransition();
        Activated += (_, _) => Send(new { @event = "refresh" });
    }

    protected override async void OnShown(EventArgs e)
    {
        base.OnShown(e);
        var root = Path.Combine(AppContext.BaseDirectory, "wwwroot");
        if (!File.Exists(Path.Combine(root, "index.html"))) {
            ShowError("界面文件缺失，请将整个压缩包解压后再运行 VoxPerch.exe。");
            return;
        }
        try {
            string data = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "VoxPerch", "WebView2");
            // 更名迁移（LiveSubtitles → VoxPerch）：旧 WebView2 用户数据目录整体搬移，
            // 保留 localStorage 中的便携版设置。失败则用全新目录（设置回落默认）。
            try {
                var legacyData = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "LiveSubtitles", "WebView2");
                if (Directory.Exists(legacyData) && !Directory.Exists(data)) {
                    Directory.CreateDirectory(Path.GetDirectoryName(data)!);
                    Directory.Move(legacyData, data);
                }
            } catch { /* 旧数据被占用等情况：用新目录启动 */ }
            var env = await CoreWebView2Environment.CreateAsync(userDataFolder: data);
            if (closing) return;
            await view.EnsureCoreWebView2Async(env);
            if (closing) return;
            view.AllowExternalDrop = false;
            var web = view.CoreWebView2;
            web.Settings.AreDevToolsEnabled = false;
            web.Settings.AreHostObjectsAllowed = false;
            web.Settings.AreDefaultContextMenusEnabled = false;
            web.Settings.AreBrowserAcceleratorKeysEnabled = false;
            web.Settings.IsStatusBarEnabled = false;
            web.Settings.IsWebMessageEnabled = true;
            web.SetVirtualHostNameToFolderMapping(Host, root, CoreWebView2HostResourceAccessKind.Deny);
            bool firstNavigation = true;
            web.NavigationStarting += (_, a) => {
                a.Cancel = !firstNavigation || a.Uri != Page;
                if (!a.Cancel) firstNavigation = false;
            };
            web.FrameNavigationStarting += (_, a) => a.Cancel = true;
            web.NewWindowRequested += (_, a) => a.Handled = true;
            web.PermissionRequested += (_, a) => a.State = CoreWebView2PermissionState.Deny;
            web.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All);
            web.WebResourceRequested += (_, a) => {
                if (!a.Request.Uri.StartsWith("https://" + Host + "/", StringComparison.Ordinal))
                    a.Response = env.CreateWebResourceResponse(null, 403, "Forbidden", "");
            };
            web.WebMessageReceived += Receive;
            web.ProcessFailed += (_, a) => {
                if (a.ProcessFailedKind is CoreWebView2ProcessFailedKind.BrowserProcessExited
                    or CoreWebView2ProcessFailedKind.RenderProcessExited)
                    Dispatch(async () => {
                        await StopListening();
                        ShowError("界面进程意外退出，请重新打开 VoxPerch。");
                    });
            };
            await web.AddScriptToExecuteOnDocumentCreatedAsync("""
                (() => {
                  if (window.top !== window || location.href !== "https://voxperch.invalid/index.html") return;
                  const bridge = window.chrome.webview;
                  window.VoxPerchNative = Object.freeze({
                    postMessage(json) { if (typeof json === "string") bridge.postMessage(json); }
                  });
                  bridge.addEventListener("message", event => window.__vpNativeMessage?.(event.data));
                })();
                """);
            if (!closing) web.Navigate(Page);
        } catch (WebView2RuntimeNotFoundException) {
            ShowError("缺少 Microsoft Edge WebView2 Runtime，请从 Microsoft 安装该运行时后重试。");
        } catch { ShowError("无法加载字幕界面，请检查 WebView2 运行时与解压目录。"); }
    }

    private void ShowError(string text)
    {
        if (closing) return;
        MessageBox.Show(this, text, Text, MessageBoxButtons.OK, MessageBoxIcon.Warning);
        Close();
    }

    private async void Receive(object? sender, CoreWebView2WebMessageReceivedEventArgs args)
    {
        if (closing || args.Source != Page || view.CoreWebView2.Source != Page) return;
        Request? request;
        try {
            var msg = args.TryGetWebMessageAsString();
            if (msg.Length > 4_194_304) return;
            request = BridgeJson.Read<Request>(msg);
            if (msg.Length > 32768 && request?.Method is not ("exportTxt" or "summarizeNotes" or "calendarDraft")) return;
        } catch { return; }
        if (request == null) return;
        long id = request.Id;
        try {
            string source = request.Source ?? "";
            string target = request.Target ?? "";
            object result = request.Method switch {
                "status" => await QueryStatus(source, target),
                "start" => await StartListening(source, request.Audio ?? "", request.Translate),
                "stop" => await StopListening(),
                "downloadSpeech" => OpenSettings(),
                "openPermissionGuide" => OpenPermissionGuide(request.Kind),
                "compact" => SetCompact(request.Enabled),
                "exportTxt" => await ExportText(request.Text),
                "notesStatus" when translator is ILocalNotes notes =>
                    await Task.Run(notes.CheckNotes),
                "notesStatus" => new NotesStatus(false, "本机提取", "当前版本使用本机提取。"),
                "summarizeNotes" => await SummarizeNotes(request.Text),
                "calendarDraft" => await ExportText(request.Text, calendar: true),
                "downloadTranslation" when translator != null =>
                    await Task.Run(() => translator.Download(source, target)),
                "translate" when translator != null && liveTranslation?.Token is { } token =>
                    await Task.Run(() => translator.Translate(request.Text ?? "", source, target, token)),
                "downloadTranslation" or "translate" => throw new UserFault("当前系统没有可用的本机翻译引擎。"),
                _ => throw new UserFault("未知的字幕操作。")
            };
            Send(new { id, result });
        } catch (UserFault error) { Send(new { id, error = error.Message }); }
          catch { Send(new { id, error = "操作未完成，请检查系统设置后重试。" }); }
    }

    private Task<object> QueryStatus(string source, string target) => Task.Run(async () =>
    {
        var state = new TranslationState("unavailable", "", "此设备没有可用的本机翻译引擎。");
        if (translator != null) {
            try { state = await translator.Status(source, target); }
            catch { state = state with { Hint = "无法读取翻译状态，请检查本机语言资源。" }; }
        }
        return LocalSpeech.Status(source, state);
    });

    private static bool OpenPermissionGuide(string? kind)
    {
        var settings = PermissionGuide.Settings(kind) ?? throw new UserFault("仅支持打开麦克风权限设置。");
        try {
            using var process = Process.Start(settings);
            return true;
        } catch {
            throw new UserFault("请在 Windows 设置中搜索「麦克风隐私设置」，允许桌面应用访问麦克风。");
        }
    }

    private static bool OpenSettings()
    {
        try {
            Process.Start(new ProcessStartInfo("ms-settings:regionlanguage") { UseShellExecute = true });
            return true;
        } catch { throw new UserFault("请在 Windows 设置的「时间和语言 → 语言和区域」中安装语音识别。"); }
    }

    private async Task<MeetingNotes> SummarizeNotes(string? text)
    {
        if (translator is not ILocalNotes notes || liveTranslation != null || summary != null)
            throw new UserFault("本机生成模型暂不可用，请使用本机提取。");
        using var cancellation = new CancellationTokenSource();
        summary = cancellation;
        try { return await Task.Run(() => notes.Summarize(text ?? "", cancellation.Token)); }
        finally { summary = null; }
    }

    private async Task<bool> ExportText(string? text, bool calendar = false)
    {
        if (string.IsNullOrWhiteSpace(text)) throw new UserFault("暂无可导出的字幕。");
        if (calendar) {
            try { text = NotesFormat.CalendarFile(text); }
            catch (FormatException) { throw new UserFault("日程内容无效，请重新创建。"); }
        }
        // Return from the WebView2 event before entering a modal Windows dialog.
        await Task.Yield();
        if (closing) return false;
        var ext = calendar ? "ics" : "txt";
        using var dialog = new SaveFileDialog {
            Title = calendar ? "保存日程草稿" : "导出字幕",
            Filter = calendar ? "日历文件 (*.ics)|*.ics" : "字幕文本 (*.txt)|*.txt", DefaultExt = ext,
            FileName = $"实时字幕-{DateTime.Now:yyyy-MM-dd-HHmmss}.{ext}", OverwritePrompt = true
        };
        if (dialog.ShowDialog(this) != DialogResult.OK) return false;
        if (!dialog.FileName.EndsWith("." + ext, StringComparison.OrdinalIgnoreCase))
            throw new UserFault($"请保存为 .{ext} 文件。");
        await File.WriteAllTextAsync(dialog.FileName, calendar ? text : text.ReplaceLineEndings(), new UTF8Encoding(!calendar));
        return true;
    }

    private bool SetCompact(bool enabled)
    {
        if (enabled == compact) return true;
        if (resizeTimer.Enabled) EndTransition();
        if (enabled) {
            previousState = WindowState;
            previous = WindowState == FormWindowState.Normal ? Bounds : RestoreBounds;
            var area = Screen.FromControl(this).WorkingArea;
            WindowState = FormWindowState.Normal;
            MinimumSize = Size.Empty;
            Size size = SizeFromClientSize(LogicalToDeviceUnits(new Size(760, 160)));
            size.Width = Math.Min(size.Width, area.Width);
            to = new Rectangle(area.Left + (area.Width - size.Width) / 2,
                area.Bottom - size.Height - LogicalToDeviceUnits(24), size.Width, size.Height);
        } else {
            WindowState = FormWindowState.Normal;
            to = previous;
        }
        TopMost = compact = enabled;
        from = Bounds;
        const uint SPI_GETCLIENTAREAANIMATION = 0x1042;
        if (SystemInformation.UIEffectsEnabled && SystemInformation.IsMinimizeRestoreAnimationEnabled
            && SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, out int animate, 0) && animate != 0) {
            animation.Restart();
            resizeTimer.Start();
        } else EndTransition();
        return true;
    }

    private void StepTransition()
    {
        double t = animation.Elapsed.TotalMilliseconds / 170;
        if (t >= 1) { EndTransition(); return; }
        double remaining = Math.Pow(1 - t, 3);
        int Ease(int a, int b) => b + (int)Math.Round((a - b) * remaining);
        Bounds = new Rectangle(Ease(from.Left, to.Left), Ease(from.Top, to.Top),
            Ease(from.Width, to.Width), Ease(from.Height, to.Height));
    }

    private void EndTransition()
    {
        resizeTimer.Stop();
        Bounds = to;
        if (!compact) {
            MinimumSize = SizeFromClientSize(LogicalToDeviceUnits(new Size(720, 520)));
            WindowState = previousState;
        }
    }

    private async Task<bool> StartListening(string locale, string audio, bool translate)
    {
        await gate.WaitAsync();
        try {
            if (closing || active != null) throw new UserFault("已有字幕在运行，请先停止。");
            // A new live session takes precedence. The UI already holds the extractive notes.
            if (translate) summary?.Cancel();
            var session = new LocalSpeech(
                (source, evt) => Dispatch(() => { if (source == active) Send(evt); }),
                (source, error) => Dispatch(async () => await StopListening(source, error)));
            active = session;
            liveTranslation = translate ? new CancellationTokenSource() : null;
            try { await Task.Run(() => session.Start(locale, audio)); }
            catch {
                active = null;
                CancelTranslation();
                await Task.Run(session.Dispose);
                throw;
            }
            return true;
        } finally { gate.Release(); }
    }

    private void CancelTranslation()
    {
        var previous = liveTranslation;
        liveTranslation = null;
        previous?.Cancel();
        previous?.Dispose();
    }

    private async Task<bool> StopListening(LocalSpeech? sender = null, string? error = null)
    {
        await gate.WaitAsync();
        try {
            if (active == null || (sender != null && active != sender)) return true;
            var old = active;
            active = null;
            CancelTranslation();
            await Task.Run(old.Dispose);
            if (error != null) Send(new { @event = "error", text = error });
            Send(new { @event = "stopped" });
            return true;
        } finally { gate.Release(); }
    }

    private void Dispatch(Action callback)
    {
        try { if (!closing) BeginInvoke(callback); }
        catch (InvalidOperationException) { /* Form has shut down. */ }
    }

    private void Send(object message)
    {
        if (closing) return;
        try {
            if (view.CoreWebView2?.Source == Page)
                view.CoreWebView2.PostWebMessageAsJson(BridgeJson.Write(message));
        } catch (InvalidOperationException) { /* ProcessFailed handles an exited WebView. */ }
    }

    protected override async void OnFormClosing(FormClosingEventArgs e)
    {
        base.OnFormClosing(e);
        if (closed) return;
        e.Cancel = true;
        if (closing) return;
        closing = true;
        resizeTimer.Dispose();
        await Task.Yield();
        await StopListening();
        if (translator is IDisposable resource) {
            try { await Task.Run(resource.Dispose); } catch { /* No further callbacks during teardown. */ }
        }
        closed = true;
        Close();
    }
}
