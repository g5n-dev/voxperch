import AppKit
import QuartzCore
import WebKit

public typealias LsCaptionCallback = @convention(c) (UnsafeMutableRawPointer?, Int32) -> Void

// Called from AppHandle::run_on_main_thread with two borrowed NSWindow pointers.
// Window references live through the animation. The callback consumes context once.
@MainActor
@_cdecl("ls_caption_transition")
public func lsCaptionTransition(
    _ main: UnsafeMutableRawPointer, _ floating: UnsafeMutableRawPointer, _ collapse: Int32,
    _ x: Double, _ y: Double, _ width: Double, _ height: Double,
    _ context: UnsafeMutableRawPointer?, _ callback: LsCaptionCallback
) {
    guard main != floating, collapse == 0 || collapse == 1 else { callback(context, -1); return }
    guard CaptionFlight.active == nil else { callback(context, -2); return }
    let flight = CaptionFlight(
        main: Unmanaged<NSWindow>.fromOpaque(main).takeUnretainedValue(),
        floating: Unmanaged<NSWindow>.fromOpaque(floating).takeUnretainedValue(),
        collapse: collapse == 1, source: CGRect(x: x, y: y, width: width, height: height),
        reply: { callback(context, $0) }
    )
    CaptionFlight.active = flight
    flight.start()
}

private final class CaptionPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

@MainActor
private final class CaptionFlight {
    static var active: CaptionFlight?
    private let main: NSWindow
    private let floating: NSWindow
    private let collapse: Bool
    private let source: CGRect
    private let reply: (Int32) -> Void
    private let mainAlpha: CGFloat
    private let floatAlpha: CGFloat
    private var panel: CaptionPanel?
    private let styleID = "ls-flight-" + UUID().uuidString
    private var masked: WKWebView?

    init(main: NSWindow, floating: NSWindow, collapse: Bool, source: CGRect,
         reply: @escaping (Int32) -> Void) {
        self.main = main
        self.floating = floating
        self.collapse = collapse
        self.source = source
        self.reply = reply
        self.mainAlpha = main.alphaValue
        self.floatAlpha = floating.alphaValue
    }

    private func webView(_ view: NSView?) -> WKWebView? {
        guard let view else { return nil }
        if let web = view as? WKWebView { return web }
        for child in view.subviews {
            if let web = webView(child) { return web }
        }
        return nil
    }

    func start() {
        guard !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion,
              !main.styleMask.contains(.fullScreen), !main.isMiniaturized,
              let page = webView(main.contentView), let overlay = webView(floating.contentView)
        else { finish(1); return }

        // Wake an occluded WebKit process without a flash, focus change, or resize.
        for window in [main, floating] where !window.isVisible {
            window.alphaValue = 0
            window.orderFront(nil)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in self?.finish(2) }
        Task { @MainActor in
            do { try await prepare(page: page, overlay: overlay) }
            catch { finish(3) }
        }
    }

    private func finish(_ code: Int32) {
        guard Self.active === self else { return }
        if let masked { masked.evaluateJavaScript(unmask, completionHandler: nil) }
        let hide = collapse ? main : floating
        hide.orderOut(nil)
        main.alphaValue = mainAlpha
        floating.alphaValue = floatAlpha
        if collapse {
            floating.orderFront(nil)
        } else {
            if main.isMiniaturized { main.deminiaturize(nil) }
            main.makeKeyAndOrderFront(nil)
        }
        panel?.orderOut(nil)
        panel = nil
        Self.active = nil
        reply(code)
    }

    private enum Failure: Error { case unavailable }
    private var unmask: String { "document.getElementById('\(styleID)')?.remove();true" }

    // Convert from CSS viewport coordinates (top left) to global AppKit points
    // (bottom left), respecting WebView offsets, page zoom and display origins.
    private func viewRect(_ css: CGRect, _ view: WKWebView) -> CGRect {
        let z = view.pageZoom
        let y = view.isFlipped ? css.minY * z : view.bounds.height - css.maxY * z
        return CGRect(x: css.minX * z, y: y, width: css.width * z, height: css.height * z)
    }

    private func screenRect(_ view: WKWebView, _ rect: CGRect) throws -> CGRect {
        guard let window = view.window else { throw Failure.unavailable }
        return window.convertToScreen(view.convert(rect, to: nil))
    }

