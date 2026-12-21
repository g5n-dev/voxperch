using System.Diagnostics;

namespace VoxPerch;

internal static class PermissionGuide
{
    internal const string MicAccess =
        "mic-access|无法读取麦克风，请检查默认输入设备，并确认已允许桌面应用访问麦克风。";

    // Use only the fixed microphone privacy page, never a URI supplied by the web view.
    internal static ProcessStartInfo? Settings(string? kind) => kind == "mic"
        ? new ProcessStartInfo("ms-settings:privacy-microphone") { UseShellExecute = true }
        : null;
}
