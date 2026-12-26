// Real-window fixture for target-window binding.
//
// Three titled AppKit windows on the desktop, driven through a tiny file
// protocol so the acceptance runner can switch focus, duplicate the target
// title and count key events the assistant claims were never delivered.
//
//   control file: /tmp/wali-window-fixture.control   "<seq> <command>"
//   state file:   /tmp/wali-window-fixture.state     key=value lines
//
// Commands: focus main | focus other | dup on | dup off | quit

import AppKit

let controlPath = "/tmp/wali-window-fixture.control"
let statePath = "/tmp/wali-window-fixture.state"

final class KeyView: NSView {
    var onKey: (() -> Void)?
    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with event: NSEvent) {
        onKey?()
    }
    override func mouseDown(with event: NSEvent) {
        window?.makeKey()
    }
}

final class Controller: NSObject, NSApplicationDelegate {
    let targetTitle = "WALI 目标文档"
    let otherTitle = "WALI 另一份文档"

    var mainWin: NSWindow!
    var otherWin: NSWindow!
    var dupWin: NSWindow?
    var keys = 0
    var focusLabel = "main"
    var lastSeq = -1
    var keyLabels: [NSTextField] = []

    func makeWindow(title: String, origin: NSPoint) -> NSWindow {
        let view = KeyView(frame: NSRect(x: 0, y: 0, width: 520, height: 320))
        let label = NSTextField(labelWithString: "WALI KEY \(keys)")
        label.frame = NSRect(x: 24, y: 250, width: 460, height: 32)
        label.font = NSFont.systemFont(ofSize: 22)
        view.addSubview(label)
        keyLabels.append(label)
        let window = NSWindow(
            contentRect: view.frame,
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = title
        window.contentView = view
        window.setFrameOrigin(origin)
        window.isReleasedWhenClosed = false
        window.makeFirstResponder(view)
        view.onKey = { [weak self] in
            guard let self = self else { return }
            self.keys += 1
            for field in self.keyLabels {
                field.stringValue = "WALI KEY \(self.keys)"
            }
            self.writeState()
        }
        return window
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        mainWin = makeWindow(title: targetTitle, origin: NSPoint(x: 120, y: 140))
        otherWin = makeWindow(title: otherTitle, origin: NSPoint(x: 760, y: 220))
        otherWin.orderFront(nil)
        mainWin.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        writeState()
        Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
            self?.poll()
        }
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

    func activate(_ window: NSWindow) {
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
    }

    func apply(_ command: String) {
        switch command {
        case "focus main":
            activate(mainWin)
            focusLabel = "main"
        case "focus other":
            activate(otherWin)
            focusLabel = "other"
        case "dup on":
            if dupWin == nil {
                dupWin = makeWindow(title: targetTitle, origin: NSPoint(x: 420, y: 260))
            }
            activate(dupWin!)
            focusLabel = "dup"
        case "dup off":
            if let duplicate = dupWin {
                duplicate.orderOut(nil)
                duplicate.close()
                dupWin = nil
            }
            activate(mainWin)
            focusLabel = "main"
        case "quit":
            NSApp.terminate(nil)
        default:
            break
        }
        writeState()
    }

    func writeState() {
        let visible = NSApp.windows.filter { $0.isVisible && $0.styleMask.contains(.titled) }
        let titles = visible.map { $0.title }.joined(separator: "|")
        let text = [
            "ready=1",
            "pid=\(ProcessInfo.processInfo.processIdentifier)",
            "focus=\(focusLabel)",
            "keys=\(keys)",
            "windows=\(visible.count)",
            "titles=\(titles)",
        ].joined(separator: "\n") + "\n"
        try? text.write(toFile: statePath, atomically: true, encoding: .utf8)
    }
}

let app = NSApplication.shared
let controller = Controller()
app.delegate = controller
app.run()
