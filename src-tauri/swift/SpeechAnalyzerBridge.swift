import Foundation

#if canImport(Speech)
import Speech

private struct SpeechAnalyzerStatusResult: Sendable {
    let code: Int32
    let installedCount: UInt32
    let localeInstalled: Bool
}

private final class AsyncResultBox<T>: @unchecked Sendable {
    var value: T?
}

private func runBlockingAsync<T: Sendable>(_ operation: @escaping @Sendable () async -> T) -> T? {
    let box = AsyncResultBox<T>()
    let semaphore = DispatchSemaphore(value: 0)
    Task {
        box.value = await operation()
        semaphore.signal()
    }
    semaphore.wait()
    return box.value
}

private func normalizedLocaleIdentifier(_ locale: Locale) -> String {
    locale.identifier.replacingOccurrences(of: "-", with: "_").lowercased()
}

private func languageCode(_ locale: Locale) -> String {
    if let code = locale.language.languageCode?.identifier {
        return code.lowercased()
    }
    return normalizedLocaleIdentifier(locale).split(separator: "_").first.map(String.init) ?? ""
}

private func regionCode(_ locale: Locale) -> String {
    if let code = locale.region?.identifier {
        return code.uppercased()
    }
    let parts = normalizedLocaleIdentifier(locale).split(separator: "_")
    return parts.count > 1 ? String(parts[1]).uppercased() : ""
}

private func sameLanguage(_ candidate: Locale, _ requested: Locale) -> Bool {
    let left = languageCode(candidate)
    let right = languageCode(requested)
    return !left.isEmpty && left == right
}

private func sameLocale(_ candidate: Locale, _ requested: Locale) -> Bool {
    if normalizedLocaleIdentifier(candidate) == normalizedLocaleIdentifier(requested) {
        return true
    }
    return sameLanguage(candidate, requested)
        && !regionCode(requested).isEmpty
        && regionCode(candidate) == regionCode(requested)
}

@available(macOS 26.0, *)
private func speechAnalyzerStatus(for requested: Locale) async -> SpeechAnalyzerStatusResult {
    guard SpeechTranscriber.isAvailable else {
        return SpeechAnalyzerStatusResult(code: 3, installedCount: 0, localeInstalled: false)
    }

    let installedLocales = await SpeechTranscriber.installedLocales
    let supportedLocales = await SpeechTranscriber.supportedLocales
    let installedCount = UInt32(clamping: installedLocales.count)

    let requestedNormalized = normalizedLocaleIdentifier(requested)
    var selected: Locale? = supportedLocales.first {
        normalizedLocaleIdentifier($0) == requestedNormalized
    }
    if selected == nil {
        selected = supportedLocales.first { candidate in
            sameLanguage(candidate, requested) && installedLocales.contains { installed in
                normalizedLocaleIdentifier(installed) == normalizedLocaleIdentifier(candidate)
            }
        }
    }
    if selected == nil {
        selected = supportedLocales.first { sameLanguage($0, requested) }
    }

    guard let locale = selected else {
        return SpeechAnalyzerStatusResult(
            code: 3,
            installedCount: installedCount,
            localeInstalled: false
        )
    }

    let localeInstalled = installedLocales.contains { sameLocale($0, locale) }
    if localeInstalled {
        return SpeechAnalyzerStatusResult(
            code: 0,
            installedCount: installedCount,
            localeInstalled: true
        )
    }

    let module = SpeechTranscriber(locale: locale, preset: .transcription)
    let assetStatus = await AssetInventory.status(forModules: [module])
    let code: Int32
    switch assetStatus {
    case .installed:
        code = 0
    case .supported, .downloading:
        code = 1
    case .unsupported:
        code = 3
    @unknown default:
        code = 3
    }
    return SpeechAnalyzerStatusResult(
        code: code,
        installedCount: installedCount,
        localeInstalled: false
    )
}
#endif

@_cdecl("ai_notetaker_speech_analyzer_status")
public func aiNotetakerSpeechAnalyzerStatus(
    _ languagePtr: UnsafePointer<CChar>?,
    _ installedCountOut: UnsafeMutablePointer<UInt32>?,
    _ localeInstalledOut: UnsafeMutablePointer<Bool>?
) -> Int32 {
    installedCountOut?.pointee = 0
    localeInstalledOut?.pointee = false

    #if canImport(Speech)
    if #available(macOS 26.0, *) {
        let requested: Locale
        if let languagePtr {
            let code = String(cString: languagePtr).trimmingCharacters(in: .whitespacesAndNewlines)
            requested = code.isEmpty ? Locale.current : Locale(identifier: code)
        } else {
            requested = Locale.current
        }

        guard let result = runBlockingAsync({ await speechAnalyzerStatus(for: requested) }) else {
            return 3
        }
        installedCountOut?.pointee = result.installedCount
        localeInstalledOut?.pointee = result.localeInstalled
        return result.code
    } else {
        return 2
    }
    #else
    return 2
    #endif
}
