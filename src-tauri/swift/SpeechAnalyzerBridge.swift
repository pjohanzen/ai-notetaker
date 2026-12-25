import AVFoundation
import CoreMedia
import Foundation

#if canImport(Speech)
import Speech
#endif

private struct SpeechBridgeError: Error, LocalizedError, Sendable {
    let message: String

    init(_ message: String) {
        self.message = message
    }

    var errorDescription: String? {
        message
    }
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

private func writeCString(
    _ text: String,
    to buffer: UnsafeMutablePointer<CChar>?,
    capacity: Int32
) {
    guard let buffer, capacity > 0 else {
        return
    }
    let limit = Int(capacity) - 1
    let bytes = Array(text.utf8.prefix(limit))
    for (index, byte) in bytes.enumerated() {
        buffer[index] = CChar(bitPattern: byte)
    }
    buffer[bytes.count] = 0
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

private func parseRequestedLocale(_ languagePtr: UnsafePointer<CChar>?) -> Locale {
    guard let languagePtr else {
        return Locale.current
    }
    let code = String(cString: languagePtr).trimmingCharacters(in: .whitespacesAndNewlines)
    return code.isEmpty ? Locale.current : Locale(identifier: code)
}

private struct RawPointerContext: @unchecked Sendable {
    let pointer: UnsafeMutableRawPointer?
}

public typealias SpeechResultCallback = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<CChar>?,
    Double,
    Double,
    Int32
) -> Void

#if canImport(Speech)

private struct SpeechAnalyzerStatusResult: Sendable {
    let code: Int32
    let installedCount: UInt32
    let localeInstalled: Bool
}

private func selectSupportedLocale(
    for requested: Locale,
    supported: [Locale],
    installed: [Locale]
) -> Locale? {
    let requestedNormalized = normalizedLocaleIdentifier(requested)
    if let exact = supported.first(where: { normalizedLocaleIdentifier($0) == requestedNormalized }) {
        return exact
    }
    if let installedMatch = supported.first(where: { candidate in
        sameLanguage(candidate, requested)
            && installed.contains { sameLocale($0, candidate) }
    }) {
        return installedMatch
    }
    return supported.first { sameLanguage($0, requested) }
}

@available(macOS 26.0, *)
private func speechAnalyzerStatus(for requested: Locale) async -> SpeechAnalyzerStatusResult {
    guard SpeechTranscriber.isAvailable else {
        return SpeechAnalyzerStatusResult(code: 3, installedCount: 0, localeInstalled: false)
    }

    let installedLocales = await SpeechTranscriber.installedLocales
    let supportedLocales = await SpeechTranscriber.supportedLocales
    let installedCount = UInt32(clamping: installedLocales.count)

    guard let locale = selectSupportedLocale(
        for: requested,
        supported: supportedLocales,
        installed: installedLocales
    ) else {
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

@available(macOS 26.0, *)
private func installSpeechAsset(for requested: Locale) async -> Result<Void, SpeechBridgeError> {
    guard SpeechTranscriber.isAvailable else {
        return .failure(SpeechBridgeError("Apple Speech is not available on this Mac."))
    }

    let supportedLocales = await SpeechTranscriber.supportedLocales
    let installedLocales = await SpeechTranscriber.installedLocales
    guard let locale = selectSupportedLocale(
        for: requested,
        supported: supportedLocales,
        installed: installedLocales
    ) else {
        return .failure(
            SpeechBridgeError("Apple Speech does not support this language on this Mac.")
        )
    }

    let transcriber = SpeechTranscriber(locale: locale, preset: .transcription)
    let assetStatus = await AssetInventory.status(forModules: [transcriber])
    if assetStatus == .installed || installedLocales.contains(where: { sameLocale($0, locale) }) {
        return .success(())
    }

    switch assetStatus {
    case .unsupported:
        return .failure(
            SpeechBridgeError("Apple Speech does not support this language on this Mac.")
        )
    case .supported, .downloading, .installed:
        break
    @unknown default:
        break
    }

    do {
        let reservedLocales = await AssetInventory.reservedLocales
        if !reservedLocales.contains(where: { sameLocale($0, locale) }) {
            let didReserve = try await AssetInventory.reserve(locale: locale)
            if !didReserve {
                return .failure(
                    SpeechBridgeError(
                        "Apple Speech could not reserve this language for download."
                    )
                )
            }
        }
        if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
            try await request.downloadAndInstall()
        }
    } catch {
        return .failure(
            SpeechBridgeError(
                "Could not install the Apple Speech model: \(error.localizedDescription)"
            )
        )
    }

    let updatedStatus = await AssetInventory.status(forModules: [transcriber])
    let updatedInstalled = await SpeechTranscriber.installedLocales
    if updatedStatus == .installed || updatedInstalled.contains(where: { sameLocale($0, locale) }) {
        return .success(())
    }
    return .failure(
        SpeechBridgeError("The Apple Speech model did not finish installing. Try again in Settings.")
    )
}

@available(macOS 26.0, *)
private struct BackpressuredAnalyzerInputSequence: AsyncSequence, Sendable {
    typealias Element = AnalyzerInput
    let stream: AsyncStream<AnalyzerInput>
    let onConsume: @Sendable () -> Void

    struct AsyncIterator: AsyncIteratorProtocol {
        var iterator: AsyncStream<AnalyzerInput>.AsyncIterator
        let onConsume: @Sendable () -> Void

        mutating func next() async -> AnalyzerInput? {
            guard let element = await iterator.next() else {
                return nil
            }
            onConsume()
            return element
        }
    }

    func makeAsyncIterator() -> AsyncIterator {
        AsyncIterator(iterator: stream.makeAsyncIterator(), onConsume: onConsume)
    }
}

@available(macOS 26.0, *)
private enum SpeechStreamRegistry {
    private static let lock = NSLock()
    private static var sessions: [UInt: SpeechStreamSession] = [:]
    private static var nextID: UInt = 1

    static func insert(_ session: SpeechStreamSession) -> UInt {
        lock.lock()
        defer { lock.unlock() }
        var id = nextID
        while id == 0 || sessions[id] != nil {
            id &+= 1
        }
        nextID = id &+ 1
        sessions[id] = session
        return id
    }

    static func session(for handle: UnsafeMutableRawPointer) -> SpeechStreamSession? {
        let id = UInt(bitPattern: UnsafeRawPointer(handle))
        lock.lock()
        defer { lock.unlock() }
        return sessions[id]
    }

    static func remove(_ handle: UnsafeMutableRawPointer) -> SpeechStreamSession? {
        let id = UInt(bitPattern: UnsafeRawPointer(handle))
        lock.lock()
        defer { lock.unlock() }
        return sessions.removeValue(forKey: id)
    }
}

@available(macOS 26.0, *)
private final class SpeechStreamSession: @unchecked Sendable {
    /// Around ten seconds of 100 ms push buffers, enough to decouple disk reads from analysis
    /// without letting the analyzer input stream grow with the recording.
    private static let maximumPendingBuffers = 100

    private let analyzer: SpeechAnalyzer
    private let transcriber: SpeechTranscriber
    private let continuation: AsyncStream<AnalyzerInput>.Continuation
    private let converter: AVAudioConverter
    private let inputFormat: AVAudioFormat
    private let outputFormat: AVAudioFormat
    private let callbackContext: UnsafeMutableRawPointer?
    private let onResult: SpeechResultCallback

    private let lock = NSCondition()
    private var resultsTask: Task<Void, Never>?
    private var stopped = false
    private var finishing = false
    private var finished = false
    private var pendingBuffers = 0
    private var asyncError: String?

    init(
        analyzer: SpeechAnalyzer,
        transcriber: SpeechTranscriber,
        continuation: AsyncStream<AnalyzerInput>.Continuation,
        converter: AVAudioConverter,
        inputFormat: AVAudioFormat,
        outputFormat: AVAudioFormat,
        context: UnsafeMutableRawPointer?,
        onResult: SpeechResultCallback
    ) {
        self.analyzer = analyzer
        self.transcriber = transcriber
        self.continuation = continuation
        self.converter = converter
        self.inputFormat = inputFormat
        self.outputFormat = outputFormat
        self.callbackContext = context
        self.onResult = onResult
    }

    private func locked<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }

    func start(inputStream: AsyncStream<AnalyzerInput>) async throws {
        let task = Task { [self] in
            await consumeResults()
        }
        let isStopped = locked {
            resultsTask = task
            return stopped
        }
        if isStopped {
            task.cancel()
            throw SpeechBridgeError("Apple Speech stream was cancelled.")
        }
        let inputSequence = BackpressuredAnalyzerInputSequence(
            stream: inputStream,
            onConsume: { [weak self] in
                self?.releasePendingBuffer()
            }
        )
        do {
            try await analyzer.start(inputSequence: inputSequence)
        } catch {
            task.cancel()
            throw SpeechBridgeError(
                "Could not start Apple Speech analysis: \(error.localizedDescription)"
            )
        }
    }

    private func releasePendingBuffer() {
        lock.lock()
        pendingBuffers = max(0, pendingBuffers - 1)
        lock.broadcast()
        lock.unlock()
    }

    private func reservePendingBuffer() throws {
        lock.lock()
        defer { lock.unlock() }
        while true {
            if stopped || finishing || finished {
                throw SpeechBridgeError("Apple Speech is no longer accepting audio.")
            }
            if pendingBuffers < Self.maximumPendingBuffers {
                pendingBuffers += 1
                return
            }
            lock.wait()
        }
    }

    func push(samples: UnsafePointer<Int16>, count: Int) throws {
        guard count > 0 else {
            return
        }
        lock.lock()
        let isStopped = stopped || finishing || finished
        lock.unlock()
        if isStopped {
            throw SpeechBridgeError("Apple Speech is no longer accepting audio.")
        }

        let frameCount = AVAudioFrameCount(count)
        guard let inputBuffer = AVAudioPCMBuffer(
            pcmFormat: inputFormat,
            frameCapacity: frameCount
        ) else {
            throw SpeechBridgeError("Could not allocate an audio buffer for Apple Speech.")
        }
        inputBuffer.frameLength = frameCount
        guard let channel = inputBuffer.int16ChannelData?[0] else {
            throw SpeechBridgeError("Could not access the audio buffer for Apple Speech.")
        }
        for index in 0..<count {
            channel[index] = samples[index]
        }

        let ratio = outputFormat.sampleRate / inputFormat.sampleRate
        let capacity = AVAudioFrameCount(max(256, Int(ceil(Double(count) * ratio)) + 256))
        guard let outputBuffer = AVAudioPCMBuffer(
            pcmFormat: outputFormat,
            frameCapacity: capacity
        ) else {
            throw SpeechBridgeError("Could not allocate converted audio for Apple Speech.")
        }

        var conversionError: NSError?
        var suppliedInput = false
        let status = converter.convert(to: outputBuffer, error: &conversionError) {
            _, inputStatus in
            if suppliedInput {
                inputStatus.pointee = .noDataNow
                return nil
            }
            suppliedInput = true
            inputStatus.pointee = .haveData
            return inputBuffer
        }
        switch status {
        case .haveData, .inputRanDry:
            guard outputBuffer.frameLength > 0 else {
                return
            }
        case .endOfStream:
            return
        case .error:
            throw SpeechBridgeError(
                "Could not convert audio for Apple Speech: \(conversionError?.localizedDescription ?? "unknown error")"
            )
        @unknown default:
            throw SpeechBridgeError("Could not convert audio for Apple Speech.")
        }

        try reservePendingBuffer()
        var queued = false
        defer {
            if !queued {
                releasePendingBuffer()
            }
        }
        let yieldResult = continuation.yield(AnalyzerInput(buffer: outputBuffer))
        switch yieldResult {
        case .enqueued:
            queued = true
        case .dropped:
            throw SpeechBridgeError("Apple Speech dropped an audio buffer.")
        case .terminated:
            throw SpeechBridgeError("Apple Speech input stream ended unexpectedly.")
        @unknown default:
            throw SpeechBridgeError("Apple Speech input stream ended unexpectedly.")
        }
    }

    func finish() async throws {
        let state: (alreadyEnded: Bool, task: Task<Void, Never>?) = locked {
            if stopped || finishing || finished {
                return (true, nil)
            }
            finishing = true
            lock.broadcast()
            return (false, resultsTask)
        }
        guard !state.alreadyEnded else {
            throw SpeechBridgeError("Apple Speech stream has already ended.")
        }
        let task = state.task

        continuation.finish()
        do {
            try await analyzer.finalizeAndFinishThroughEndOfInput()
        } catch {
            task?.cancel()
            if let task {
                await task.value
            }
            locked {
                finished = true
            }
            throw SpeechBridgeError(
                "Apple Speech could not finish transcription: \(error.localizedDescription)"
            )
        }
        if let task {
            await task.value
        }
        let error: String? = locked {
            let current = asyncError
            finished = true
            return current
        }
        if let error {
            throw SpeechBridgeError(error)
        }
    }

    func cancel() {
        let state: (wasStopped: Bool, task: Task<Void, Never>?, wasFinished: Bool, wasFinishing: Bool)
            = locked {
            if stopped {
                lock.broadcast()
                return (true, nil, finished, finishing)
            }
            stopped = true
            lock.broadcast()
            let task = resultsTask
            resultsTask = nil
            return (false, task, finished, finishing)
        }
        if state.wasStopped {
            return
        }

        continuation.finish()
        state.task?.cancel()
        if state.wasFinished || state.wasFinishing {
            return
        }
        Task { [self] in
            await analyzer.cancelAndFinishNow()
            if let task = state.task {
                await task.value
            }
        }
    }

    private func consumeResults() async {
        do {
            for try await result in transcriber.results {
                if Task.isCancelled {
                    break
                }
                let text = String(result.text.characters)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                if text.isEmpty {
                    continue
                }
                let startSeconds = finiteSeconds(result.range.start)
                let durationSeconds = max(0.0, finiteSeconds(result.range.duration))
                emit(
                    text: text,
                    startSeconds: startSeconds,
                    durationSeconds: durationSeconds,
                    isFinal: result.isFinal
                )
            }
        } catch {
            if !Task.isCancelled {
                recordError("Apple Speech transcription failed: \(error.localizedDescription)")
            }
        }
    }

    private func emit(
        text: String,
        startSeconds: Double,
        durationSeconds: Double,
        isFinal: Bool
    ) {
        lock.lock()
        defer { lock.unlock() }
        if stopped {
            return
        }
        guard let callbackContext else {
            return
        }
        text.withCString { pointer in
            onResult(
                callbackContext,
                pointer,
                startSeconds,
                durationSeconds,
                isFinal ? 1 : 0
            )
        }
    }

    private func recordError(_ message: String) {
        lock.lock()
        if !stopped && asyncError == nil {
            asyncError = message
        }
        lock.unlock()
    }
}

@available(macOS 26.0, *)
private func finiteSeconds(_ time: CMTime) -> Double {
    let value = CMTimeGetSeconds(time)
    if !value.isFinite || value < 0 {
        return 0
    }
    return value
}

@available(macOS 26.0, *)
private func makeSpeechStreamSession(
    for requested: Locale,
    terms: [String],
    context: UnsafeMutableRawPointer?,
    onResult: @escaping SpeechResultCallback
) async -> Result<SpeechStreamSession, SpeechBridgeError> {
    guard SpeechTranscriber.isAvailable else {
        return .failure(SpeechBridgeError("Apple Speech is not available on this Mac."))
    }

    let supportedLocales = await SpeechTranscriber.supportedLocales
    let installedLocales = await SpeechTranscriber.installedLocales
    guard let locale = selectSupportedLocale(
        for: requested,
        supported: supportedLocales,
        installed: installedLocales
    ) else {
        return .failure(
            SpeechBridgeError("Apple Speech does not support this language on this Mac.")
        )
    }

    do {
        let transcriber = SpeechTranscriber(
            locale: locale,
            transcriptionOptions: [],
            reportingOptions: [.volatileResults],
            attributeOptions: [.audioTimeRange]
        )
        let assetStatus = await AssetInventory.status(forModules: [transcriber])
        let localeInstalled = installedLocales.contains { sameLocale($0, locale) }
        guard assetStatus == .installed || localeInstalled else {
            return .failure(
                SpeechBridgeError("Download the Apple Speech model for this language in Settings.")
            )
        }

        let analyzer = SpeechAnalyzer(modules: [transcriber])
        let analysisContext = AnalysisContext()
        if !terms.isEmpty {
            analysisContext.contextualStrings[.general] = terms
        }
        try await analyzer.setContext(analysisContext)

        guard let outputFormat = await SpeechAnalyzer.bestAvailableAudioFormat(
            compatibleWith: [transcriber]
        ) else {
            return .failure(
                SpeechBridgeError("Apple Speech has no compatible audio format on this Mac.")
            )
        }
        guard let inputFormat = AVAudioFormat(
            commonFormat: .pcmFormatInt16,
            sampleRate: 16_000,
            channels: 1,
            interleaved: true
        ) else {
            return .failure(
                SpeechBridgeError("Could not create the 16 kHz audio format for Apple Speech.")
            )
        }
        guard let converter = AVAudioConverter(from: inputFormat, to: outputFormat) else {
            return .failure(
                SpeechBridgeError("Could not prepare audio conversion for Apple Speech.")
            )
        }
        converter.primeMethod = .none

        try await analyzer.prepareToAnalyze(in: outputFormat)
        let (inputStream, continuation) = AsyncStream<AnalyzerInput>.makeStream()
        let session = SpeechStreamSession(
            analyzer: analyzer,
            transcriber: transcriber,
            continuation: continuation,
            converter: converter,
            inputFormat: inputFormat,
            outputFormat: outputFormat,
            context: context,
            onResult: onResult
        )
        try await session.start(inputStream: inputStream)
        return .success(session)
    } catch let error as SpeechBridgeError {
        return .failure(error)
    } catch {
        return .failure(
            SpeechBridgeError("Could not start Apple Speech: \(error.localizedDescription)")
        )
    }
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
        let requested = parseRequestedLocale(languagePtr)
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

@_cdecl("ai_notetaker_speech_analyzer_install_asset")
public func aiNotetakerSpeechAnalyzerInstallAsset(
    _ languagePtr: UnsafePointer<CChar>?,
    _ errorBuffer: UnsafeMutablePointer<CChar>?,
    _ errorBufferLength: Int32
) -> Int32 {
    #if canImport(Speech)
    if #available(macOS 26.0, *) {
        let requested = parseRequestedLocale(languagePtr)
        guard let outcome = runBlockingAsync({ await installSpeechAsset(for: requested) }) else {
            writeCString(
                "Apple Speech model installation stopped unexpectedly.",
                to: errorBuffer,
                capacity: errorBufferLength
            )
            return 1
        }
        switch outcome {
        case .success:
            return 0
        case .failure(let error):
            writeCString(error.message, to: errorBuffer, capacity: errorBufferLength)
            return 1
        }
    } else {
        writeCString(
            "Apple Speech requires macOS 26 or later.",
            to: errorBuffer,
            capacity: errorBufferLength
        )
        return 2
    }
    #else
    writeCString(
        "Apple Speech is not available on this Mac.",
        to: errorBuffer,
        capacity: errorBufferLength
    )
    return 3
    #endif
}

@_cdecl("ai_notetaker_speech_analyzer_stream_start")
public func aiNotetakerSpeechAnalyzerStreamStart(
    _ languagePtr: UnsafePointer<CChar>?,
    _ termsPtr: UnsafePointer<UnsafePointer<CChar>?>?,
    _ termCount: Int32,
    _ context: UnsafeMutableRawPointer?,
    _ onResult: SpeechResultCallback?,
    _ errorBuffer: UnsafeMutablePointer<CChar>?,
    _ errorBufferLength: Int32
) -> UnsafeMutableRawPointer? {
    #if canImport(Speech)
    if #available(macOS 26.0, *) {
        guard let onResult else {
            writeCString(
                "Apple Speech stream callback is missing.",
                to: errorBuffer,
                capacity: errorBufferLength
            )
            return nil
        }
        let requested = parseRequestedLocale(languagePtr)
        var collectedTerms: [String] = []
        if let termsPtr, termCount > 0 {
            for index in 0..<Int(termCount) {
                guard let termPtr = termsPtr[index] else {
                    continue
                }
                let term = String(cString: termPtr)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                if !term.isEmpty {
                    collectedTerms.append(term)
                }
            }
        }
        let terms = collectedTerms
        let contextBox = RawPointerContext(pointer: context)
        guard let outcome = runBlockingAsync({ [requested, terms, contextBox, onResult] in
            await makeSpeechStreamSession(
            for: requested,
            terms: terms,
            context: contextBox.pointer,
            onResult: onResult
        )
        }) else {
            writeCString(
                "Apple Speech session setup stopped unexpectedly.",
                to: errorBuffer,
                capacity: errorBufferLength
            )
            return nil
        }
        switch outcome {
        case .success(let session):
            let id = SpeechStreamRegistry.insert(session)
            return UnsafeMutableRawPointer(bitPattern: id)
        case .failure(let error):
            writeCString(error.message, to: errorBuffer, capacity: errorBufferLength)
            return nil
        }
    } else {
        writeCString(
            "Apple Speech requires macOS 26 or later.",
            to: errorBuffer,
            capacity: errorBufferLength
        )
        return nil
    }
    #else
    writeCString(
        "Apple Speech is not available on this Mac.",
        to: errorBuffer,
        capacity: errorBufferLength
    )
    return nil
    #endif
}

