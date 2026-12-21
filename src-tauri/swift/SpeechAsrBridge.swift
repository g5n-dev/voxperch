// Rust owns one retained session per pipeline. Only its worker calls start,
// append and stop. Framework callbacks can arrive on other threads after stop.
import Foundation
import Speech
import AVFoundation

public typealias LsTextCallback = @convention(c) (Int32, UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void
public typealias LsErrorCallback = @convention(c) (Int32, UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void

private enum LsAsrError: Int32 {
    case ok = 0, notAuthorized, unsupportedLocale, notOnDevice, sessionFailed
}

// MARK: - Legacy Speech authorization

@_cdecl("ls_asr_authorization_status")
public func lsAsrAuthorizationStatus() -> Int32 {
    Int32(SFSpeechRecognizer.authorizationStatus().rawValue)
}

@_cdecl("ls_asr_request_authorization")
public func lsAsrRequestAuthorization() {
    SFSpeechRecognizer.requestAuthorization { _ in }
}

@_cdecl("ls_asr_wait_authorization")
public func lsAsrWaitAuthorization(waitSecs: Double) -> Int32 {
    let deadline = Date().addingTimeInterval(waitSecs)
    while Date() < deadline {
        let s = SFSpeechRecognizer.authorizationStatus()
        if s != .notDetermined {
            return Int32(s.rawValue)
        }
        Thread.sleep(forTimeInterval: 0.05)
    }
    return Int32(SFSpeechRecognizer.authorizationStatus().rawValue)
}

// MARK: - Installed on-device languages

private func localeID(_ id: String) -> String {
    id.replacingOccurrences(of: "_", with: "-")
}

// The Rust worker may ask three times in one asr_status call. Share a read but
// keep it fresh when languages are installed or removed in System Settings.
private struct AnalyzerCatalog: Sendable {
    var installed = Set<String>()
    var supported = Set<String>()

    @available(macOS 26.0, *)
    static func read() async -> Self {
        let installed = await SpeechTranscriber.installedLocales
        let supported = await SpeechTranscriber.supportedLocales
        return Self(installed: Set(installed.map { localeID($0.identifier) }),
                    supported: Set(supported.map { localeID($0.identifier) }))
    }
}

private enum SpeechAsset: Int32 {
    case installed = 0, supported, downloading, unsupported, unavailable, failed, limit, timeout
}

private final class AnalyzerInventory: @unchecked Sendable {
    private let lock = NSLock()
    private var cached = AnalyzerCatalog()
    private var validUntil: TimeInterval = 0
    private var reading: DispatchGroup?
    private var installing = Set<String>()

    var catalog: AnalyzerCatalog {
        guard #available(macOS 26.0, *), SpeechTranscriber.isAvailable else { return AnalyzerCatalog() }
        let pending: DispatchGroup? = lock.withLock {
            if ProcessInfo.processInfo.systemUptime < validUntil { return nil }
            if let reading { return reading }
            let group = DispatchGroup()
            group.enter()
            reading = group
            Task.detached { [self] in
                let snapshot = await AnalyzerCatalog.read()
                lock.withLock {
                    // A completed install supersedes an older in-flight read.
                    if reading === group {
                        cached = snapshot
                        validUntil = ProcessInfo.processInfo.systemUptime + 1
                        reading = nil
                    }
                }
                group.leave()
            }
            return group
        }
        if pending?.wait(timeout: .now() + 2) == .timedOut {
            lock.withLock {
                if reading === pending {
                    reading = nil
                    validUntil = ProcessInfo.processInfo.systemUptime + 2
                }
            }
        }
        return lock.withLock { cached }
    }

    func state(_ id: String) -> SpeechAsset {
        let current = catalog
        if current.installed.contains(id) { return .installed }
        if lock.withLock({ installing.contains(id) }) { return .downloading }
        if current.supported.isEmpty { return .unavailable }
        return current.supported.contains(id) ? .supported : .unsupported
    }

    func begin(_ id: String) -> Bool {
        lock.withLock { installing.insert(id).inserted }
    }

    func end(_ id: String, updated: AnalyzerCatalog?) {
        lock.withLock {
            installing.remove(id)
            if let updated {
                reading = nil
                cached = updated
                validUntil = ProcessInfo.processInfo.systemUptime + 1
            }
        }
    }
}

private let inventory = AnalyzerInventory()

@_cdecl("ls_asr_asset_status")
public func lsAsrAssetStatus(localeId: UnsafePointer<CChar>) -> Int32 {
    inventory.state(localeID(String(cString: localeId))).rawValue
}

// Only the explicit user action below requests assets. Status queries never
// prompt for Speech permissions, create a microphone input, or start a download.
@available(macOS 26.0, *)
private final class SpeechInstall: @unchecked Sendable {
    private let done = DispatchSemaphore(value: 0)
    private var result = SpeechAsset.failed

    func run(_ id: String) -> SpeechAsset {
        guard inventory.begin(id) else { return .downloading }
        let worker = Task.detached { [self] in
            var updated: AnalyzerCatalog?
            defer {
                inventory.end(id, updated: updated)
                done.signal()
            }
            guard let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: id))
            else { result = .unsupported; return }
            let module = SpeechTranscriber(locale: locale, preset: SpeechPunctuation.supports(locale)
                ? .timeIndexedProgressiveTranscription : .progressiveTranscription)
            do {
                try Task.checkCancellation()
                if let request = try await AssetInventory.assetInstallationRequest(supporting: [module]) {
                    try Task.checkCancellation()
                    try await request.downloadAndInstall()
                }
                // A nil request can mean already installed. Verify the same
                // inventory the recognition engine uses before reporting success.
                let snapshot = await AnalyzerCatalog.read()
                updated = snapshot
                result = snapshot.installed.contains(id) ? .installed : .failed
            } catch let error as SFSpeechError where error.code == .tooManyAssetLocalesAllocated {
                result = .limit
            } catch {
                result = .failed
            }
        }
        // The Rust command runs on the blocking pool. No pointer into Rust is
        // retained by Swift if the system service outlives this bounded wait.
        if done.wait(timeout: .now() + 300) == .timedOut {
            worker.cancel()
            return .timeout
        }
        return result
    }
}

