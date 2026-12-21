import AppKit
import Foundation
import SwiftUI
import Translation

public typealias LsAppleTranslationCallback = @convention(c) (
    UnsafeMutableRawPointer?, Int32, UnsafePointer<CChar>?
) -> Void

private enum TranslationResult: Int32 {
    case ready = 0
    case needsDownload = 1
    case unsupported = 2
    case failed = 3
    case unavailable = 4
}

// Rust transfers the context to the bridge until the callback. The bridge doesn't
// dereference it, and the UTF-8 result is valid for the duration of the callback.
private struct TranslationReply: @unchecked Sendable {
    let context: UnsafeMutableRawPointer?
    let callback: LsAppleTranslationCallback

    func send(_ result: TranslationResult, _ message: String? = nil) {
        if let message {
            message.withCString { callback(context, result.rawValue, $0) }
        } else {
            callback(context, result.rawValue, nil)
        }
    }
}

private struct LanguagePair: Sendable {
    let source: Locale.Language
    let target: Locale.Language

    init?(_ source: UnsafePointer<CChar>?, _ target: UnsafePointer<CChar>?) {
        guard let source, let target,
              let sourceID = String(validatingUTF8: source), !sourceID.isEmpty,
              let targetID = String(validatingUTF8: target), !targetID.isEmpty else {
            return nil
        }
        self.source = Self.language(sourceID)
        self.target = Self.language(targetID)
    }

    private static func language(_ identifier: String) -> Locale.Language {
        switch identifier.lowercased().replacingOccurrences(of: "_", with: "-") {
        case "zh", "zh-cn", "zh-sg":
            return Locale.Language(identifier: "zh-Hans")
        case "zh-tw", "zh-hk", "zh-mo":
            return Locale.Language(identifier: "zh-Hant")
        default:
            return Locale.Language(identifier: identifier)
        }
    }

    @available(macOS 26.0, *)
    func status() async -> TranslationResult {
        switch await LanguageAvailability().status(from: source, to: target) {
        case .installed: return .ready
        case .supported: return .needsDownload
        case .unsupported: return .unsupported
        @unknown default: return .failed
        }
    }
}

@_cdecl("ls_apple_translation_status")
public func lsAppleTranslationStatus(
    _ source: UnsafePointer<CChar>?, _ target: UnsafePointer<CChar>?,
    _ context: UnsafeMutableRawPointer?, _ callback: LsAppleTranslationCallback
) {
    let reply = TranslationReply(context: context, callback: callback)
    guard #available(macOS 26.0, *) else {
        reply.send(.unavailable)
        return
    }
    guard let pair = LanguagePair(source, target) else {
        reply.send(.unsupported)
        return
    }
    Task { reply.send(await pair.status()) }
}

@_cdecl("ls_apple_translate")
public func lsAppleTranslate(
    _ source: UnsafePointer<CChar>?, _ target: UnsafePointer<CChar>?, _ text: UnsafePointer<CChar>?,
    _ context: UnsafeMutableRawPointer?, _ callback: LsAppleTranslationCallback
) {
    let reply = TranslationReply(context: context, callback: callback)
    guard #available(macOS 26.0, *) else {
        reply.send(.unavailable)
        return
    }
    guard let pair = LanguagePair(source, target) else {
        reply.send(.unsupported)
        return
    }
    guard let text, let input = String(validatingUTF8: text) else {
        reply.send(.failed, "翻译文本无效")
        return
    }
    Task {
        let session = TranslationSession(installedSource: pair.source, target: pair.target)
        do {
            let response = try await session.translate(input)
            reply.send(.ready, response.targetText)
        } catch TranslationError.notInstalled {
            reply.send(.needsDownload)
        } catch TranslationError.unsupportedSourceLanguage,
                TranslationError.unsupportedTargetLanguage,
                TranslationError.unsupportedLanguagePairing {
            reply.send(.unsupported)
        } catch {
            reply.send(.failed, error.localizedDescription)
        }
    }
}

@_cdecl("ls_apple_prepare_translation")
public func lsApplePrepareTranslation(
    _ source: UnsafePointer<CChar>?, _ target: UnsafePointer<CChar>?,
    _ context: UnsafeMutableRawPointer?, _ callback: LsAppleTranslationCallback
) {
    let reply = TranslationReply(context: context, callback: callback)
    guard #available(macOS 26.0, *) else {
        reply.send(.unavailable)
        return
    }
    guard let pair = LanguagePair(source, target) else {
        reply.send(.unsupported)
        return
    }
    Task { @MainActor in
        let status = await pair.status()
        if status == .needsDownload {
            TranslationDownloadWindow.open(pair, reply: reply)
        } else {
            reply.send(status)
        }
    }
}

@available(macOS 26.0, *)
@MainActor
private final class TranslationDownloadWindow: NSObject, NSWindowDelegate {
    private static var active: TranslationDownloadWindow?
    private var window: NSWindow?
    private var reply: TranslationReply?

    static func open(_ pair: LanguagePair, reply: TranslationReply) {
        guard active == nil else {
            active?.window?.makeKeyAndOrderFront(nil)
            reply.send(.failed, "已有语言包正在下载")
            return
        }
        let download = TranslationDownloadWindow()
        active = download
        download.reply = reply

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 340, height: 96),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        window.title = "Apple 翻译语言包"
        window.isReleasedWhenClosed = false
        window.delegate = download
        window.contentView = NSHostingView(rootView: DownloadLanguageView(pair: pair) { [weak download] result, message in
            download?.finish(result, message)
        })
        download.window = window
        window.center()
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
    }

    private func finish(_ result: TranslationResult, _ message: String?) {
        let completion = reply
        reply = nil
        window?.close()
        completion?.send(result, message)
    }

    func windowWillClose(_ notification: Notification) {
        let completion = reply
        reply = nil
        window = nil
        Self.active = nil
        completion?.send(.failed, "已取消下载")
    }
}

@available(macOS 26.0, *)
private struct DownloadLanguageView: View {
    let pair: LanguagePair
    let complete: @MainActor (TranslationResult, String?) -> Void

    var body: some View {
        ProgressView("正在准备 Apple 翻译语言包…")
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .padding()
            .translationTask(source: pair.source, target: pair.target) { session in
                do {
                    try await session.prepareTranslation()
                    // Apple may return before an already-running language download completes.
                    var status = await pair.status()
                    while status == .needsDownload {
                        try await Task.sleep(for: .seconds(1))
                        status = await pair.status()
                    }
                    complete(status, nil)
                } catch {
                    complete(.failed, error.localizedDescription)
                }
            }
    }
}
