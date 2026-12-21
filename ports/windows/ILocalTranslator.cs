namespace VoxPerch;

// A backend must return "unavailable" for language pairs it cannot provide.
// Checking availability must not download assets or transmit subtitle text.
internal sealed record TranslationState(string Status, string Engine, string Hint);
internal interface ILocalTranslator
{
    Task<TranslationState> Status(string source, string target);
    Task<bool> Download(string source, string target);
    Task<string> Translate(string text, string source, string target, CancellationToken cancellation);
}
