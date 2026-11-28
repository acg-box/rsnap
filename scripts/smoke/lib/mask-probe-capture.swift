import AppKit
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation
import ScreenCaptureKit

func readInt(_ key: String, default value: Int) -> Int {
	if let raw = ProcessInfo.processInfo.environment[key], let parsed = Int(raw) {
		return parsed
	}
	return value
}

func readRequiredString(_ key: String) -> String {
	guard let value = ProcessInfo.processInfo.environment[key], !value.isEmpty else {
		fputs("missing env \(key)\n", stderr)
		exit(2)
	}
	return value
}

func readOptionalString(_ key: String) -> String? {
	guard let value = ProcessInfo.processInfo.environment[key], !value.isEmpty else {
		return nil
	}
	return value
}

func readRequiredPoint(_ key: String) -> CGPoint {
	let raw = readRequiredString(key)
	let parts = raw.split(separator: ",")
	guard parts.count == 2, let x = Double(parts[0]), let y = Double(parts[1]) else {
		fputs("invalid point env for \(key): \(raw)\n", stderr)
		exit(2)
	}
	return CGPoint(x: x, y: y)
}

@available(macOS 12.3, *)
final class MaskProbeCapture: NSObject, SCStreamOutput {
	private struct Sample {
		let phase: String
		let uptime: TimeInterval
		let luminance: Double
	}

	private let outputPath: String
	private let phasePath: String
	private let readyPath: String?
	private let lock = NSLock()
	private var samples: [Sample] = []
	private var wroteReady = false
	private var lastLuminance: Double?

	init(outputPath: String, phasePath: String, readyPath: String?) {
		self.outputPath = outputPath
		self.phasePath = phasePath
		self.readyPath = readyPath
	}

	func stream(
		_ stream: SCStream,
		didOutputSampleBuffer sampleBuffer: CMSampleBuffer,
		of type: SCStreamOutputType
	) {
		guard type == .screen, sampleBuffer.isValid else { return }
		let attachments =
			CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false)
			as? [[SCStreamFrameInfo: Any]]
		let status = (attachments?.first?[.status] as? Int).flatMap(SCFrameStatus.init(rawValue:))
		if status == .complete || status == .started {
			lastLuminance = CMSampleBufferGetImageBuffer(sampleBuffer).flatMap(sampleLuminance)
		} else if status != .idle {
			lastLuminance = nil
		}
		guard let luminance = lastLuminance else { return }
		let phase = currentPhase()
		let now = ProcessInfo.processInfo.systemUptime
		lock.lock()
		defer { lock.unlock() }
		samples.append(
			Sample(
				phase: phase,
				uptime: now,
				luminance: luminance
			)
		)
		writeReadyIfNeeded()
	}

	func writeSamples() {
		lock.lock()
		let samples = self.samples
		lock.unlock()

		var output = "phase,uptime,luminance\n"
		for sample in samples {
			output +=
				"\(sample.phase),\(String(format: "%.6f", sample.uptime)),\(String(format: "%.6f", sample.luminance))\n"
		}
		do {
			try output.write(toFile: outputPath, atomically: true, encoding: .utf8)
		} catch {
			fputs("failed to write mask probe samples: \(error)\n", stderr)
			exit(1)
		}
	}

	func hasRequiredSamples(minDraggingSamples: Int, minReleasedSamples: Int) -> Bool {
		lock.lock()
		let samples = self.samples
		lock.unlock()

		var draggingSamples = 0
		var releasedSamples = 0
		for sample in samples {
			switch sample.phase {
			case "dragging", "holding":
				draggingSamples += 1
			case "released":
				releasedSamples += 1
			default:
				continue
			}
		}
		return draggingSamples >= minDraggingSamples
			&& releasedSamples >= minReleasedSamples
	}

	func currentPhase() -> String {
		guard
			let phase = try? String(contentsOfFile: phasePath, encoding: .utf8)
				.trimmingCharacters(in: .whitespacesAndNewlines),
			!phase.isEmpty
		else {
			return "pre"
		}
		return phase
	}

	private func writeReadyIfNeeded() {
		guard wroteReady == false, let readyPath else {
			return
		}
		wroteReady = true
		do {
			try "ready\n".write(toFile: readyPath, atomically: true, encoding: .utf8)
		} catch {
			fputs("failed to write mask probe ready marker: \(error)\n", stderr)
		}
	}

	private func sampleLuminance(_ pixelBuffer: CVPixelBuffer) -> Double? {
		CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly)
		defer {
			CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly)
		}
		guard let baseAddress = CVPixelBufferGetBaseAddress(pixelBuffer) else {
			return nil
		}
		let width = CVPixelBufferGetWidth(pixelBuffer)
		let height = CVPixelBufferGetHeight(pixelBuffer)
		let bytesPerRow = CVPixelBufferGetBytesPerRow(pixelBuffer)
		let pointer = baseAddress.assumingMemoryBound(to: UInt8.self)
		var total = 0.0
		var count = 0
		for y in 0..<height {
			for x in 0..<width {
				let index = y * bytesPerRow + x * 4
				let blue = Double(pointer[index]) / 255.0
				let green = Double(pointer[index + 1]) / 255.0
				let red = Double(pointer[index + 2]) / 255.0
				total += 0.212_6 * red + 0.715_2 * green + 0.072_2 * blue
				count += 1
			}
		}
		return count > 0 ? total / Double(count) : nil
	}
}