@_cdecl("ai_notetaker_speech_analyzer_stream_push")
public func aiNotetakerSpeechAnalyzerStreamPush(
    _ handle: UnsafeMutableRawPointer?,
    _ samples: UnsafePointer<Int16>?,
    _ sampleCount: Int32,
    _ errorBuffer: UnsafeMutablePointer<CChar>?,
    _ errorBufferLength: Int32
) -> Int32 {
    #if canImport(Speech)
    if #available(macOS 26.0, *) {
        guard let handle else {
            writeCString(
                "Apple Speech session is missing.",
                to: errorBuffer,
                capacity: errorBufferLength
            )
            return 1
        }
        guard let samples, sampleCount > 0 else {
            return 0
        }
        guard let session = SpeechStreamRegistry.session(for: handle) else {
            writeCString(
                "Apple Speech session is no longer available.",
                to: errorBuffer,
                capacity: errorBufferLength
            )
            return 1
        }
        do {
            try session.push(samples: samples, count: Int(sampleCount))
            return 0
        } catch {
            writeCString(error.localizedDescription, to: errorBuffer, capacity: errorBufferLength)
            return 1
        }
    } else {
        writeCString(
            "Apple Speech requires macOS 26 or later.",
            to: errorBuffer,
            capacity: errorBufferLength
        )
        return 1
    }
    #else
    writeCString(
        "Apple Speech is not available on this Mac.",
        to: errorBuffer,
        capacity: errorBufferLength
    )
    return 1
    #endif
}

