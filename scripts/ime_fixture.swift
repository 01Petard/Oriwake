// Real Chinese input fixture: a live NSTextField with a Chinese-labeled
// button and a modal NSAlert. Control file commands select the system Pinyin
// input source, restore the previous input source, reset the field, or quit.
// State file reports the field text and how many dialogs were accepted.
//
// Control: /tmp/wali-ime-fixture.control   "<seq> <command>"
// State:   /tmp/wali-ime-fixture.state     key=value lines

import AppKit
import Carbon

let controlPath = "/tmp/wali-ime-fixture.control"
let statePath = "/tmp/wali-ime-fixture.state"

func findInputSource(_ bundle: String, _ mode: String) -> TISInputSource? {
    let filter = [
        kTISPropertyBundleID as String: bundle,
        kTISPropertyInputModeID as String: mode,
    ] as CFDictionary
    guard let raw = TISCreateInputSourceList(filter, true) else { return nil }
    let list = raw.takeRetainedValue() as NSArray
    for item in list {
        let source = item as! TISInputSource
        if TISGetInputSourceProperty(source, kTISPropertyInputSourceID) != nil {
            let id = Unmanaged<CFString>.fromOpaque(
                TISGetInputSourceProperty(source, kTISPropertyInputSourceID)
            ).takeUnretainedValue() as String
            if id == mode || id.hasPrefix(bundle) || id.contains("SCIM") {
                return source
            }
        }
    }
    return list.count > 0 ? (list[0] as! TISInputSource) : nil
}

final class Controller: NSObject, NSApplicationDelegate, NSTextFieldDelegate {
    var window: NSWindow!
    var field: NSTextField!
    var button: NSButton!
    var dialogCount = 0
    var lastSeq = -1
    var previousSource: TISInputSource?
    var selectedPinyin = false
    var message = ""

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        let frame = NSRect(x: 300, y: 260, width: 520, height: 240)
        window = NSWindow(contentRect: frame, styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.title = "WALI 中文输入夹具"
        window.isReleasedWhenClosed = false
        let view = NSView(frame: NSRect(x: 0, y: 0, width: 520, height: 240))
        view.wantsLayer = true
        view.layer?.backgroundColor = NSColor.white.cgColor
        window.contentView = view

        field = NSTextField(frame: NSRect(x: 40, y: 140, width: 440, height: 36))
        field.font = NSFont.systemFont(ofSize: 22)
        field.placeholderString = "请输入中文"
        field.delegate = self
        field.stringValue = ""
        view.addSubview(field)

        button = NSButton(title: "显示弹窗", target: self, action: #selector(showDialog))
        button.frame = NSRect(x: 170, y: 60, width: 180, height: 44)
        button.bezelStyle = .rounded
        button.font = NSFont.systemFont(ofSize: 20)
        view.addSubview(button)

        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(field)
        NSApp.activate(ignoringOtherApps: true)
        NSRunningApplication.current.activate(options: [.activateAllWindows, .activateIgnoringOtherApps])
        writeState()
        Timer.scheduledTimer(withTimeInterval: 0.04, repeats: true) { [weak self] _ in self?.poll() }
        Timer.scheduledTimer(withTimeInterval: 0.3, repeats: false) { [weak self] _ in
            self?.window.makeKeyAndOrderFront(nil)
            self?.window.makeFirstResponder(self?.field)
            NSRunningApplication.current.activate(options: [.activateAllWindows, .activateIgnoringOtherApps])
        }
    }

    func controlTextDidChange(_ obj: Notification) {
        writeState()
    }

    @objc func showDialog() {
        let alert = NSAlert()
        alert.messageText = "中文弹窗核验"
        alert.informativeText = "确认中文按钮可用"
        alert.addButton(withTitle: "确定")
        alert.addButton(withTitle: "取消")
        let result = alert.runModal()
        if result == .alertFirstButtonReturn {
            dialogCount += 1
        }
        writeState()
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(field)
    }

    func poll() {
        guard let text = try? String(contentsOfFile: controlPath, encoding: .utf8) else { return }
        let parts = text.trimmingCharacters(in: .whitespacesAndNewlines)
            .split(separator: " ", maxSplits: 1)
        guard parts.count >= 1, let seq = Int(parts[0]), seq != lastSeq else { return }
        lastSeq = seq
        let command = parts.count > 1 ? String(parts[1]) : ""
        switch command {
        case "select-pinyin":
            if previousSource == nil {
                previousSource = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue()
            }
            if let source = findInputSource("com.apple.inputmethod.SCIM", "com.apple.inputmethod.SCIM.ITABC") {
                let status = TISSelectInputSource(source)
                selectedPinyin = status == noErr
                message = status == noErr ? "pinyin-selected" : "pinyin-error-\(status)"
            } else {
                message = "pinyin-missing"
            }
        case "restore-im":
            if let previous = previousSource {
                _ = TISSelectInputSource(previous)
                previousSource = nil
            }
            message = "im-restored"
        case "reset":
            field.stringValue = ""
            window.makeFirstResponder(field)
            message = "reset"
        case "quit":
            NSApp.terminate(nil)
        default:
            break
        }
        writeState()
    }

    func writeState() {
        let lines = [
            "ready=1",
            "pid=\(ProcessInfo.processInfo.processIdentifier)",
            "text=\(field.stringValue.replacingOccurrences(of: "\n", with: "\\n"))",
            "dialog=\(dialogCount)",
            "selected=\(selectedPinyin ? 1 : 0)",
            "message=\(message)",
        ]
        try? (lines.joined(separator: "\n") + "\n").write(toFile: statePath, atomically: true, encoding: .utf8)
    }
}

let app = NSApplication.shared
let controller = Controller()
app.delegate = controller
app.run()
