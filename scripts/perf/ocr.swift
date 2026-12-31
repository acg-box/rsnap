// Run with the macOS SDK. See ocr.md for the local benchmark procedure.
import AppKit

let args = CommandLine.arguments
let numbered = args.count == 4 && args.last == "--numbered"
guard args.count == 3 || numbered, ["Vision", "Paddle"].contains(args[2]) else {
    fatalError("Run swift scripts/perf/ocr.swift target/release/rsnap Vision|Paddle [--numbered]")
}

let width = 1_200
let height = 11_520
let engine = args[2]
let verbs = ["Loaded", "Moved", "Inserted", "Restored", "Updated", "Replaced", "Copied", "Checked"]
let items = ["label", "column", "table", "button", "panel", "header"]
let places = ["window", "preview", "sidebar", "canvas", "editor"]
let lines = verbs.flatMap { verb in
    items.flatMap { item in places.map { place in "\(verb) the \(item) in the \(place)" } }
}

let context = CGContext(
    data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
    space: CGColorSpace(name: CGColorSpace.sRGB)!,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
)!
context.setFillColor(CGColor(gray: 0.08, alpha: 1))
context.fill(CGRect(x: 0, y: 0, width: width, height: height))
NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
let attributes: [NSAttributedString.Key: Any] = [
    .font: NSFont(name: "Menlo", size: 24)!, .foregroundColor: NSColor.white,
]
let numbers = lines.indices.map { String(format: "%03d", $0 + 1) }
for (index, line) in lines.enumerated() {
    let y = height - 42 - index * 48
    if numbered {
        (numbers[index] as NSString).draw(at: NSPoint(x: 36, y: y), withAttributes: attributes)
    }
    (line as NSString).draw(at: NSPoint(x: numbered ? 180 : 36, y: y), withAttributes: attributes)
}
let pixels = Data(bytes: context.data!, count: width * height * 4)

func launch(_ arguments: [String]) throws -> (Process, FileHandle, FileHandle) {
    let process = Process()
    let input = Pipe()
    let output = Pipe()
    process.executableURL = URL(fileURLWithPath: args[1])
    process.arguments = ["--recognize-text"] + arguments
    process.standardInput = input
    process.standardOutput = output
    try process.run()
    return (process, input.fileHandleForWriting, output.fileHandleForReading)
}

let start = ProcessInfo.processInfo.systemUptime
let (single, input, output) = try launch([String(width), String(height), engine.lowercased()])
try input.write(contentsOf: pixels)
try input.close()
let text = String(decoding: output.readDataToEndOfFile(), as: UTF8.self)
single.waitUntilExit()
precondition(single.terminationStatus == 0)
let seconds = ProcessInfo.processInfo.systemUptime - start
let observed = text.components(separatedBy: "\n")
let expected = numbered ? zip(numbers, lines).map { "\($0)\t\($1)" } : lines
let exact = zip(expected, observed).filter { $0 == $1 }.count
print(
    "Long image in \(seconds) s, \(exact)/\(lines.count) exact rows by index, \(observed.count) output lines"
)

let rows = 960
let sample = pixels.prefix(width * rows * 4)
let (worker, request, response) = try launch(["--stream"])
let header = Data("[\"\(engine)\",\(width),\(rows)]\n".utf8)
for index in 1...5 {
    let before = ProcessInfo.processInfo.systemUptime
    try request.write(contentsOf: header)
    try request.write(contentsOf: sample)
    let prefix = response.readData(ofLength: 4)
    precondition(prefix.count == 4)
    let size = prefix.withUnsafeBytes { UInt32(littleEndian: $0.loadUnaligned(as: UInt32.self)) }
    let result = response.readData(ofLength: Int(size))
    precondition(result.count == Int(size))
    let elapsed = (ProcessInfo.processInfo.systemUptime - before) * 1_000
    let page = try JSONSerialization.jsonObject(with: result) as! [String: Any]
    let regions = page["lines"] as! [[String: Any]]
    let count = regions.count
    print("Worker \(worker.processIdentifier), request \(index), \(count) regions, \(elapsed) ms")
}
try request.close()
worker.waitUntilExit()
precondition(worker.terminationStatus == 0)
