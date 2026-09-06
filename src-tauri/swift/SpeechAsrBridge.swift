// SpeechAsrBridge.swift — macOS 系统 Speech 本机识别桥（T02.5）
//
// 职责边界（架构 2.1/D1）：无状态薄层——只做 API 转接与回调转发，业务逻辑全在
// Rust 侧（asr/system.rs）。识别回调线程不做重活，立即转发到 Rust 传入的回调。
//
// 生命周期：一次 ls_asr_start = 一个识别会话；final 后 Rust 侧发起新会话；
// 长时间无 final 由 Rust 侧 watchdog 重建（Swift 不做超时决策）。
//
// 线程模型：ls_asr_* 入口在 Rust 管道线程调用；Speech 回调在框架内部队列线程，
// 回调内只做 CString 构造与函数指针调用，零锁零重活。

import Foundation
import Speech
import AVFoundation

// MARK: - C ABI 回调函数指针类型（与 asr/system.rs 的 extern "C" 声明一一对应）

// partial/final 文本回调：kind 0=partial 1=final；text 为 UTF-8 C 字符串；
// ctx 为 Rust 传入的不透明指针
public typealias LsTextCallback = @convention(c) (Int32, UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void
// 错误回调：code 见 LsAsrError；ctx 同上
public typealias LsErrorCallback = @convention(c) (Int32, UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void

// MARK: - 错误码（与 Rust asr::AsrError.code() 对齐，勿改数值）

enum LsAsrError: Int32 {
    case ok = 0
    case notAuthorized = 1        // TCC 拒绝/受限
    case unsupportedLocale = 2    // SFSpeechRecognizer(locale:) 返回 nil
    case notOnDevice = 3          // onDeviceOnly 但该语言不支持本机识别
    case sessionFailed = 4        // 识别会话运行期错误（Speech 框架回调 error）
    case notRunning = 5           // 无活动会话（append/stop 时序防御）
}

// MARK: - 桥接会话（start/stop 由 Rust 串行调用，锁保护兜底并发）

private final class BridgeSession {
    var recognizer: SFSpeechRecognizer?
    var request: SFSpeechAudioBufferRecognitionRequest?
    var task: SFSpeechRecognitionTask?
    var onText: LsTextCallback?
    var onError: LsErrorCallback?
    var ctx: UnsafeMutableRawPointer?

    // 回调转发（Speech 内部线程调用；只做转发不做重活）
    func forward(kind: Int32, _ text: String) {
        guard let cb = onText, let ctx else { return }
        text.utf8CString.withUnsafeBufferPointer { buf in
            guard let base = buf.baseAddress else { return }
            cb(kind, base, ctx)
        }
    }

    func forwardError(_ code: LsAsrError, _ detail: String) {
        guard let cb = onError, let ctx else { return }
        detail.utf8CString.withUnsafeBufferPointer { buf in
            guard let base = buf.baseAddress else { return }
            cb(code.rawValue, base, ctx)
        }
    }

    func teardown() {
        task?.finish()
        request?.endAudio()
        task = nil
        request = nil
        recognizer = nil
    }
}

private var gSession: BridgeSession?
private var gSessionLock = NSLock()

private func withSessionLock<T>(_ body: () -> T) -> T {
    gSessionLock.lock()
    defer { gSessionLock.unlock() }
    return body()
}

// MARK: - 授权与能力枚举（无会话依赖，任意时刻可调）

/// 当前授权状态：0=notDetermined 1=denied 2=restricted 3=authorized
@_cdecl("ls_asr_authorization_status")
public func lsAsrAuthorizationStatus() -> Int32 {
    Int32(SFSpeechRecognizer.authorizationStatus().rawValue)
}

/// 异步请求授权（弹窗由系统 TCC 出；结果用 ls_asr_wait_authorization 轮询拉取）
@_cdecl("ls_asr_request_authorization")
public func lsAsrRequestAuthorization() {
    SFSpeechRecognizer.requestAuthorization { _ in }
}

/// 阻塞等待授权结果（最长 waitSecs 秒；返回值语义同 ls_asr_authorization_status）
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

// MARK: - 本机语言能力枚举（设置页语言可用性展示；进程级缓存）

private var gLocaleCacheJson: String?
private var gLocaleCacheLock = NSLock()

/// 返回 JSON 数组字符串：[{"id":"zh-CN","onDevice":true},...]（调用方负责 free）。
/// 注意：枚举 60+ locale 需数秒（每语言查一次资产），首次结果进程级缓存。
@_cdecl("ls_asr_locale_list_json")
public func lsAsrLocaleListJson() -> UnsafeMutablePointer<CChar>! {
    gLocaleCacheLock.lock()
    if let cached = gLocaleCacheJson {
        gLocaleCacheLock.unlock()
        return strdup(cached)
    }
    gLocaleCacheLock.unlock()

    var items: [String] = []
    for locale in SFSpeechRecognizer.supportedLocales() {
        let onDevice = SFSpeechRecognizer(locale: locale)?.supportsOnDeviceRecognition ?? false
        let id = locale.identifier.replacingOccurrences(of: "_", with: "-")
        items.append("{\"id\":\"\(id)\",\"onDevice\":\(onDevice)}")
    }
    let json = "[" + items.joined(separator: ",") + "]"

    gLocaleCacheLock.lock()
    gLocaleCacheJson = json
    gLocaleCacheLock.unlock()
    return strdup(json)
}

/// 供 asr_status 快速判断单语言（走缓存，无缓存时仅查询该 locale 本身）
@_cdecl("ls_asr_locale_ondevice")
public func lsAsrLocaleOnDevice(localeId: UnsafePointer<CChar>) -> Int32 {
    let foundationId = String(cString: localeId).replacingOccurrences(of: "-", with: "_")
    guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: foundationId)) else {
        return -1
    }
    return recognizer.supportsOnDeviceRecognition ? 1 : 0
}

