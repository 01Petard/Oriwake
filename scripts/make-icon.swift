// 生成 WaLi-Skydive 应用图标：白色圆角底板 + 高对比极简光剑。
// 用法: swift scripts/make-icon.swift [variant] [previewDir]   variant: A = 白底蓝剑(默认), B = 白底蓝盘白剑
import AppKit
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let projectRoot = URL(fileURLWithPath: CommandLine.arguments.first.map { ($0 as NSString).deletingLastPathComponent } ?? ".")
    .deletingLastPathComponent()
let logoDir = projectRoot.appendingPathComponent("resources/logo")
let iconsetDir = logoDir.appendingPathComponent("AppIcon.iconset")
let variant = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "A"
let previewDir = CommandLine.arguments.count > 2 ? URL(fileURLWithPath: CommandLine.arguments[2]) : nil

let design: CGFloat = 1024

struct Stop { let loc: CGFloat; let r: CGFloat; let g: CGFloat; let b: CGFloat; let a: CGFloat }
func color(_ hex: UInt32, _ a: CGFloat = 1) -> CGColor {
    CGColor(srgbRed: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255, alpha: a)
}
func gradient(_ colors: [Stop]) -> CGGradient {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let comps = colors.flatMap { [$0.r, $0.g, $0.b, $0.a] }
    return CGGradient(colorSpace: space, colorComponents: comps, locations: colors.map { $0.loc }, count: colors.count)!
}
func stop(_ loc: CGFloat, _ hex: UInt32, _ a: CGFloat = 1) -> Stop {
    let c = color(hex, a).components!
    return Stop(loc: loc, r: c[0], g: c[1], b: c[2], a: c[3])
}

// 局部坐标里的剑形（剑尖朝 +Y）
func bladePath(width w: CGFloat) -> CGPath {
    let p = CGMutablePath()
    p.move(to: CGPoint(x: 0, y: 330))
    p.addLine(to: CGPoint(x: w, y: 158))
    p.addLine(to: CGPoint(x: w * 0.80, y: -78))
    p.addLine(to: CGPoint(x: 0, y: -108))
    p.addLine(to: CGPoint(x: -w * 0.80, y: -78))
    p.addLine(to: CGPoint(x: -w, y: 158))
    p.closeSubpath()
    return p
}

/// 在局部坐标系（已旋转 -45°，原点居中）里绘制整把剑。
/// lit/shade 分别为受光面与背光面渐变，ridge 为中脊颜色。
func drawSword(ctx: CGContext, width: CGFloat, lit: CGGradient, shade: CGGradient, guardGrad: CGGradient,
               gripGrad: CGGradient, pommel: CGColor, ridge: CGColor, shadow: CGColor?) {
    // 剑身
    ctx.saveGState()
    if let shadow {
        ctx.setShadow(offset: CGSize(width: 0, height: -12), blur: 34, color: shadow)
    }
    ctx.addPath(bladePath(width: width))
    ctx.clip()
    // 整体底色用背光面
    ctx.drawLinearGradient(shade, start: CGPoint(x: 0, y: 330), end: CGPoint(x: 0, y: -108), options: [])
    // 左半受光面
    ctx.saveGState()
    ctx.clip(to: CGRect(x: -200, y: -200, width: 200, height: 600))
    ctx.drawLinearGradient(lit, start: CGPoint(x: 0, y: 330), end: CGPoint(x: 0, y: -108), options: [])
    ctx.restoreGState()
    // 中脊亮线
    let r = CGMutablePath()
    r.move(to: CGPoint(x: 0, y: 318))
    r.addLine(to: CGPoint(x: 4, y: 150))
    r.addLine(to: CGPoint(x: 0, y: -96))
    r.addLine(to: CGPoint(x: -4, y: 150))
    r.closeSubpath()
    ctx.addPath(r)
    ctx.setFillColor(ridge)
    ctx.fillPath()
    ctx.restoreGState()

    // 剑格
    let guardRect = CGRect(x: -156, y: -150, width: 312, height: 58)
    ctx.saveGState()
    if let shadow {
        ctx.setShadow(offset: CGSize(width: 0, height: -10), blur: 26, color: shadow)
    }
    ctx.addPath(CGPath(roundedRect: guardRect, cornerWidth: 29, cornerHeight: 29, transform: nil))
    ctx.clip()
    ctx.drawLinearGradient(guardGrad, start: CGPoint(x: 0, y: guardRect.maxY), end: CGPoint(x: 0, y: guardRect.minY), options: [])
    ctx.restoreGState()

    // 剑柄
    let gripRect = CGRect(x: -29, y: -268, width: 58, height: 128)
    ctx.saveGState()
    ctx.addPath(CGPath(roundedRect: gripRect, cornerWidth: 16, cornerHeight: 16, transform: nil))
    ctx.clip()
    ctx.drawLinearGradient(gripGrad, start: CGPoint(x: -29, y: 0), end: CGPoint(x: 29, y: 0), options: [])
    ctx.restoreGState()

    // 柄尾圆珠
    ctx.saveGState()
    if let shadow { ctx.setShadow(offset: .zero, blur: 18, color: shadow) }
    ctx.setFillColor(pommel)
    ctx.fillEllipse(in: CGRect(x: -38, y: -326, width: 76, height: 76))
    ctx.restoreGState()
}

