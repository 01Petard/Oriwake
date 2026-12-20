// One utterance of mono Int16 PCM on stdin. Only finalized text goes to stdout.
import Foundation
import Speech
@preconcurrency import AVFoundation

@main
struct AppleSpeech {
    static func main() async throws {
        guard #available(macOS 26.0, *) else { exit(2) }
        try await transcribe()
    }

    @available(macOS 26.0, *)
    static func transcribe() async throws {
        guard SpeechTranscriber.isAvailable,
              let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "zh-CN"))
        else { exit(2) }
        let module = SpeechTranscriber(locale: locale, preset: .transcription)
        if CommandLine.arguments.last == "--install" {
            if let request = try await AssetInventory.assetInstallationRequest(supporting: [module]) {
                try await request.downloadAndInstall()
            }
            return
        }
        let installed = await SpeechTranscriber.installedLocales
        guard installed.contains(locale),
              let rate = Double(CommandLine.arguments.last ?? ""),
              let target = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]),
              let source = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: rate,
                                         channels: 1, interleaved: false),
              let converter = AVAudioConverter(from: source, to: target)
        else { exit(3) }

        let data = FileHandle.standardInput.readDataToEndOfFile()
        let frames = AVAudioFrameCount(data.count / 2)
        let capacity = AVAudioFrameCount(ceil(Double(frames) * target.sampleRate / rate)) + 1024
        guard frames > 0, data.count.isMultiple(of: 2),
              let input = AVAudioPCMBuffer(pcmFormat: source, frameCapacity: frames),
              let output = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity),
              let samples = input.int16ChannelData?[0] else { exit(4) }
        input.frameLength = frames
        data.copyBytes(to: UnsafeMutableRawBufferPointer(start: samples, count: data.count))
        var sent = false
        var error: NSError?
        let status = converter.convert(to: output, error: &error) { _, state in
            if sent { state.pointee = .endOfStream; return nil }
            sent = true
            state.pointee = .haveData
            return input
        }
        guard status != .error, output.frameLength > 0 else { exit(5) }

        let analyzer = SpeechAnalyzer(modules: [module])
        let results = Task {
            var text = ""
            for try await result in module.results where result.isFinal {
                text += String(result.text.characters)
            }
            return text
        }
        let (stream, continuation) = AsyncStream<AnalyzerInput>.makeStream()
        continuation.yield(AnalyzerInput(buffer: output))
        continuation.finish()
        try await analyzer.start(inputSequence: stream)
        try await analyzer.finalizeAndFinishThroughEndOfInput()
        print(try await results.value)
    }
}
