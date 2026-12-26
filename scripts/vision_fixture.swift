// Real-window visual fixture with three modes:
//   standard — a normal AppKit button (accessibility path)
//   canvas   — custom-drawn text with no accessibility controls (OCR path)
//   dynamic  — custom-drawn target that can move, be occluded by a second
//              window, or have its whole window shifted (OCR re-location path)
//
// Control file: /tmp/wali-vision-fixture.control   "<seq> <command>"
// State file:   /tmp/wali-vision-fixture.state     key=value lines
//
// Commands: move right | move left | occlude on | occlude off | window move |
//           window reset | reset | quit

import AppKit

let controlPath = "/tmp/wali-vision-fixture.control"
let statePath = "/tmp/wali-vision-fixture.state"
let mode = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "standard"

func topLeftRect(_ rect: NSRect) -> NSRect {
    let height = NSScreen.screens[0].frame.height
    return NSRect(x: rect.origin.x, y: height - rect.origin.y - rect.height, width: rect.width, height: rect.height)
}

func drawLabel(_ text: String, in rect: NSRect, size: CGFloat) {
    let paragraph = NSMutableParagraphStyle()
    paragraph.alignment = .center
    let attrs: [NSAttributedString.Key: Any] = [
        .font: NSFont.boldSystemFont(ofSize: size),
        .foregroundColor: NSColor.black,
        .paragraphStyle: paragraph,
    ]
    let str = NSAttributedString(string: text, attributes: attrs)
    let bounds = str.boundingRect(with: NSSize(width: rect.width, height: 80), options: [.usesLineFragmentOrigin])
    let drawRect = NSRect(x: rect.minX, y: rect.midY - bounds.height / 2, width: rect.width, height: bounds.height)
    str.draw(in: drawRect)
}

