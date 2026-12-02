import AppKit
import CoreVideo
import RsnapHostBridge

// Compile this fixture with the tagged host. Mount it in the same background window as Rust.
@MainActor @objc(RsnapLegacyBenchmark)
final class LegacyBenchmark: NSObject {
    static var view: CaptureHostView?
    static var pixels: CVPixelBuffer?
    static var pointer = CGPoint.zero
    static var hiddenViews: [NSView] = []

    @objc(mount:buffer:) static func mount(_ parent: NSView, buffer: CVPixelBuffer) {
        precondition(view == nil && parent.window?.isKeyWindow == false)
        hiddenViews = parent.subviews.filter { !$0.isHidden && !($0 is NSImageView) }
        hiddenViews.forEach { $0.isHidden = true }
        let host = CaptureHostView(frame: parent.bounds)
        parent.addSubview(host)
        view = host
        pixels = buffer
        host.liveRenderer.addTrackingMarks()
    }

    @objc(expanded:) static func expanded(_ enabled: Bool) {
        guard let view else { return }
        var scene = view.scene
        scene.mode = .live
        scene.loupeVisible = enabled
        scene.pointer = view.window!.convertPoint(toScreen: CGPoint(x: 15.5, y: view.bounds.height - 50.5))
        pointer = scene.pointer!
        view.update(scene: scene, chrome: CaptureChromeState(), settings: NativeHostSettings.defaults)
    }

    @objc(moveX:y:buffer:) static func move(x: Double, y: Double, buffer: CVPixelBuffer?) {
        guard let view else { return }
        if let buffer { pixels = buffer }
        pointer = view.window!.convertPoint(toScreen: CGPoint(x: x, y: view.bounds.height - y))
        view.updateLivePointerPreview(to: pointer, rendersImmediately: true)
    }

    static func sample(_ wantsLoupe: Bool, side: Int) -> LiveChromeSample? {
        guard let pixels, let view, let window = view.window else { return nil }
        let local = window.convertPoint(fromScreen: pointer)
        guard let screen = window.screen else { return nil }
        let frame = CGRect(origin: .zero, size: screen.frame.size)
        let point = CGPoint(x: local.x, y: frame.height - (view.bounds.height - local.y))
        return LiveChromeSample(
            rgbSample: PixelBufferBridge.rgbSample(from: pixels, point: point, displayFrame: frame),
            rgbCapturedAtUptime: ProcessInfo.processInfo.systemUptime,
            loupePatch: wantsLoupe ? PixelBufferBridge.loupePatch(from: pixels, point: point, displayFrame: frame, sidePixels: side) : nil
        )
    }

    @objc static func unmount() {
        view?.liveRenderer.stop()
        view?.removeFromSuperview()
        view = nil
        pixels = nil
        hiddenViews.forEach { $0.isHidden = false }
        hiddenViews.removeAll()
    }
}
