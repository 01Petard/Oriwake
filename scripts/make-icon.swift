// [INPUT]: resources/logo/Oriwake.svg 与系统 iconutil。
// [OUTPUT]: 生成 README 预览和 macOS 多分辨率图标。
// [POS]: 设计源文件转为发布资源，仅在修改图标后运行。
// [PROTOCOL]: Update this header on change, then check AGENTS.md
import AppKit

let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
let logo = root.appendingPathComponent("resources/logo")
let files = FileManager.default
let dir = files.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".iconset")
try files.createDirectory(at: dir, withIntermediateDirectories: true)
defer { try? files.removeItem(at: dir) }
guard let icon = NSImage(contentsOf: logo.appendingPathComponent("Oriwake.svg")) else {
    fatalError("无法读取 Oriwake.svg")
}
for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let side = points * scale
        let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: image)
        icon.draw(in: NSRect(x: 0, y: 0, width: side, height: side))
        NSGraphicsContext.restoreGraphicsState()
        let png = image.representation(using: .png, properties: [:])!
        let suffix = scale == 2 ? "@2x" : ""
        try png.write(to: dir.appendingPathComponent("icon_\(points)x\(points)\(suffix).png"))
        if side == 512 { try png.write(to: logo.appendingPathComponent("AppIcon.png")) }
    }
}
let tool = Process()
tool.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
tool.arguments = ["-c", "icns", dir.path, "-o", logo.appendingPathComponent("AppIcon.icns").path]
try tool.run()
tool.waitUntilExit()
exit(tool.terminationStatus)