final class CanvasView: NSView {
    var hitRect = NSRect(x: 160, y: 130, width: 240, height: 76)
    var text = "画布目标"
    var onHit: (() -> Void)?
    var onMiss: (() -> Void)?
    override var isFlipped: Bool { false }
    override func isAccessibilityElement() -> Bool { false }
    override func accessibilityRole() -> NSAccessibility.Role? { nil }
    override func draw(_ dirtyRect: NSRect) {
        NSColor.white.setFill()
        bounds.fill()
        NSColor(calibratedRed: 0.82, green: 0.9, blue: 1.0, alpha: 1).setFill()
        NSBezierPath(roundedRect: hitRect, xRadius: 12, yRadius: 12).fill()
        drawLabel(text, in: hitRect, size: 30)
    }
    override func mouseDown(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        if hitRect.contains(point) {
            onHit?()
        } else {
            onMiss?()
        }
    }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

final class Controller: NSObject, NSApplicationDelegate {
    var window: NSWindow!
    var content: CanvasView!
    var occluder: NSWindow?
    var hits = 0
    var misses = 0
    var occluded = false
    var windowOffset = NSPoint(x: 0, y: 0)
    var lastSeq = -1
    var windowTitle = "WALI 视觉夹具"

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        windowTitle = "WALI 视觉夹具 \(mode)"
        let frame = NSRect(x: 260, y: 180, width: 560, height: 340)
        window = NSWindow(contentRect: frame, styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
        window.title = windowTitle
        window.isReleasedWhenClosed = false
        let view = CanvasView(frame: NSRect(x: 0, y: 0, width: 560, height: 340))
        if mode == "standard" {
            let button = NSButton(title: "确认视觉目标", target: self, action: #selector(buttonClicked))
            button.frame = NSRect(x: 160, y: 140, width: 240, height: 56)
            button.bezelStyle = .rounded
            button.font = NSFont.systemFont(ofSize: 24)
            view.addSubview(button)
        } else if mode == "canvas" {
            view.text = "画布目标"
            view.onHit = { [weak self] in self?.hits += 1; self?.writeState() }
            view.onMiss = { [weak self] in self?.misses += 1; self?.writeState() }
        } else {
            view.text = "移动目标"
            view.onHit = { [weak self] in self?.hits += 1; self?.writeState() }
            view.onMiss = { [weak self] in self?.misses += 1; self?.writeState() }
        }
        content = view
        window.contentView = view
        window.setFrameOrigin(NSPoint(x: 260, y: 180))
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        NSRunningApplication.current.activate(options: [.activateAllWindows, .activateIgnoringOtherApps])
        writeState()
        Timer.scheduledTimer(withTimeInterval: 0.04, repeats: true) { [weak self] _ in self?.poll() }
        Timer.scheduledTimer(withTimeInterval: 0.25, repeats: false) { [weak self] _ in
            NSRunningApplication.current.activate(options: [.activateAllWindows, .activateIgnoringOtherApps])
            self?.window.makeKeyAndOrderFront(nil)
        }
    }

    @objc func buttonClicked() {
        hits += 1
        writeState()
    }

    func mainWindowFrameTopLeft() -> NSRect {
        topLeftRect(window.frame)
    }

    func targetScreenRect() -> NSRect {
        let inWindow = content.convert(content.hitRect, to: nil)
        let onScreen = window.convertToScreen(inWindow)
        return topLeftRect(onScreen)
    }

    func poll() {
        guard let text = try? String(contentsOfFile: controlPath, encoding: .utf8) else { return }
        let parts = text.trimmingCharacters(in: .whitespacesAndNewlines)
            .split(separator: " ", maxSplits: 1)
            .map(String.init)
        guard parts.count == 2, let seq = Int(parts[0]), seq != lastSeq else { return }
        lastSeq = seq
        apply(parts[1])
    }

    func apply(_ command: String) {
        switch command {
        case "move right":
            content.hitRect.origin.x = min(content.hitRect.origin.x + 130, 560 - content.hitRect.width)
            content.needsDisplay = true
        case "move left":
            content.hitRect.origin.x = max(content.hitRect.origin.x - 130, 40)
            content.needsDisplay = true
        case "occlude on":
            if !occluded {
                occluded = true
                let target = window.convertToScreen(content.convert(content.hitRect, to: nil))
                let cover = NSWindow(contentRect: target.insetBy(dx: -4, dy: -4),
                                     styleMask: [.borderless], backing: .buffered, defer: false)
                cover.isOpaque = true
                cover.backgroundColor = NSColor(calibratedWhite: 0.25, alpha: 1)
                cover.level = NSWindow.Level(rawValue: window.level.rawValue + 1)
                cover.isReleasedWhenClosed = false
                cover.orderFront(nil)
                occluder = cover
            }
        case "occlude off":
            if let cover = occluder {
                cover.orderOut(nil)
                cover.close()
                occluder = nil
            }
            occluded = false
            window.makeKeyAndOrderFront(nil)
        case "window move":
            windowOffset.x += 70
            windowOffset.y -= 50
            window.setFrameOrigin(NSPoint(x: window.frame.origin.x + 70, y: window.frame.origin.y - 50))
        case "window reset":
            window.setFrameOrigin(NSPoint(x: 260, y: 180))
            windowOffset = NSPoint(x: 0, y: 0)
        case "display 2":
            windowOffset.x += 1
            window.setFrameOrigin(NSPoint(x: -1920 + 360, y: 37 + 180))
        case "display 1":
            windowOffset.x = 0
            window.setFrameOrigin(NSPoint(x: 260, y: 180))
        case "reset":
            hits = 0
            misses = 0
            writeState()
        case "quit":
            NSApp.terminate(nil)
        default:
            break
        }
        writeState()
    }

    func writeState() {
        let wf = mainWindowFrameTopLeft()
        let tf = targetScreenRect()
        let lines = [
            "ready=1",
            "pid=\(ProcessInfo.processInfo.processIdentifier)",
            "mode=\(mode)",
            "title=\(windowTitle)",
            "hits=\(hits)",
            "misses=\(misses)",
            "occluded=\(occluded ? 1 : 0)",
            "display=\(window.frame.origin.x < 0 ? 2 : 1)",
            "window_x=\(wf.origin.x)",
            "window_y=\(wf.origin.y)",
            "window_w=\(wf.width)",
            "window_h=\(wf.height)",
            "target_x=\(tf.origin.x)",
            "target_y=\(tf.origin.y)",
            "target_w=\(tf.width)",
            "target_h=\(tf.height)",
        ]
        try? (lines.joined(separator: "\n") + "\n").write(toFile: statePath, atomically: true, encoding: .utf8)
    }
}

let app = NSApplication.shared
let controller = Controller()
app.delegate = controller
app.run()
