import AppKit
import Foundation

private final class PerimeterView: NSView {
	override func draw(_ dirtyRect: NSRect) {
		NSColor.white.setFill()
		bounds.fill()
		let pixel = 1 / (window?.backingScaleFactor ?? 1)
		NSColor.black.setFill()
		bounds.insetBy(dx: pixel, dy: pixel).fill()
	}
}

final class VisualBackgroundDelegate: NSObject, NSApplicationDelegate {
	private var window: NSWindow?

	func applicationDidFinishLaunching(_: Notification) {
		let screen = NSScreen.screens[0]
		let frame = screen.frame
		let perimeter = CommandLine.arguments.contains("--perimeter")
		let window = NSWindow(
			contentRect: frame,
			styleMask: [.borderless],
			backing: .buffered,
			defer: false
		)
		window.backgroundColor = NSColor(calibratedWhite: 0.88, alpha: 1)
		window.isOpaque = true
		window.ignoresMouseEvents = true
		window.level = .floating
		if perimeter {
			window.level = NSWindow.Level(rawValue: NSWindow.Level.screenSaver.rawValue - 1)
			window.hasShadow = false
			window.contentView = PerimeterView(frame: CGRect(origin: .zero, size: frame.size))
			window.setFrame(frame, display: true)
		}
		window.collectionBehavior = [.canJoinAllSpaces, .stationary, .ignoresCycle]
		window.orderFrontRegardless()
		self.window = window
		if perimeter {
			print(Int(frame.width), Int(frame.height), screen.backingScaleFactor)
		} else {
			print("ready")
		}
		fflush(stdout)
	}
}

let app = NSApplication.shared
let delegate = VisualBackgroundDelegate()
app.setActivationPolicy(.accessory)
app.delegate = delegate
app.run()
