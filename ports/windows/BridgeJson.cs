using System.Text.Json;

namespace VoxPerch;

// WebView2 consumes camelCase fields, including records nested in a reply.
internal static class BridgeJson
{
    internal static T? Read<T>(string message) =>
        JsonSerializer.Deserialize<T>(message, JsonSerializerOptions.Web);

    internal static string Write(object message) =>
        JsonSerializer.Serialize(message, JsonSerializerOptions.Web);
}