@_cdecl("ai_notetaker_speech_analyzer_stream_finish")
public func aiNotetakerSpeechAnalyzerStreamFinish(
    _ handle: UnsafeMutableRawPointer?,
    _ errorBuffer: UnsafeMutablePointer<CChar>?,
    _ errorBufferLength: Int32
) -> Int32 {
    #if canImport(Speech)
    if #available(macOS 26.0, *) {
        guard let handle else {
            writeCString(
                "Apple Speech session is missing.",
                to: errorBuffer,
                capacity: errorBufferLength
            )
            return 1
        }
        guard let session = SpeechStreamRegistry.session(for: handle) else {
            writeCString(
                "Apple Speech session is no longer available.",
                to: errorBuffer,
                capacity: errorBufferLength
            )
            return 1
        }
        guard let outcome = runBlockingAsync({ () -> Result<Void, SpeechBridgeError> in
            do {
                try await session.finish()
                return .success(())
            } catch let error as SpeechBridgeError {
                return .failure(error)
            } catch {
                return .failure(SpeechBridgeError(error.localizedDescription))
            }
        }) else {
            writeCString(
                "Apple Speech could not finish transcription.",
                to: errorBuffer,
                capacity: errorBufferLength
            )
            return 1
        }
        switch outcome {
        case .success:
            return 0
        case .failure(let error):
            writeCString(error.message, to: errorBuffer, capacity: errorBufferLength)
            return 1
        }
    } else {
        writeCString(
            "Apple Speech requires macOS 26 or later.",
            to: errorBuffer,
            capacity: errorBufferLength
        )
        return 1
    }
    #else
    writeCString(
        "Apple Speech is not available on this Mac.",
        to: errorBuffer,
        capacity: errorBufferLength
    )
    return 1
    #endif
}

@_cdecl("ai_notetaker_speech_analyzer_stream_cancel")
public func aiNotetakerSpeechAnalyzerStreamCancel(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else {
        return
    }
    #if canImport(Speech)
    if #available(macOS 26.0, *) {
        if let session = SpeechStreamRegistry.remove(handle) {
            session.cancel()
        }
    }
    #endif
}
