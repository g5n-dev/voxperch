import AppKit
import SwiftUI

// The guide only opens Settings and offers the running bundle as a drag source.
// Permission dialogs and audio capture still belong to the corresponding user action.
private enum GuideKind: Int32 {
    case system, mic, speech, calendar

    var anchor: String {
        switch self {
        case .system: return "Privacy_AudioCapture"
        case .mic: return "Privacy_Microphone"
        case .speech: return "Privacy_SpeechRecognition"
        case .calendar: return "Privacy_Calendars"
        }
    }

    var name: String {
        switch self {
        case .system: return "仅系统录音"
        case .mic: return "麦克风"
        case .speech: return "语音识别"
        case .calendar: return "日历"
        }
    }

    var instructions: String {
        switch self {
        case .system: return "向下找到「仅系统录音」，打开应用开关"
        case .mic: return "在「麦克风」中允许 VoxPerch 收音"
        case .speech: return "在「语音识别」中允许 VoxPerch 转写"
        case .calendar: return "在「日历」中允许 VoxPerch 添加事件"
        }
    }

    var hint: String {
        switch self {
        case .system: return "未列出？点该栏的「＋」，把下方应用拖进选取窗口。"
        case .mic: return "未列出应用时，选择麦克风并点击「开始字幕」。"
        case .speech: return "未列出应用时，返回主窗口点「开始字幕」。"
        case .calendar: return "只需添加事件。未列出时，先在纪要里点「加入日历」。"
        }
    }
}

// Unlike a WebView drag, this exports a real file URL. No move or delete operation,
// no caller-supplied path, and no assumption that a completed drop grants access.
private final class BundleDragView: NSView, NSDraggingSource {
    private var start: NSPoint?
    override var mouseDownCanMoveWindow: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func resetCursorRects() { addCursorRect(bounds, cursor: .openHand) }
    override func mouseDown(with event: NSEvent) { start = event.locationInWindow }
    override func mouseUp(with event: NSEvent) { start = nil }
    override func mouseDragged(with event: NSEvent) {
        guard let point = start, Bundle.main.bundleURL.pathExtension == "app" else { return }
        let now = event.locationInWindow
        guard hypot(now.x - point.x, now.y - point.y) >= 4 else { return }
        start = nil
        let item = NSDraggingItem(pasteboardWriter: Bundle.main.bundleURL as NSURL)
        let p = convert(now, from: nil)
        item.setDraggingFrame(NSRect(x: p.x - 18, y: p.y - 18, width: 36, height: 36),
                              contents: NSApp.applicationIconImage)
        beginDraggingSession(with: [item], event: event, source: self)
    }

    func draggingSession(_ session: NSDraggingSession,
                         sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        context == .outsideApplication ? .copy : []
    }
}

private struct BundleDrag: NSViewRepresentable {
    func makeNSView(context: Context) -> BundleDragView { BundleDragView() }
    func updateNSView(_ view: BundleDragView, context: Context) {}
}

private struct GuideContent: View {
    let kind: GuideKind
    let back: () -> Void
    let dismiss: () -> Void
    private let accent = Color(red: 0.44, green: 0.9, blue: 0.96)
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var lift = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Image(systemName: "arrow.up")
                    .font(.system(size: 23, weight: .bold)).foregroundStyle(accent)
                    .frame(width: 30).offset(y: lift ? -3 : 1)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(kind.instructions).font(.system(size: 14, weight: .semibold))
                    Text(kind.hint).font(.system(size: 12)).foregroundStyle(.white.opacity(0.76))
                }
                Spacer(minLength: 0)
                Button(action: dismiss) {
                    Image(systemName: "xmark").font(.system(size: 11, weight: .semibold))
                        .frame(width: 24, height: 24).contentShape(Circle())
                }.help("关闭引导").accessibilityLabel("关闭引导")
            }
            HStack(spacing: 10) {
                Button(action: back) {
                    Image(systemName: "chevron.left").font(.system(size: 14, weight: .semibold))
                        .frame(width: 30, height: 30).background(.white.opacity(0.1), in: Circle())
                }.help("返回实时字幕").accessibilityLabel("返回实时字幕")
                HStack(spacing: 9) {
                    Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 30, height: 30)
                    Text("VoxPerch").font(.system(size: 14, weight: .medium))
                    Spacer()
                    if kind == .system && Bundle.main.bundleURL.pathExtension == "app" {
                        Text("拖动应用").font(.system(size: 12))
                        Image(systemName: "circle.grid.3x2.fill").font(.system(size: 12))
                    } else {
                        Text(kind.name).font(.system(size: 12))
                    }
                }
                .foregroundStyle(.white.opacity(0.93)).padding(.horizontal, 10).frame(height: 42)
                .background(.white.opacity(0.055), in: RoundedRectangle(cornerRadius: 9))
                .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(.white.opacity(0.12)))
                .overlay {
                    if kind == .system && Bundle.main.bundleURL.pathExtension == "app" {
                        BundleDrag().help("若「仅系统录音」提供加号，可将应用拖到弹出的文件选择窗口")
                    }
                }
            }
        }
        .padding(.horizontal, 15).padding(.vertical, 13)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .foregroundStyle(.white).buttonStyle(.plain)
        .background(Color(red: 0.09, green: 0.14, blue: 0.185).opacity(0.70))
        .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(.white.opacity(0.24)))
        .onAppear {
            if !reduceMotion {
                withAnimation(.easeInOut(duration: 0.42).repeatCount(4, autoreverses: true)) { lift = true }
            }
        }
    }
}