@_cdecl("ls_asr_prepare")
public func lsAsrPrepare(localeId: UnsafePointer<CChar>) -> Int32 {
    guard #available(macOS 26.0, *), SpeechTranscriber.isAvailable else {
        return SpeechAsset.unavailable.rawValue
    }
    let id = localeID(String(cString: localeId))
    let state = inventory.state(id)
    guard state == .supported else { return state.rawValue }
    return SpeechInstall().run(id).rawValue
}

@_cdecl("ls_asr_uses_analyzer")
public func lsAsrUsesAnalyzer(localeId: UnsafePointer<CChar>) -> Bool {
    inventory.catalog.installed.contains(localeID(String(cString: localeId)))
}

@_cdecl("ls_asr_locale_ondevice")
public func lsAsrLocaleOnDevice(localeId: UnsafePointer<CChar>) -> Int32 {
    let id = localeID(String(cString: localeId))
    let catalog = inventory.catalog
    if catalog.installed.contains(id) { return 1 }
    if let recognizer = SFSpeechRecognizer(locale: Locale(identifier: id)) {
        return recognizer.supportsOnDeviceRecognition ? 1 : 0
    }
    return catalog.supported.contains(id) ? 0 : -1
}

private struct Capability: Encodable {
    let id: String
    let onDevice: Bool
    let usesAnalyzer: Bool
}

@_cdecl("ls_asr_locale_list_json")
public func lsAsrLocaleListJson() -> UnsafeMutablePointer<CChar>! {
    let catalog = inventory.catalog
    let legacy = SFSpeechRecognizer.supportedLocales().map { localeID($0.identifier) }
    let ids = catalog.installed.union(catalog.supported).union(legacy).sorted()
    let capabilities = ids.map { id in
        let analyzer = catalog.installed.contains(id)
        let available = analyzer ||
            (SFSpeechRecognizer(locale: Locale(identifier: id))?.supportsOnDeviceRecognition ?? false)
        return Capability(id: id, onDevice: available, usesAnalyzer: analyzer)
    }
    guard let data = try? JSONEncoder().encode(capabilities) else { return strdup("[]") }
    return strdup(String(decoding: data, as: UTF8.self))
}

// MARK: - Callbacks

// Invalidation waits for any callback already using Rust's borrowed context.
// Subsequent task results and pending partials cannot touch freed Rust memory.
private final class Callbacks: @unchecked Sendable {
    private let lock = NSLock()
    private var context: UnsafeMutableRawPointer?
    private let onText: LsTextCallback
    private let onError: LsErrorCallback
    private var pending: Task<Void, Never>?