@available(macOS 14, *)
func runMaskProbe() async throws {
	let outputPath = readRequiredString("MASK_PROBE_OUTPUT")
	let phasePath = readRequiredString("MASK_PROBE_PHASE_PATH")
	let readyPath = readOptionalString("MASK_PROBE_READY_PATH")
	let screenshotPath = readOptionalString("MASK_PROBE_SCREENSHOT_PATH")
	let releasedScreenshotPath = readOptionalString("MASK_PROBE_RELEASED_SCREENSHOT_PATH")
	let screenshotDelayMs = readInt("MASK_PROBE_SCREENSHOT_DELAY_MS", default: 120)
	let point = readRequiredPoint("MASK_PROBE_POINT")
	let durationMs = readInt("MASK_PROBE_DURATION_MS", default: 1_400)
	let rateHz = readInt("MASK_PROBE_RATE_HZ", default: 60)
	let minPhaseSamples = readInt("MASK_PROBE_MIN_PHASE_SAMPLES", default: 3)
	let pollMs = readInt("MASK_PROBE_POLL_MS", default: 20)
	let stopCapture = readInt("MASK_PROBE_STOP_CAPTURE", default: 0) == 1

	let content = try await SCShareableContent.current
	guard
		let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() })
			?? content.displays.first
	else {
		fputs("missing shareable display for mask probe\n", stderr)
		exit(1)
	}

	let configuration = SCStreamConfiguration()
	// Monitor the same five-by-five display-point patch at the requested sample rate.
	let offset = CGPoint(x: point.x - display.frame.minX, y: point.y - display.frame.minY)
	configuration.sourceRect = CGRect(
		x: offset.x.rounded() - 2, y: offset.y.rounded() - 2,
		width: 5, height: 5
	).intersection(CGRect(origin: .zero, size: display.frame.size))
	configuration.width = Int(configuration.sourceRect.width)
	configuration.height = Int(configuration.sourceRect.height)
	configuration.pixelFormat = kCVPixelFormatType_32BGRA
	configuration.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(max(1, rateHz)))
	configuration.queueDepth = 4

	let filter = SCContentFilter(display: display, excludingWindows: [])
	let capture = MaskProbeCapture(
		outputPath: outputPath, phasePath: phasePath, readyPath: readyPath)
	let fullDisplay = SCStreamConfiguration()
	fullDisplay.width = display.width
	fullDisplay.height = display.height
	let paths = ["holding": screenshotPath, "released": releasedScreenshotPath].compactMapValues {
		$0
	}
	var images: [String: CGImage] = [:]
	var previousPhase = ""
	var phaseStarted = 0.0
	let stream = SCStream(filter: filter, configuration: configuration, delegate: nil)
	try stream.addStreamOutput(
		capture,
		type: .screen,
		sampleHandlerQueue: DispatchQueue(label: "ink.hack.rsnap.mask-probe", qos: .userInteractive)
	)
	try await stream.startCapture()
	let started = ProcessInfo.processInfo.systemUptime
	while (ProcessInfo.processInfo.systemUptime - started) * 1_000 < Double(max(1, durationMs)) {
		let phase = capture.currentPhase()
		let now = ProcessInfo.processInfo.systemUptime
		if phase != previousPhase {
			previousPhase = phase
			phaseStarted = now
		}
		if paths[phase] != nil, images[phase] == nil,
			(now - phaseStarted) * 1_000 >= Double(screenshotDelayMs)
		{
			let image = try await SCScreenshotManager.captureImage(
				contentFilter: filter, configuration: fullDisplay)
			guard capture.currentPhase() == phase else {
				throw NSError(
					domain: "MaskProbe", code: 1,
					userInfo: [
						NSLocalizedDescriptionKey: "Phase changed during the \(phase) screenshot"
					])
			}
			images[phase] = image
		}
		if images.count == paths.count,
			capture.hasRequiredSamples(
				minDraggingSamples: minPhaseSamples,
				minReleasedSamples: minPhaseSamples
			)
		{
			break
		}
		try await Task.sleep(nanoseconds: UInt64(max(1, pollMs)) * 1_000_000)
	}
	if stopCapture {
		try await stream.stopCapture()
	}
	capture.writeSamples()
	guard
		capture.hasRequiredSamples(
			minDraggingSamples: minPhaseSamples, minReleasedSamples: minPhaseSamples)
	else {
		throw NSError(
			domain: "MaskProbe", code: 3,
			userInfo: [NSLocalizedDescriptionKey: "Insufficient drag or release samples"])
	}
	for (phase, path) in paths {
		guard let image = images[phase],
			let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
		else {
			throw NSError(
				domain: "MaskProbe", code: 2,
				userInfo: [NSLocalizedDescriptionKey: "Missing \(phase) screenshot"])
		}
		try png.write(to: URL(fileURLWithPath: path), options: .atomic)
	}
}

if #available(macOS 14, *) {
	let semaphore = DispatchSemaphore(value: 0)
	Task {
		do {
			try await runMaskProbe()
		} catch {
			fputs("mask probe failed: \(error)\n", stderr)
			exit(1)
		}
		semaphore.signal()
	}
	semaphore.wait()
} else {
	fputs("mask probe requires macOS 14 or newer\n", stderr)
	exit(1)
}
