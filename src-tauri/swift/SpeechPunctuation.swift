import CoreMedia
import Foundation
import Speech

/// SpeechTranscriber sometimes includes a pause in the first syllable of the
/// next phrase, making consecutive word ranges touch. Keep a bounded timeline
/// of silence observed in the same 16 kHz buffers. No audio samples are stored.
final class SpeechPauseTimeline: @unchecked Sendable {
    private let lock = NSLock()
    private var intervals: [Range<TimeInterval>] = []
    // Only the serial PCM producer writes frame counters.
    private var frames: Int64 = 0
    private var lastSound: Int64?

    func observe(quiet: Bool, count: Int) {
        if !quiet {
            if let start = lastSound, frames - start >= 5_600 {
                let pause = (Double(start) / 16_000)..<(Double(frames) / 16_000)
                lock.withLock {
                    if intervals.count == 64 { intervals.removeFirst() }
                    intervals.append(pause)
                }
            }
            lastSound = frames + Int64(count)
        }
        frames += Int64(count)
    }

    var recent: [Range<TimeInterval>] { lock.withLock { intervals } }
}

/// Supplement Chinese transcripts using pauses between recognized words.
/// Preserve the original characters, including framework punctuation and whitespace.
enum SpeechPunctuation {
    static func supports(_ locale: Locale) -> Bool {
        let language = locale.language.languageCode?.identifier
        return language == "zh" || language == "cmn"
    }

    @available(macOS 26.0, *)
    static func render(_ text: AttributedString, final: Bool, pauses: [Range<TimeInterval>] = []) -> String {
        var line = Line(pauses: pauses)
        for run in text.runs {
            let time = run.audioTimeRange
            line.append(text[run.range].characters, start: time?.start.seconds, end: time?.end.seconds)
        }
        return line.finish(final: final)
    }

    // Legacy recognition reports UTF-16 ranges in the formatted transcript.
    // Read the source slices verbatim instead of rebuilding it from segment words.
    static func render(_ transcription: SFTranscription, final: Bool) -> String {
        let text = transcription.formattedString
        var line = Line()
        var next = text.startIndex
        for segment in transcription.segments {
            guard let range = Range(segment.substringRange, in: text), range.lowerBound >= next else {
                // An incomplete range has no reliable time boundary.
                break
            }
            line.append(text[next..<range.lowerBound])
            line.append(text[range], start: segment.timestamp, end: segment.timestamp + segment.duration)
            next = range.upperBound
        }
        line.append(text[next...])
        return line.finish(final: final)
    }

    private struct Line {
        var pauses: [Range<TimeInterval>] = []
        private var pauseIndex = 0
        private var text = ""
        private var spaces = ""
        private var lastEnd: TimeInterval?
        private var hanCount = 0

        init(pauses: [Range<TimeInterval>] = []) { self.pauses = pauses }

        // Only map a measured pause to the boundary at the beginning of a
        // timed run. Never infer silence from a drawn-out syllable alone.
        private mutating func measuredGap(start: Double, end: Double) -> TimeInterval {
            while pauseIndex < pauses.count && pauses[pauseIndex].upperBound + 0.05 < start {
                pauseIndex += 1
            }
            guard pauseIndex < pauses.count else { return 0 }
            let pause = pauses[pauseIndex]
            guard start >= pause.lowerBound - 0.2, end >= pause.upperBound else { return 0 }
            pauseIndex += 1
            return pause.upperBound - pause.lowerBound
        }

        mutating func append(_ characters: some Collection<Character>,
                             start: TimeInterval? = nil, end: TimeInterval? = nil) {
            let usable = start.map { $0.isFinite && $0 >= 0 && (end ?? 0) > $0 } == true
                && end?.isFinite == true
            var first = true
            for character in characters {
                if character.isWhitespace {
                    spaces.append(character)
                    if character.isNewline {
                        lastEnd = nil
                        hanCount = 0
                    }
                    continue
                }
                if first {
                    if usable, let start, let end, let lastEnd {
                        let gap = max(start - lastEnd, measuredGap(start: start, end: end))
                        if gap >= 0.349 { insertPause(before: character, gap: gap) }
                    }
                    first = false
                }
                if !spaces.isEmpty {
                    text += spaces
                    spaces.removeAll(keepingCapacity: true)
                }
                text.append(character)
                if Self.isHan(character) { hanCount += 1 }
                else if "。！？；，：、…!?,;:".contains(character) { hanCount = 0 }
            }
            if !first { lastEnd = usable ? end : nil }
        }

        private static func isHan(_ character: Character) -> Bool {
            character.unicodeScalars.first?.properties.isIdeographic == true
        }

        private var ending: Character? {
            guard let last = text.last, Self.isHan(last) else { return nil }
            if hanCount >= 2 && "吗嗎".contains(last) { return "？" }
            guard hanCount >= 4, !"把和或与與从從在就向给給将將".contains(last),
                  !["因为", "因為", "如果", "然后", "然後", "但是", "以及", "还有", "還有", "所以"]
                    .contains(where: { text.hasSuffix($0) }) else { return nil }
            return "。"
        }

        private mutating func insertPause(before next: Character, gap: TimeInterval) {
            guard let last = text.last, Self.isHan(next), let end = ending,
                  !"的地得了着著过過吗嗎呢吧啊呀嘛".contains(next) else { return }
            // Do not split dates, counters or numerals read slowly.
            let numbers = "零〇一二三四五六七八九十百千万萬亿億两兩"
            if numbers.contains(last) && (numbers.contains(next) || "年月日号號时時点點分秒元个個".contains(next)) {
                return
            }
            if "第点點".contains(last) && numbers.contains(next) { return }
            if end == "？" || gap >= 0.8 { text.append(end) }
            else if hanCount >= 6 { text.append("，") }
            else { return }
            hanCount = 0
        }

        mutating func finish(final: Bool) -> String {
            if final, let end = ending { text.append(end) }
            return text + spaces
        }
    }
}