    private func snapshot(_ view: WKWebView, _ rect: CGRect) async throws -> CGImage {
        guard Self.active === self, !rect.isEmpty else { throw Failure.unavailable }
        let config = WKSnapshotConfiguration()
        config.rect = rect
        config.afterScreenUpdates = true
        let image = try await view.takeSnapshot(configuration: config)
        guard Self.active === self,
              let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil)
        else { throw Failure.unavailable }
        return cg
    }

    private func prepare(page: WKWebView, overlay: WKWebView) async throws {
        // Only the app's own WebViews are read. Crop away the hover controls;
        // finish the CSS entry fade before taking the transparent caption image.
        let measure = """
        (() => {
          const el = document.querySelector('.caption');
          if (!el) return [];
          for (const a of el.getAnimations()) if (a.playState === 'running') a.finish();
          const b = el.getBoundingClientRect();
          return [b.left, b.top, b.width, b.height];
        })()
        """
        guard let box = try await overlay.evaluateJavaScript(measure) as? [NSNumber], box.count == 4,
              page.window === main, overlay.window === floating else { throw Failure.unavailable }
        let css = CGRect(x: box[0].doubleValue, y: box[1].doubleValue,
                         width: box[2].doubleValue, height: box[3].doubleValue)
        let crop = viewRect(css, overlay).insetBy(dx: -10, dy: -5).integral.intersection(overlay.bounds)
        let card = try screenRect(page, page.bounds)
        let target = try screenRect(overlay, crop)
        let valid = [source.origin.x, source.origin.y, source.width, source.height].allSatisfy(\.isFinite)
        let local = valid ? viewRect(source, page).intersection(page.bounds) : .zero
        let anchor = local.isEmpty ? card : try screenRect(page, local)
        let area = card.union(target).insetBy(dx: -46, dy: -46).integral
        guard !css.isEmpty, !crop.isEmpty, !card.isEmpty, area.width * area.height < 20_000_000
        else { throw Failure.unavailable }

        let cue = try await snapshot(overlay, crop)
        let original = try await snapshot(page, page.bounds)
        // Place the intact snapshot over the real page before hiding its text.
        // The separate flying layer is never clipped to this card's bounds.
        let panel = CaptionPanel(contentRect: area, styleMask: [.borderless, .nonactivatingPanel],
                                 backing: .buffered, defer: false)
        self.panel = panel
        panel.animationBehavior = .none
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        panel.hidesOnDeactivate = false
        panel.ignoresMouseEvents = true
        panel.level = max(floating.level, main.level)
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        let canvas = NSView(frame: CGRect(origin: .zero, size: area.size))
        let root = CALayer()
        canvas.layer = root
        canvas.wantsLayer = true
        panel.contentView = canvas
        let screen = panel.frame.origin
        func center(_ rect: CGRect) -> CGPoint {
            CGPoint(x: rect.midX - screen.x, y: rect.midY - screen.y)
        }

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let frame = CALayer()
        frame.bounds = CGRect(origin: .zero, size: card.size)
        frame.position = center(card)
        frame.opacity = collapse ? 1 : 0
        frame.shadowColor = NSColor.black.cgColor
        frame.shadowRadius = 16
        frame.shadowOpacity = 0.22
        frame.shadowOffset = CGSize(width: 0, height: -6)
        frame.shadowPath = CGPath(roundedRect: frame.bounds, cornerWidth: 18, cornerHeight: 18, transform: nil)
        root.addSublayer(frame)
        let background = CALayer()
        background.frame = frame.bounds
        background.cornerRadius = 18
        background.cornerCurve = .continuous
        background.masksToBounds = true
        frame.addSublayer(background)
        let intact = CALayer()
        intact.frame = background.bounds
        intact.contents = original
        background.addSublayer(intact)
        let text = CALayer()
        text.contents = cue
        text.bounds = CGRect(origin: .zero, size: target.size)
        text.position = center(target)
        text.opacity = collapse ? 0 : 1
        root.addSublayer(text)
        CATransaction.commit()
        if collapse {
            panel.orderFrontRegardless()
            main.alphaValue = 0
        }

        // A temporary stylesheet survives Vue replacing .current during capture.
        // Its token and backup timer also cover a delayed WebKit process.
        masked = page
        let mask = """
        (() => {
          const s = document.createElement('style');
          s.id = '\(styleID)';
          s.textContent = '.current {visibility:hidden !important}';
          document.head.append(s);
          setTimeout(() => s.remove(), 2200);
          return true;
        })()
        """
        _ = try await page.evaluateJavaScript(mask)
        let empty = try await snapshot(page, page.bounds)
        _ = try await page.evaluateJavaScript(unmask)
        masked = nil
        guard Self.active === self else { return }
        if !collapse { panel.orderFrontRegardless() }
        floating.alphaValue = 0
        let start = center(anchor)
        let end = center(target)
        let factor = local.isEmpty ? 0.85 : min(1.16, max(0.64, anchor.height / target.height))
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        CATransaction.setCompletionBlock { [weak self] in
            DispatchQueue.main.async { self?.finish(0) }
        }
        background.contents = empty
        // First peel the text out. Keep the frame readable until the caption has
        // crossed its edge, then contract the frame toward the destination.
        let origin = center(card)
        func along(_ a: CGPoint, _ t: CGFloat) -> CGPoint {
            CGPoint(x: a.x + (end.x - a.x) * t, y: a.y + (end.y - a.y) * t)
        }
        animate(intact, "opacity", [0, 0.14, 1], [1, 0, 0])
        animate(text, "opacity", [0, 0.12, 1], [0, 1, 1])
        animate(text, "position", [0, 0.18, 0.63, 0.86, 1],
                [start, along(start, 0.10), along(start, 0.87), along(start, 0.99), end].map(NSValue.init(point:)))
        animate(text, "transform.scale", [0, 0.22, 0.73, 1], [factor, 1.045, 1.008, 1])
        animate(frame, "position", [0, 0.18, 0.50, 0.82, 1],
                [origin, origin, along(origin, 0.08), along(origin, 0.52), along(origin, 0.83)].map(NSValue.init(point:)))
        animate(frame, "transform.scale", [0, 0.18, 0.5, 0.82, 1], [1, 0.988, 0.81, 0.32, 0.08])
        animate(frame, "opacity", [0, 0.45, 0.76, 0.94, 1], [1, 1, 0.57, 0, 0])
        CATransaction.commit()
    }

    // Mirror both values and timing when restoring the main window.
    private func animate(_ layer: CALayer, _ key: String, _ times: [Double], _ values: [Any]) {
        let motion = CAKeyframeAnimation(keyPath: key)
        motion.duration = 0.56
        motion.values = collapse ? values : Array(values.reversed())
        let keys = collapse ? times : times.reversed().map { 1 - $0 }
        motion.keyTimes = keys.map(NSNumber.init(value:))
        // Cubic interpolation can overshoot 0…1 around opacity plateaus.
        motion.calculationMode = key == "opacity" ? .linear : .cubic
        layer.setValue(motion.values?.last, forKeyPath: key)
        layer.add(motion, forKey: key)
    }
}