    init(_ context: UnsafeMutableRawPointer?, _ onText: @escaping LsTextCallback, _ onError: @escaping LsErrorCallback) {
        self.context = context
        self.onText = onText
        self.onError = onError
    }

    func forward(_ text: String, final: Bool) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        lock.withLock {
            guard let context else { return }
            pending?.cancel()
            if final {
                pending = nil
                trimmed.withCString { onText(1, $0, context) }
            } else if !trimmed.isEmpty {
                // SpeechTranscriber emits bursts of word updates. Coalesce before
                // pipeline throttling so the most recent text is displayed.
                pending = Task.detached { [weak self] in
                    do { try await Task.sleep(for: .milliseconds(30)) } catch { return }
                    self?.sendPartial(trimmed)
                }
            }
        }
    }

    private func sendPartial(_ text: String) {
        lock.withLock {
            guard let context, !Task.isCancelled else { return }
            text.withCString { onText(0, $0, context) }
        }
    }

    func failed(_ error: Error) {
        lock.withLock {
            guard let context else { return }
            pending?.cancel()
            let detail = error as NSError
            "\(detail.domain)#\(detail.code)".withCString {
                onError(LsAsrError.sessionFailed.rawValue, $0, context)
            }
            self.context = nil
        }
    }

    var active: Bool { lock.withLock { context != nil } }
    var hasPartial: Bool { lock.withLock { context != nil && pending != nil } }

    func invalidate() {
        lock.withLock {
            pending?.cancel()
            context = nil
        }
    }
}

// MARK: - Session lifetime and audio

private final class BridgeSession {
    let callbacks: Callbacks
    let format: AVAudioFormat
    let append: (AVAudioPCMBuffer) -> Void
    let cancel: () -> Void

    init(_ callbacks: Callbacks, format: AVAudioFormat,
         append: @escaping (AVAudioPCMBuffer) -> Void, cancel: @escaping () -> Void) {
        self.callbacks = callbacks
        self.format = format
        self.append = append
        self.cancel = cancel
    }

    @available(macOS 26.0, *)
    static func continuous(_ locale: Locale, _ callbacks: Callbacks) -> BridgeSession? {
        // The pipeline already supplies 16 kHz mono. SpeechTranscriber accepts
        // this rate as Int16, so only the sample representation needs converting.
        let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: false)!
        let punctuate = SpeechPunctuation.supports(locale)
        let pauses = punctuate ? SpeechPauseTimeline() : nil
        let module = SpeechTranscriber(locale: locale, preset: punctuate
            ? .timeIndexedProgressiveTranscription : .progressiveTranscription)
        let analyzer = SpeechAnalyzer(modules: [module])
        let (stream, input) = AsyncStream<AnalyzerInput>.makeStream(bufferingPolicy: .bufferingNewest(512))
        let started = DispatchSemaphore(value: 0)
        let worker = Task.detached(priority: .userInitiated) {
            do {
                try await analyzer.prepareToAnalyze(in: format)
                try Task.checkCancellation()
                try await analyzer.start(inputSequence: stream)
            } catch {
                callbacks.invalidate()
                started.signal()
                return
            }
            started.signal()
            do {
                for try await result in module.results {
                    if Task.isCancelled { return }
                    let text = punctuate ? SpeechPunctuation.render(result.text, final: result.isFinal,
                                                                    pauses: pauses?.recent ?? [])
                        : String(result.text.characters)
                    callbacks.forward(text, final: result.isFinal)
                }
                // The input stream is open until stop. Unexpected completion
                // requires the same recovery as a failed Speech service.
                if !Task.isCancelled { callbacks.failed(CancellationError()) }
            } catch {
                if !Task.isCancelled { callbacks.failed(error) }
            }
        }
        // A pause can leave a Chinese or Japanese utterance volatile until
        // the next sentence. Ask the framework to finalize it without ending
        // the stream. Other models get more time to place punctuation naturally.
        let cjk = ["zh", "ja", "ko"].contains(locale.language.languageCode?.identifier ?? "")
        let pauseFrames = cjk ? 9600 : 24000  // 600 ms / 1.5 s at 16 kHz
        var quietFrames = 0
        var requested = false
        let session = BridgeSession(callbacks, format: format, append: { buffer in
            let samples = UnsafeBufferPointer(start: buffer.int16ChannelData![0], count: Int(buffer.frameLength))
            let quiet = !samples.contains { $0.magnitude > 32 } // approximately -60 dBFS
            pauses?.observe(quiet: quiet, count: samples.count)
            input.yield(AnalyzerInput(buffer: buffer))
            if !quiet {
                quietFrames = 0
                requested = false
            } else if !requested {
                quietFrames += samples.count
                if quietFrames >= pauseFrames && callbacks.hasPartial {
                    requested = true
                    Task.detached {
                        // Normal automatic endpointing remains available on failure.
                        try? await analyzer.finalize(through: nil)
                    }
                }
            }
        }, cancel: {
            worker.cancel()
            input.finish()
            Task.detached { await analyzer.cancelAndFinishNow() }
        })
        // The Rust ASR worker reports startup to the UI only after the system
        // service has accepted the input stream. It never waits on the main actor.
        guard started.wait(timeout: .now() + 6) == .success, callbacks.active else {
            callbacks.invalidate()
            session.cancel()
            return nil
        }
        return session
    }

    static func legacy(_ recognizer: SFSpeechRecognizer, _ callbacks: Callbacks) -> BridgeSession {
        let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16000, channels: 1, interleaved: false)!
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.shouldReportPartialResults = true
        request.requiresOnDeviceRecognition = true
        request.addsPunctuation = true
        let punctuate = SpeechPunctuation.supports(recognizer.locale)
        let task = recognizer.recognitionTask(with: request) { result, error in
            if let result {
                let text = punctuate ? SpeechPunctuation.render(result.bestTranscription, final: result.isFinal)
                    : result.bestTranscription.formattedString
                callbacks.forward(text, final: result.isFinal)
                if result.isFinal { return }
            }
            if let error { callbacks.failed(error) }
        }
        return BridgeSession(callbacks, format: format, append: request.append, cancel: {
            withExtendedLifetime(recognizer) {
                request.endAudio()
                task.cancel()
            }
        })
    }
}