func drawTile(ctx: CGContext, top: UInt32, bottom: UInt32, rimTop: UInt32, rimBottom: UInt32,
              rimAlphaTop: CGFloat, rimAlphaBottom: CGFloat) {
    let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
    let radius: CGFloat = 186
    let path = CGPath(roundedRect: tile, cornerWidth: radius, cornerHeight: radius, transform: nil)

    // 外投影（白底图标用柔和冷灰投影）
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -16), blur: 38, color: color(0x1B2A4A, 0.30))
    ctx.addPath(path)
    ctx.setFillColor(color(top))
    ctx.fillPath()
    ctx.restoreGState()

    ctx.saveGState()
    ctx.addPath(path)
    ctx.clip()
    let bg = gradient([stop(0, top), stop(1, bottom)])
    ctx.drawLinearGradient(bg, start: CGPoint(x: 512, y: tile.maxY), end: CGPoint(x: 512, y: tile.minY), options: [])

    // 内描边：顶亮底暗的细边，让白色底板在浅色 Dock 上也有轮廓
    let rimRect = tile.insetBy(dx: 3, dy: 3)
    let rimPath = CGPath(roundedRect: rimRect, cornerWidth: radius - 3, cornerHeight: radius - 3, transform: nil)
    ctx.saveGState()
    ctx.addPath(rimPath)
    ctx.setLineWidth(6)
    ctx.replacePathWithStrokedPath()
    ctx.clip()
    let rimGrad = gradient([
        stop(0.0, rimTop, rimAlphaTop),
        stop(0.45, rimBottom, rimAlphaBottom),
        stop(1.0, rimBottom, rimAlphaBottom * 1.4),
    ])
    ctx.drawLinearGradient(rimGrad, start: CGPoint(x: 512, y: tile.maxY), end: CGPoint(x: 512, y: tile.minY), options: [])
    ctx.restoreGState()
    ctx.restoreGState()
}

