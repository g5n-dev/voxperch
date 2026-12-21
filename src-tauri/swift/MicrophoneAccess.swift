import AVFoundation
import Foundation

// Keep the public status codes aligned with CalendarBridge. Only an explicit
// request can return timedOut, which is not an authorization state.
private enum MicrophoneAccess: Int32 {
    case authorized = 0, undecided = 1, denied = 2, restricted = 3, unavailable = 4
    case timedOut = 5

    static var current: Self {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: return .authorized
        case .notDetermined: return .undecided
        case .denied: return .denied
        case .restricted: return .restricted
        @unknown default: return .unavailable
        }
    }
}

// Reading status never creates an audio input or shows a prompt.
@_cdecl("ls_mic_status")
public func lsMicStatus() -> Int32 {
    MicrophoneAccess.current.rawValue
}

// Invoked on a Rust worker only for an explicit microphone capture. The
// completion owns only a semaphore, so a late answer cannot start capture.
@_cdecl("ls_mic_request")
public func lsMicRequest() -> Int32 {
    let status = MicrophoneAccess.current
    guard status == .undecided else { return status.rawValue }
    guard !Thread.isMainThread else { return MicrophoneAccess.unavailable.rawValue }

    let answered = DispatchSemaphore(value: 0)
    AVCaptureDevice.requestAccess(for: .audio) { _ in answered.signal() }
    guard answered.wait(timeout: .now() + .seconds(45)) == .success else {
        return MicrophoneAccess.timedOut.rawValue
    }
    return MicrophoneAccess.current.rawValue
}