@_cdecl("ls_asr_start")
public func lsAsrStart(
    localeId: UnsafePointer<CChar>,
    useAnalyzer: Bool,
    onText: @escaping LsTextCallback,
    onError: @escaping LsErrorCallback,
    ctx: UnsafeMutableRawPointer?,
    outSession: UnsafeMutablePointer<UnsafeMutableRawPointer?>
) -> Int32 {
    let locale = Locale(identifier: String(cString: localeId))
    let callbacks = Callbacks(ctx, onText, onError)
    let session: BridgeSession
    if useAnalyzer {
        guard #available(macOS 26.0, *), lsAsrUsesAnalyzer(localeId: localeId) else {
            return LsAsrError.notOnDevice.rawValue
        }
        guard let continuous = BridgeSession.continuous(locale, callbacks) else {
            return LsAsrError.sessionFailed.rawValue
        }
        session = continuous
    } else {
        guard let recognizer = SFSpeechRecognizer(locale: locale) else {
            return LsAsrError.unsupportedLocale.rawValue
        }
        guard recognizer.supportsOnDeviceRecognition else { return LsAsrError.notOnDevice.rawValue }
        guard SFSpeechRecognizer.authorizationStatus() == .authorized else {
            return LsAsrError.notAuthorized.rawValue
        }
        session = .legacy(recognizer, callbacks)
    }
    outSession.pointee = Unmanaged.passRetained(session).toOpaque()
    return LsAsrError.ok.rawValue
}

@_cdecl("ls_asr_append_audio")
public func lsAsrAppendAudio(handle: UnsafeMutableRawPointer, samples: UnsafePointer<Float32>, count: Int) {
    let session = Unmanaged<BridgeSession>.fromOpaque(handle).takeUnretainedValue()
    guard count > 0, let frames = AVAudioFrameCount(exactly: count),
          let buffer = AVAudioPCMBuffer(pcmFormat: session.format, frameCapacity: frames) else { return }
    buffer.frameLength = frames
    if let dst = buffer.int16ChannelData?[0] {
        for i in 0..<count {
            let value = samples[i]
            dst[i] = value.isFinite ? Int16(max(-1, min(1, value)) * 32767) : 0
        }
    } else if let dst = buffer.floatChannelData?[0] {
        memcpy(dst, samples, count * MemoryLayout<Float32>.size)
    }
    session.append(buffer)
}

@_cdecl("ls_asr_stop")
public func lsAsrStop(handle: UnsafeMutableRawPointer) {
    let session = Unmanaged<BridgeSession>.fromOpaque(handle).takeRetainedValue()
    session.callbacks.invalidate()
    session.cancel()
}