// MARK: - 识别会话生命周期

/// 懒加载 16k mono Float32 处理格式（AVAudioFormat 单例）
private let processFormat: AVAudioFormat = AVAudioFormat(
    commonFormat: .pcmFormatFloat32,
    sampleRate: 16000,
    channels: 1,
    interleaved: false
)!

/// 开始识别会话。
/// - localeId: BCP 47（如 "zh-CN"）
/// - onDeviceOnly: true = requiresOnDeviceRecognition 强制本机（安全红线：绝不回退服务器）
/// - 返回 LsAsrError 原始值（0 = 成功）
@_cdecl("ls_asr_start")
public func lsAsrStart(
    localeId: UnsafePointer<CChar>,
    onDeviceOnly: Bool,
    onText: @escaping LsTextCallback,
    onError: @escaping LsErrorCallback,
    ctx: UnsafeMutableRawPointer?
) -> Int32 {
    // 已有会话先停（Rust 侧保证成对调用，这里兜底防泄漏）
    lsAsrStop()

    let foundationId = String(cString: localeId).replacingOccurrences(of: "-", with: "_")
    guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: foundationId)) else {
        return LsAsrError.unsupportedLocale.rawValue
    }
    if onDeviceOnly && !recognizer.supportsOnDeviceRecognition {
        return LsAsrError.notOnDevice.rawValue
    }

    let session = BridgeSession()
    session.recognizer = recognizer
    session.onText = onText
    session.onError = onError
    session.ctx = ctx

    let authStatus = SFSpeechRecognizer.authorizationStatus()
    guard authStatus == .authorized else {
        return LsAsrError.notAuthorized.rawValue
    }

    let request = SFSpeechAudioBufferRecognitionRequest()
    request.shouldReportPartialResults = true
    if onDeviceOnly {
        request.requiresOnDeviceRecognition = true
    }
    session.request = request

    let task = recognizer.recognitionTask(with: request) { [weak session] result, error in
        guard let session else { return }
        if let result {
            let text = result.bestTranscription.formattedString
            if result.isFinal {
                session.forward(kind: 1, text)
            } else {
                session.forward(kind: 0, text)
            }
        }
        if let error {
            // 216 = canceled（正常停机路径），不报错误
            let nsError = error as NSError
            if nsError.domain == "kAFAssistantErrorDomain" && nsError.code == 216 {
                return
            }
            session.forwardError(.sessionFailed, "\(nsError.domain)#\(nsError.code)")
        }
    }
    session.task = task

    withSessionLock { gSession = session }
    return LsAsrError.ok.rawValue
}

// MARK: - 音频供给与停止

/// 灌入音频帧（f32/16kHz/mono；Rust 管道线程调用）
@_cdecl("ls_asr_append_audio")
public func lsAsrAppendAudio(samples: UnsafePointer<Float32>, count: Int) {
    let session = withSessionLock { gSession }
    guard let request = session?.request else { return }
    guard let buffer = AVAudioPCMBuffer(pcmFormat: processFormat, frameCapacity: AVAudioFrameCount(count)) else {
        return
    }
    buffer.frameLength = AVAudioFrameCount(count)
    if let dst = buffer.floatChannelData?[0], count > 0 {
        memcpy(dst, samples, count * MemoryLayout<Float32>.size)
    }
    request.append(buffer)
}

/// 停止识别会话（幂等；finish 让在途 final 回调跑完，随后释放全部引用）
@_cdecl("ls_asr_stop")
public func lsAsrStop() {
    withSessionLock {
        gSession?.teardown()
        gSession = nil
    }
}