@MainActor
private final class GuidePanel: NSPanel {
    static var current: GuidePanel?
    private weak var sourceWindow: NSWindow?
    private var follow: Timer?
    private var activated = false
    private var manuallyMoved = false
    private var attempts = 0
    private let size = NSSize(width: 444, height: 120)
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }

    init(kind: GuideKind, parent: NSWindow) {
        super.init(contentRect: NSRect(origin: .zero, size: size),
                   styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        sourceWindow = parent
        title = "VoxPerch · " + kind.name
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = true
        hidesOnDeactivate = false
        isMovableByWindowBackground = true
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        let glass = NSVisualEffectView(frame: NSRect(origin: .zero, size: size))
        glass.appearance = NSAppearance(named: .darkAqua)
        glass.material = .hudWindow
        glass.blendingMode = .behindWindow
        glass.state = .active
        glass.wantsLayer = true
        glass.layer?.cornerRadius = 16
        glass.layer?.masksToBounds = true
        let view = NSHostingView(rootView: GuideContent(
            kind: kind, back: { [weak self] in self?.finish(returning: true) },
            dismiss: { [weak self] in self?.finish() }
        ))
        view.frame = glass.bounds
        view.autoresizingMask = [.width, .height]
        glass.addSubview(view)
        contentView = glass
        NotificationCenter.default.addObserver(self, selector: #selector(didDrag),
            name: NSWindow.willMoveNotification, object: self)
    }

    @objc private func didDrag() { manuallyMoved = true }

    func finish(returning: Bool = false) {
        follow?.invalidate()
        follow = nil
        orderOut(nil)
        if Self.current === self { Self.current = nil }
        if returning {
            NSApp.activate(ignoringOtherApps: true)
            sourceWindow?.makeKeyAndOrderFront(nil)
        }
    }

    // Only while the guide is open, use public window geometry (no screen images,
    // window titles or Accessibility access). Never interfere with Settings controls.
    private func settingsBounds(_ pid: pid_t) -> CGRect? {
        guard let primary = NSScreen.screens.first,
              let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                                     kCGNullWindowID) as? [[String: Any]] else { return nil }
        for entry in list {
            guard entry[kCGWindowOwnerPID as String] as? pid_t == pid,
                  entry[kCGWindowLayer as String] as? Int == 0,
                  let info = entry[kCGWindowBounds as String] as? NSDictionary,
                  var rect = CGRect(dictionaryRepresentation: info), rect.width > 550,
                  rect.height > 320 else { continue }
            rect.origin.y = primary.frame.maxY - rect.maxY
            return rect
        }
        return nil
    }

    private func position(near rect: NSRect?) {
        let screens = NSScreen.screens
        let target = rect.flatMap { box in screens.first { $0.frame.contains(CGPoint(x: box.midX, y: box.midY)) } }
        guard let area = (target ?? NSScreen.main)?.visibleFrame.insetBy(dx: 10, dy: 10) else { return }
        let anchor = rect ?? area
        var x = min(area.maxX - size.width, max(area.minX, anchor.maxX - size.width - 12))
        var y = min(area.maxY - size.height, max(area.minY, anchor.minY - size.height - 8))
        // Keep the bottom controls (especially the add button) reachable on short displays.
        if rect != nil && y + size.height > anchor.minY {
            if area.maxX - anchor.maxX >= size.width + 8 {
                x = anchor.maxX + 8
            } else if anchor.minX - area.minX >= size.width + 8 {
                x = anchor.minX - size.width - 8
            } else {
                y = min(area.maxY - size.height, max(area.minY, anchor.minY + 92))
            }
        }
        let next = CGPoint(x: x.rounded(), y: y.rounded())
        if frame.origin != next { setFrameOrigin(next) }
    }

    @objc private func updateAnchor() {
        guard let front = NSWorkspace.shared.frontmostApplication,
              front.bundleIdentifier == "com.apple.systempreferences" else {
            attempts += 1
            if activated || attempts >= 12 { finish() }
            return
        }
        activated = true
        let rect = settingsBounds(front.processIdentifier)
        if rect == nil {
            attempts += 1
            if attempts >= 6 { finish(); return }
        } else { attempts = 0 }
        if !manuallyMoved { position(near: rect) }
        if !isVisible { orderFrontRegardless() }
    }

    func present() {
        Self.current?.finish()
        Self.current = self
        let timer = Timer(timeInterval: 0.40, target: self, selector: #selector(updateAnchor),
                          userInfo: nil, repeats: true)
        timer.tolerance = 0.08
        follow = timer
        RunLoop.main.add(timer, forMode: .common)
        updateAnchor()
    }
}

@MainActor
@_cdecl("ls_open_permission_guide")
public func lsOpenPermissionGuide(_ parent: UnsafeMutableRawPointer, _ raw: Int32) -> Int32 {
    guard let kind = GuideKind(rawValue: raw) else { return 0 }
    let prefix = "x-apple.systempreferences:com.apple.preference.security"
    guard let url = URL(string: prefix + "?" + kind.anchor), NSWorkspace.shared.open(url) else { return 0 }
    GuidePanel(kind: kind, parent: Unmanaged<NSWindow>.fromOpaque(parent).takeUnretainedValue()).present()
    return 1
}