func drawIcon(into ctx: CGContext) {
    ctx.setShouldAntialias(true)
    ctx.interpolationQuality = .high

    if variant == "B" {
        // ---------- B：白底 + 蓝色渐变圆盘 + 白剑 ----------
        drawTile(ctx: ctx, top: 0xFFFFFF, bottom: 0xEAF0FB, rimTop: 0xFFFFFF, rimBottom: 0xC9D6EC,
                 rimAlphaTop: 0.95, rimAlphaBottom: 0.9)

        // 圆盘（带淡蓝外发光）
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -18), blur: 46, color: color(0x3B82F6, 0.42))
        let disc = CGRect(x: 512 - 300, y: 512 - 300, width: 600, height: 600)
        ctx.addEllipse(in: disc)
        ctx.clip()
        let discGrad = gradient([stop(0.0, 0x38BDF8), stop(0.55, 0x2563EB), stop(1.0, 0x1E3A8A)])
        ctx.drawRadialGradient(discGrad, startCenter: CGPoint(x: 420, y: 650), startRadius: 0,
                               endCenter: CGPoint(x: 512, y: 512), endRadius: 350, options: [.drawsAfterEndLocation])
        let sheen = gradient([stop(0.0, 0xFFFFFF, 0.26), stop(0.55, 0xFFFFFF, 0.0)])
        ctx.drawLinearGradient(sheen, start: CGPoint(x: 512, y: 812), end: CGPoint(x: 512, y: 520), options: [])
        ctx.restoreGState()
        // 圆盘上缘细高光
        ctx.saveGState()
        ctx.setLineWidth(5)
        ctx.setStrokeColor(color(0xFFFFFF, 0.28))
        ctx.strokeEllipse(in: disc.insetBy(dx: 4, dy: 4))
        ctx.restoreGState()

        // 白剑
        ctx.saveGState()
        ctx.translateBy(x: 512, y: 512)
        ctx.rotate(by: -.pi / 4)
        ctx.scaleBy(x: 0.88, y: 0.88)
        let lit = gradient([stop(0.0, 0xFFFFFF), stop(0.6, 0xF2F8FF), stop(1.0, 0xCFE4FF)])
        let shade = gradient([stop(0.0, 0xE4F0FF), stop(0.55, 0xB6D4FA), stop(1.0, 0x8FB8EE)])
        let guardGrad = gradient([stop(0.0, 0xFFFFFF), stop(1.0, 0xBBD7FA)])
        let gripGrad = gradient([stop(0.0, 0xDDEBFF), stop(1.0, 0x93B9EF)])
        drawSword(ctx: ctx, width: 74, lit: lit, shade: shade, guardGrad: guardGrad, gripGrad: gripGrad,
                  pommel: color(0xFFFFFF), ridge: color(0xDCEBFF, 0.9), shadow: color(0x0B2A6B, 0.42))
        ctx.restoreGState()
    } else {
        // ---------- A：白底 + 蓝色渐变剑 ----------
        drawTile(ctx: ctx, top: 0xFFFFFF, bottom: 0xE9EFFA, rimTop: 0xFFFFFF, rimBottom: 0xC6D4EB,
                 rimAlphaTop: 0.95, rimAlphaBottom: 0.9)

        // 剑后淡蓝光晕，托住主体
        let halo = gradient([
            stop(0.0, 0x60A5FA, 0.42),
            stop(0.5, 0x93C5FD, 0.20),
            stop(1.0, 0xFFFFFF, 0.0),
        ])
        ctx.drawRadialGradient(halo, startCenter: CGPoint(x: 500, y: 540), startRadius: 0,
                               endCenter: CGPoint(x: 500, y: 540), endRadius: 420, options: [])

        // 一圈极淡的细环 + 环上两点
        ctx.setLineWidth(4)
        ctx.setStrokeColor(color(0x2563EB, 0.14))
        ctx.strokeEllipse(in: CGRect(x: 512 - 318, y: 512 - 318, width: 636, height: 636))
        for (px, py, r) in [(CGFloat(512 - 318), CGFloat(512), CGFloat(9)), (CGFloat(512 + 318), CGFloat(512), CGFloat(9))] {
            ctx.setFillColor(color(0x2563EB, 0.85))
            ctx.fillEllipse(in: CGRect(x: px - r, y: py - r, width: r * 2, height: r * 2))
        }

        ctx.saveGState()
        ctx.translateBy(x: 512, y: 512)
        ctx.rotate(by: -.pi / 4)
        ctx.scaleBy(x: 0.88, y: 0.88)
        let lit = gradient([stop(0.0, 0x7DD3FC), stop(0.5, 0x3B82F6), stop(1.0, 0x1D4ED8)])
        let shade = gradient([stop(0.0, 0x3B82F6), stop(0.55, 0x1E4FC4), stop(1.0, 0x17338F)])
        let guardGrad = gradient([stop(0.0, 0x60A5FA), stop(0.5, 0x2563EB), stop(1.0, 0x1E3A8A)])
        let gripGrad = gradient([stop(0.0, 0x60A5FA), stop(1.0, 0x1E40AF)])
        drawSword(ctx: ctx, width: 72, lit: lit, shade: shade, guardGrad: guardGrad, gripGrad: gripGrad,
                  pommel: color(0x7DD3FC), ridge: color(0xE0F2FE, 0.95), shadow: color(0x1E3A8A, 0.45))
        ctx.restoreGState()
    }
}

func render(pixel: Int) -> CGImage {
    let scale = CGFloat(pixel) / design
    let ctx = CGContext(data: nil, width: pixel, height: pixel, bitsPerComponent: 8, bytesPerRow: 0,
                        space: CGColorSpace(name: CGColorSpace.sRGB)!,
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.scaleBy(x: scale, y: scale)
    drawIcon(into: ctx)
    return ctx.makeImage()!
}

func writePNG(_ image: CGImage, to url: URL) {
    let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, image, nil)
    CGImageDestinationFinalize(dest)
}

if let previewDir {
    try FileManager.default.createDirectory(at: previewDir, withIntermediateDirectories: true)
    writePNG(render(pixel: 1024), to: previewDir.appendingPathComponent("icon-\(variant)-1024.png"))
    writePNG(render(pixel: 128), to: previewDir.appendingPathComponent("icon-\(variant)-128.png"))
    writePNG(render(pixel: 64), to: previewDir.appendingPathComponent("icon-\(variant)-64.png"))
    print("preview written for variant \(variant)")
} else {
    try FileManager.default.createDirectory(at: iconsetDir, withIntermediateDirectories: true)
    writePNG(render(pixel: 1024), to: logoDir.appendingPathComponent("appicon-source.png"))
    let variants: [(String, Int)] = [
        ("icon_16x16.png", 16), ("icon_16x16@2x.png", 32),
        ("icon_32x32.png", 32), ("icon_32x32@2x.png", 64),
        ("icon_128x128.png", 128), ("icon_128x128@2x.png", 256),
        ("icon_256x256.png", 256), ("icon_256x256@2x.png", 512),
        ("icon_512x512.png", 512), ("icon_512x512@2x.png", 1024),
    ]
    for (name, px) in variants {
        writePNG(render(pixel: px), to: iconsetDir.appendingPathComponent(name))
    }
    print("iconset generated (variant \(variant)) at \(iconsetDir.path)")
}
