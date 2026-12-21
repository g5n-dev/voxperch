import AppKit
import Foundation
import UniformTypeIdentifiers

public typealias PickedModel = @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> Void

// A native picker is the only way to pass a local model file to the importer.
@MainActor
@_cdecl("ls_pick_whisper_file")
public func lsPickWhisperFile(_ parent: UnsafeMutableRawPointer, _ context: UnsafeMutableRawPointer?,
                              _ reply: @escaping PickedModel) {
    let window = Unmanaged<NSWindow>.fromOpaque(parent).takeUnretainedValue()
    guard window.attachedSheet == nil else { reply(context, nil); return }
    let panel = NSOpenPanel()
    panel.title = "导入 Whisper 多语言模型"
    panel.message = "选择 whisper.cpp 官方 ggml 模型。导入前会校验文件。"
    panel.prompt = "导入"
    panel.allowsMultipleSelection = false
    panel.canChooseDirectories = false
    if let binary = UTType(filenameExtension: "bin") { panel.allowedContentTypes = [binary] }
    panel.beginSheetModal(for: window) { response in
        if response == .OK, let url = panel.url, url.isFileURL {
            url.path.withCString { reply(context, $0) }
        } else { reply(context, nil) }
    }
}

// No redirects, cookies, persistent connections or response caching. Neither
// credentials nor audio appear in subprocess arguments or temporary files.
private final class AudioUpload: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    let done = DispatchSemaphore(value: 0)
    // Accessed on a serial delegate queue. The worker reads only after done.
    private(set) var response = Data()
    private(set) var status: Int32 = -1
    private var oversized = false

    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard !oversized, response.count + data.count <= 262144 else {
            oversized = true
            dataTask.cancel()
            return
        }
        response.append(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        if error == nil && !oversized, let code = (task.response as? HTTPURLResponse)?.statusCode {
            status = Int32(code)
        }
        done.signal()
    }
}

public typealias IsAudioCancelled = @convention(c) (UnsafeRawPointer) -> Bool

// Synchronous on the dedicated audio service worker. The task delegate never
// stores the borrowed Rust pointers. Cancellation also discards late replies.
@_cdecl("ls_send_audio")
public func lsSendAudio(_ endpoint: UnsafePointer<CChar>, _ token: UnsafePointer<CChar>,
                        _ boundary: UnsafePointer<CChar>, _ data: UnsafePointer<UInt8>, _ length: Int,
                        _ stop: UnsafeRawPointer, _ cancelled: IsAudioCancelled,
                        _ output: UnsafeMutablePointer<UInt8>, _ capacity: Int, _ count: UnsafeMutablePointer<Int>) -> Int32 {
    autoreleasepool {
        guard !Thread.isMainThread, let url = URL(string: String(cString: endpoint)), !cancelled(stop)
        else { return -2 }
        let conf = URLSessionConfiguration.ephemeral
        conf.httpCookieStorage = nil
        conf.urlCredentialStorage = nil
        conf.urlCache = nil
        conf.timeoutIntervalForRequest = 12
        conf.timeoutIntervalForResource = 18
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("multipart/form-data; boundary=" + String(cString: boundary), forHTTPHeaderField: "Content-Type")
        if token.pointee != 0 {
            request.setValue("Bearer " + String(cString: token), forHTTPHeaderField: "Authorization")
        }
        request.httpBody = Data(bytes: data, count: length)
        let transfer = AudioUpload()
        let session = URLSession(configuration: conf, delegate: transfer, delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let task = session.dataTask(with: request)
        if cancelled(stop) { return -2 }
        task.resume()
        let deadline = DispatchTime.now() + 19
        while transfer.done.wait(timeout: .now() + .milliseconds(60)) == .timedOut {
            if cancelled(stop) { return -2 }
            if DispatchTime.now() >= deadline { return -1 }
        }
        guard !cancelled(stop), transfer.response.count <= capacity else { return -2 }
        count.pointee = transfer.response.count
        transfer.response.copyBytes(to: output, count: count.pointee)
        return transfer.status
    }
}
