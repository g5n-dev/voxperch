import Foundation
import NaturalLanguage

// Return UTF-8 ranges into the original caption. Nothing is retained beyond
// the synchronous call, and each worker has its own non-thread-safe tagger.
@_cdecl("ls_caption_entities")
public func lsCaptionEntities(_ input: UnsafePointer<UInt8>, _ length: Int,
                              _ ranges: UnsafeMutablePointer<Int>, _ capacity: Int) -> Int {
    guard !Thread.isMainThread, length > 0, length <= 2400, capacity >= 2 else { return 0 }
    return autoreleasepool {
        let text = String(decoding: UnsafeBufferPointer(start: input, count: length), as: UTF8.self)
        // Check installed schemes only. Never request missing language assets.
        guard let language = NLLanguageRecognizer.dominantLanguage(for: text),
              NLTagger.availableTagSchemes(for: .word, language: language).contains(.nameType)
        else { return 0 }

        let tagger = NLTagger(tagSchemes: [.nameType])
        let entire = text.startIndex..<text.endIndex
        tagger.string = text
        tagger.setLanguage(language, range: entire)
        var seen = Set<Substring>()
        var written = 0
        tagger.enumerateTags(in: entire, unit: .word, scheme: .nameType,
                             options: [.omitWhitespace, .omitPunctuation, .joinNames]) { tag, range in
            guard tag == .personalName || tag == .placeName || tag == .organizationName else { return true }
            let name = text[range]
            guard (2...20).contains(name.unicodeScalars.count),
                  !name.contains(where: { $0.isNewline }), seen.insert(name).inserted else { return true }

            let start = text.utf8.distance(from: text.startIndex, to: range.lowerBound)
            ranges[written] = start
            ranges[written + 1] = start + name.utf8.count
            written += 2
            return written + 2 <= capacity
        }
        return written
    }
}
