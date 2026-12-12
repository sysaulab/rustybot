import AppKit
import Foundation
import Observation
import RustybotKit

@MainActor
@Observable
final class AppState {
    enum Connection: Equatable {
        case starting
        case ready
        case failed(String)
    }

    var connection: Connection = .starting
    var connectionError: String?
    var snapshot: SettingsSnapshot?

    var persistedMessages: [ChatItem] = []
    var liveMessages: [ChatItem] = []
    var messages: [ChatItem] { persistedMessages + liveMessages }
    var isStreaming = false
    var isThinking = false
    var activeTurnId: String?
    var banner: String?

    var showInspector = false
    var inspectorTab: InspectorTab = .search
    var searchQuery = ""
    var searchMode = "focused"
    var searchResults: [MemoryHit] = []
    var isSearching = false
    var selectedNode: MemoryNodeResponse?
    var eras: ListErasResponse?
    var scratchpad: ScratchpadResponse = .empty
    var stats: StatsResponse?
    var assets: AssetsStatus?
    var isDownloadingAssets = false
    var assetProgress: AssetProgress?

    var onboardingComplete = false
    var models: ModelsResponse?
    var providerModels: [String] = []
    var providerError: String?
    var isTestingConnection = false
    var isRefreshingModels = false
    var isSwitchingModel = false
    var streamingModel: String?

    var conversationEntries: [ConversationEntry] = []
    var hasOlderMessages = false
    var isLoadingOlder = false
    var isLoadingConversation = false
    var conversationLoadFailed = false

    var languagePreference: AppLanguagePreference
    var chatFontScale: ChatFontScale

    private enum ConversationPageSize {
        static let initial = 30
        static let older = 40
        /// Larger window used only to find the overlap with the loaded
        /// timeline after a turn; it does not backfill older pages.
        static let refresh = 100
    }

    private let client = ServiceClient()
    private let helper = ServiceProcess()
    private var oldestConversation: ConversationCursor?
    private var conversationRefreshGeneration = 0
    private var isStarting = false

    // Streamed deltas are buffered and applied at a bounded cadence. Applying
    // every token rebuilt the whole reply's attributed string and layout.
    @ObservationIgnored private var pendingAssistantText = ""
    @ObservationIgnored private var pendingReasoningText = ""
    @ObservationIgnored private var flushTask: Task<Void, Never>?
    @ObservationIgnored private var flushGeneration = 0
    @ObservationIgnored private var activeAssistantId: UUID?

    init() {
        let raw = UserDefaults.standard.string(forKey: "rustybot.languagePreference") ?? "system"
        languagePreference = AppLanguagePreference(rawValue: raw) ?? .system
        chatFontScale = ChatFontScale(
            level: UserDefaults.standard.integer(forKey: ChatFontScale.storageKey)
        )
    }

    var effectiveLanguageCode: String { languagePreference.effectiveCode }

    func t(_ key: String, _ args: CVarArg...) -> String {
        Localizer(language: effectiveLanguageCode).t(key, arguments: args)
    }

    var settings: Settings? { snapshot?.settings }
    var tokenizerName: String { snapshot?.tokenizerName ?? "—" }
    var modelName: String { snapshot?.settings.model ?? "—" }
    var apiKeySet: Bool { snapshot?.apiKeySet ?? false }

    var botName: String {
        let trimmed = settings?.botName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmed.isEmpty { return trimmed }
        return defaultBotName
    }

    var defaultBotName: String {
        let fallback = snapshot?.defaultBotName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return fallback.isEmpty ? "Rusty" : fallback
    }

    var defaultSystemPrompt: String? { snapshot?.defaultSystemPrompt }

    var supportsPersonaSettings: Bool {
        snapshot?.defaultSystemPrompt != nil || settings?.systemPrompt != nil
    }

    var tokenizerAssets: [TokenizerAssetStatus] {
        if let assets, !assets.tokenizers.isEmpty { return assets.tokenizers }
        return models?.tokenizers ?? []
    }

    var activeTokenizerLabel: String {
        let name = tokenizerName
        guard let slash = name.lastIndex(of: "/") else { return name }
        return String(name[name.index(after: slash)...])
    }

    var isTokenizerApproximate: Bool {
        let name = tokenizerName.lowercased()
        return name.contains("o200k") || name.contains("cl100k")
    }

    var catalog: [ModelInfo] { models?.catalog ?? [] }

    /// Falls back to a single entry when an older helper does not send a catalog.
    var effectiveCatalog: [ModelInfo] {
        if !catalog.isEmpty { return catalog }
        guard let settings else { return [] }
        return [
            ModelInfo(
                id: settings.model,
                contextWindow: settings.contextWindow,
                source: "current",
                isCurrent: true
            )
        ]
    }

    var selectedModelInfo: ModelInfo? {
        effectiveCatalog.first { $0.id == modelName }
    }

    /// A reply is still streaming on the previous model after a switch.
    var modelAppliesNextTurn: Bool {
        isStreaming && streamingModel != nil && streamingModel != modelName
    }

    func start() async {
        if case .ready = connection { return }
        guard !isStarting else { return }
        isStarting = true
        defer { isStarting = false }
        connection = .starting
        connectionError = nil
        do {
            try await connectOrLaunch()
            let _: PingResult = try await client.request("ping", as: PingResult.self)
            await refreshSnapshot()
            onboardingComplete = snapshot?.settings.onboardingComplete ?? false
            if let key = KeychainStore.load() {
                let params: JSONValue = .object(["api_key": .string(key)])
                _ = try? await client.request("set_api_key", params: params, as: JSONValue.self)
            }
            if let currentLanguage = snapshot?.settings.language,
               currentLanguage != effectiveLanguageCode {
                _ = await applySettings(.object([
                    "language": .string(effectiveLanguageCode)
                ]))
            }
            // Load the first page before publishing `.ready`, so ChatView is
            // created with content and can anchor itself at the bottom.
            await refreshConversation()
            connection = .ready
            await refreshInspector()
            // Populate the Settings model list without delaying startup.
            Task { await refreshModels() }
        } catch {
            let message = localizedError(error)
            connection = .failed(message)
            connectionError = message
        }
    }

    func retryConnection() async {
        await start()
    }

    private func connectOrLaunch() async throws {
        let path = socketPath()
        if (try? await client.connect(path: path)) != nil {
            return
        }
        let fake = ProcessInfo.processInfo.environment["RUSTYBOT_FAKE"] == "1"
        try helper.startIfNeeded(fake: fake)
        for _ in 0..<120 {
            try? await Task.sleep(nanoseconds: 100_000_000)
            if (try? await client.connect(path: path)) != nil {
                return
            }
        }
        throw ServiceClientError.server(
            code: nil,
            message: "The engine helper did not start. Check ~/.rustybot/logs/helper.log."
        )
    }

    private func socketPath() -> String {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".rustybot/run/rustybot.sock").path
    }

    // MARK: - Chat

    func send(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isStreaming else { return }
        cancelPendingFlush()
        pendingAssistantText.removeAll(keepingCapacity: true)
        pendingReasoningText.removeAll(keepingCapacity: true)
        liveMessages = [
            ChatItem(role: .user, text: trimmed),
            ChatItem(role: .assistant, text: "", isStreaming: true),
        ]
        let assistantId = liveMessages[1].id
        activeAssistantId = assistantId
        isStreaming = true
        isThinking = true
        streamingModel = modelName
        var params: [String: JSONValue] = ["message": .string(trimmed)]
        if let sessionId = settings?.activeSessionId {
            params["session_id"] = .string(sessionId)
        }
        let stream = client.stream("chat", params: .object(params))
        Task {
            var streamFailed = false
            do {
                for try await envelope in stream {
                    await handle(envelope, assistantId: assistantId)
                }
            } catch {
                streamFailed = true
                flushPendingNow(assistantId: assistantId)
                update(assistantId) {
                    $0.errorMessage = localizedError(error)
                    $0.isStreaming = false
                }
            }
            // A stream that ends without a terminal event still has to show
            // any buffered tail before the live items are refreshed.
            flushPendingNow(assistantId: assistantId)
            isThinking = false
            activeTurnId = nil
            streamingModel = nil
            if streamFailed {
                isStreaming = false
            } else {
                // Keep the turn disabled through the refresh so a new send
                // cannot race with clearing the live items.
                let refreshed = await refreshConversation()
                if refreshed { liveMessages = [] }
                isStreaming = false
            }
            activeAssistantId = nil
            await refreshInspector()
        }
    }

    func stop() {
        flushPendingNow(assistantId: activeAssistantId)
        guard let turnId = activeTurnId else { return }
        Task {
            _ = try? await client.request(
                "cancel",
                params: .object(["turn_id": .string(turnId)]),
                as: JSONValue.self
            )
        }
    }

    private func handle(_ envelope: ServiceEnvelope, assistantId: UUID) async {
        if envelope.event == "finished" || envelope.event == "cancelled" {
            flushPendingNow(assistantId: assistantId)
            if let data = envelope.data, let summary = try? data.decode(RunSummary.self) {
                update(assistantId) {
                    $0.usage = summary.lastUsage
                    $0.context = summary.context
                    $0.model = summary.model
                    $0.cancelled = summary.cancelled
                    $0.finishReason = summary.finishReason
                    if $0.text.isEmpty, let answer = summary.finalAnswer {
                        $0.text = answer
                    }
                    $0.isStreaming = false
                }
            } else {
                update(assistantId) { $0.isStreaming = false }
            }
            return
        }

        guard envelope.event == "agent_event",
              let data = envelope.data,
              let event = try? data.decode(AgentEventData.self) else {
            return
        }

        switch event.type {
        case "started":
            activeTurnId = event.turnId
        case "assistant_delta":
            if isThinking { isThinking = false }
            if let text = event.text {
                enqueueAssistantDelta(text, assistantId: assistantId)
            }
        case "reasoning_delta":
            if let text = event.text {
                enqueueReasoningDelta(text, assistantId: assistantId)
            }
        case "tool_call_started":
            let activity = ToolActivity(
                id: event.callId ?? UUID().uuidString,
                name: event.name ?? "tool",
                arguments: event.arguments?.prettyString ?? "",
                state: .running
            )
            update(assistantId) { $0.toolActivities.append(activity) }
        case "tool_call_finished":
            update(assistantId) {
                guard let index = $0.toolActivities.firstIndex(where: { $0.id == event.callId }) else {
                    return
                }
                $0.toolActivities[index].state = (event.ok ?? false) ? .succeeded : .failed
                $0.toolActivities[index].result = event.result?.prettyString
                $0.toolActivities[index].durationMs = event.durationMs
            }
        case "scratchpad_changed":
            scratchpad = ScratchpadResponse(
                version: event.version ?? 0,
                tokenCount: event.tokenCount ?? 0,
                budgetTokens: event.budgetTokens ?? 1000,
                sections: event.sections ?? [:],
                render: event.render ?? "",
                updatedAtMs: 0
            )
        case "usage":
            if let usage = event.usage {
                update(assistantId) { $0.usage = usage }
            }
            if let context = event.context {
                update(assistantId) { $0.context = context }
            }
        case "assistant_message":
            // This event carries the canonical text for the iteration; flush
            // anything buffered so reasoning/late text is not lost.
            flushPendingNow(assistantId: assistantId)
            if let content = event.content {
                update(assistantId) { $0.text = content }
            }
        case "error":
            flushPendingNow(assistantId: assistantId)
            update(assistantId) {
                $0.errorMessage = localizedError(code: event.code, message: event.message)
                $0.isStreaming = false
            }
        default:
            break
        }
    }

    private func update(_ id: UUID, _ mutate: (inout ChatItem) -> Void) {
        if let index = liveMessages.firstIndex(where: { $0.id == id }) {
            mutate(&liveMessages[index])
            return
        }
        if let index = persistedMessages.firstIndex(where: { $0.id == id }) {
            mutate(&persistedMessages[index])
        }
    }

    // MARK: - Streamed delta coalescing

    /// Each flush re-parses and re-lays out the whole reply, so the interval
    /// grows with the reply length to keep the work per second bounded.
    private var flushIntervalNanoseconds: UInt64 {
        let textChars = (liveMessages.last?.text.count ?? 0) + pendingAssistantText.count
        let reasoningChars = (liveMessages.last?.reasoning.count ?? 0) + pendingReasoningText.count
        switch max(textChars, reasoningChars) {
        case ..<4_000: return 50_000_000
        case ..<16_000: return 100_000_000
        case ..<48_000: return 200_000_000
        default: return 250_000_000
        }
    }

    private func enqueueAssistantDelta(_ text: String, assistantId: UUID) {
        guard !text.isEmpty else { return }
        pendingAssistantText += text
        scheduleFlush(assistantId: assistantId)
    }

    private func enqueueReasoningDelta(_ text: String, assistantId: UUID) {
        guard !text.isEmpty else { return }
        pendingReasoningText += text
        scheduleFlush(assistantId: assistantId)
    }

    private func scheduleFlush(assistantId: UUID) {
        activeAssistantId = assistantId
        guard flushTask == nil else { return }
        let generation = flushGeneration
        let interval = flushIntervalNanoseconds
        flushTask = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: interval)
            guard let self, generation == self.flushGeneration else { return }
            guard !Task.isCancelled else {
                self.flushTask = nil
                return
            }
            self.flushPending(assistantId: assistantId)
            self.flushTask = nil
        }
    }

    private func cancelPendingFlush() {
        flushGeneration &+= 1
        flushTask?.cancel()
        flushTask = nil
    }

    private func flushPendingNow(assistantId: UUID?) {
        cancelPendingFlush()
        flushPending(assistantId: assistantId)
    }

    private func flushPending(assistantId: UUID?) {
        let text = pendingAssistantText
        let reasoning = pendingReasoningText
        pendingAssistantText.removeAll(keepingCapacity: true)
        pendingReasoningText.removeAll(keepingCapacity: true)
        guard let assistantId, !text.isEmpty || !reasoning.isEmpty else { return }
        update(assistantId) {
            $0.text += text
            $0.reasoning += reasoning
        }
    }

    // MARK: - Sessions / continuous conversation

    func refreshSnapshot() async {
        if let snapshot: SettingsSnapshot = try? await client.request("settings", as: SettingsSnapshot.self) {
            self.snapshot = snapshot
            onboardingComplete = snapshot.settings.onboardingComplete
        }
    }

    /// Latest page of the merged, tenant-wide conversation timeline.
    @discardableResult
    func refreshConversation() async -> Bool {
        conversationRefreshGeneration += 1
        let generation = conversationRefreshGeneration
        let firstLoad = conversationEntries.isEmpty

        isLoadingConversation = true
        conversationLoadFailed = false
        defer {
            if generation == conversationRefreshGeneration {
                isLoadingConversation = false
            }
        }

        let limit = firstLoad ? ConversationPageSize.initial : ConversationPageSize.refresh
        let params: JSONValue = .object(["limit": .number(Double(limit))])
        guard let page: ConversationPage = try? await client.request(
            "conversation", params: params, as: ConversationPage.self
        ) else {
            if generation == conversationRefreshGeneration {
                conversationLoadFailed = true
            }
            return false
        }
        // A newer refresh superseded this one; do not apply an older snapshot.
        guard generation == conversationRefreshGeneration else { return false }

        if conversationEntries.isEmpty {
            conversationEntries = page.entries
            hasOlderMessages = page.hasMore
            oldestConversation = page.oldest
        } else if !mergeNewestConversationPage(page) {
            // The refresh window no longer overlaps the loaded timeline (a
            // burst larger than the window). Reset rather than leave a gap.
            conversationEntries = page.entries
            hasOlderMessages = page.hasMore
            oldestConversation = page.oldest
        }
        persistedMessages = mapConversation(conversationEntries)
        return true
    }

    /// Appends only entries newer than the currently loaded newest entry.
    /// Returns false when the page does not overlap the loaded timeline.
    private func mergeNewestConversationPage(_ page: ConversationPage) -> Bool {
        guard let lastLoaded = conversationEntries.last?.id,
              let index = page.entries.lastIndex(where: { $0.id == lastLoaded }) else {
            return false
        }
        let additions = page.entries[(index + 1)...]
        if !additions.isEmpty {
            conversationEntries.append(contentsOf: additions)
        }
        // `hasOlderMessages` and `oldestConversation` are intentionally
        // untouched: newer entries cannot create or remove unloaded older
        // pages. If the beginning had been reached, it stays reached.
        return true
    }

    /// Lazy-load one older page. The caller restores the visible anchor.
    @discardableResult
    func loadOlderConversation() async -> Bool {
        guard hasOlderMessages, !isLoadingOlder, !isLoadingConversation, !isStreaming,
              let cursor = oldestConversation else { return false }
        isLoadingOlder = true
        defer { isLoadingOlder = false }
        let before: JSONValue = .object([
            "created_at_ms": .number(Double(cursor.createdAtMs)),
            "session_id": .string(cursor.sessionId),
            "seq": .number(Double(cursor.seq)),
        ])
        let params: JSONValue = .object([
            "limit": .number(Double(ConversationPageSize.older)),
            "before": before,
        ])
        guard let page: ConversationPage = try? await client.request(
            "conversation", params: params, as: ConversationPage.self
        ) else { return false }
        let existing = Set(conversationEntries.map { $0.id })
        let older = page.entries.filter { !existing.contains($0.id) }
        guard !older.isEmpty else {
            // Nothing new (for example a page of duplicates); stop rather
            // than re-request the same cursor forever.
            hasOlderMessages = false
            return false
        }
        conversationEntries = older + conversationEntries
        hasOlderMessages = page.hasMore
        oldestConversation = page.oldest ?? cursor
        persistedMessages = mapConversation(conversationEntries)
        return true
    }

    private func conversationKey(_ entry: ConversationEntry) -> String {
        "\(entry.sessionId)-\(entry.seq)"
    }

    private func mapConversation(_ entries: [ConversationEntry]) -> [ChatItem] {
        var items: [ChatItem] = []
        var currentAssistant: [String: Int] = [:]

        for item in entries {
            let entry = item.entry
            let session = item.sessionId
            switch entry.role {
            case "user":
                items.append(
                    ChatItem(
                        id: stableID(for: item),
                        role: .user,
                        text: entry.content ?? ""
                    )
                )
                currentAssistant[session] = nil

            case "tool":
                let activity = ToolActivity(
                    id: entry.callId ?? UUID().uuidString,
                    name: entry.name ?? "tool",
                    arguments: entry.arguments?.prettyString ?? "",
                    result: entry.result?.prettyString,
                    state: (entry.ok ?? false) ? .succeeded : .failed,
                    durationMs: entry.durationMs
                )
                if let index = currentAssistant[session] {
                    items[index].toolActivities.append(activity)
                } else {
                    // The transcript writes tools before the final assistant
                    // entry; hold a placeholder until that entry arrives.
                    items.append(
                        ChatItem(
                            id: stableID(for: item),
                            role: .assistant,
                            text: "",
                            toolActivities: [activity]
                        )
                    )
                    currentAssistant[session] = items.count - 1
                }

            case "assistant":
                let index: Int
                if let current = currentAssistant[session] {
                    index = current
                } else {
                    items.append(
                        ChatItem(
                            id: stableID(for: item),
                            role: .assistant,
                            text: ""
                        )
                    )
                    index = items.count - 1
                    currentAssistant[session] = index
                }
                items[index].id = stableID(for: item)
                items[index].text = entry.content ?? ""
                items[index].reasoning = entry.reasoning ?? ""
                items[index].usage = entry.usage
                items[index].model = entry.model
                items[index].finishReason = entry.finishReason
                items[index].cancelled = entry.cancelled ?? false

            case "compaction":
                // Automatic context compaction is internal; the transcript is
                // complete, so the continuous view stays uninterrupted.
                continue

            case "error":
                let message = localizedError(code: entry.code, message: entry.message)
                if let index = currentAssistant[session] {
                    items[index].errorMessage = message
                } else {
                    items.append(
                        ChatItem(
                            id: stableID(for: item),
                            role: .assistant,
                            text: "",
                            errorMessage: message
                        )
                    )
                }

            default:
                break
            }
        }
        return items
    }

    private func stableID(for entry: ConversationEntry) -> UUID {
        if let raw = entry.entry.id, let uuid = UUID(uuidString: raw) {
            return uuid
        }
        var hash: UInt64 = 1_469_598_103_934_665_603
        for byte in conversationKey(entry).utf8 {
            hash ^= UInt64(byte)
            hash &*= 1_099_511_628_211
        }
        let hex = String(
            format: "%016llx%016llx",
            hash,
            hash ^ 0x9e37_79b9_7f4a_7c15
        )
        let formatted = "\(hex.prefix(8))-\(hex.dropFirst(8).prefix(4))-\(hex.dropFirst(12).prefix(4))-\(hex.dropFirst(16).prefix(4))-\(hex.dropFirst(20))"
        return UUID(uuidString: formatted) ?? UUID()
    }

    // MARK: - Memory inspector

    func refreshAssets() async {
        if let status: AssetsStatus = try? await client.request(
            "assets_status", as: AssetsStatus.self
        ) {
            assets = status
        }
    }

    func refreshInspector() async {
        if let pad: ScratchpadResponse = try? await client.request(
            "scratchpad", as: ScratchpadResponse.self
        ) {
            scratchpad = pad
        }
        let eraParams: JSONValue = .object(["include_timeline": .bool(true)])
        if let eras: ListErasResponse = try? await client.request(
            "list_eras", params: eraParams, as: ListErasResponse.self
        ) {
            self.eras = eras
        }
        if let stats: StatsResponse = try? await client.request(
            "stats", as: StatsResponse.self
        ) {
            self.stats = stats
        }
        if let assets: AssetsStatus = try? await client.request(
            "assets_status", as: AssetsStatus.self
        ) {
            self.assets = assets
        }
        if searchResults.isEmpty {
            await searchMemory(query: "")
        }
    }

    func searchMemory(query: String) async {
        isSearching = true
        var params: [String: JSONValue] = [
            "query": .string(query),
            "limit": .number(30),
        ]
        if !searchMode.isEmpty {
            params["mode"] = .string(searchMode)
        }
        if let response: MemorySearchResponse = try? await client.request(
            "memory_search", params: .object(params), as: MemorySearchResponse.self
        ) {
            searchResults = response.results
        }
        isSearching = false
    }

    func openNode(_ id: String) async {
        let params: JSONValue = .object([
            "node_id": .string(id),
            "neighbor_limit": .number(32),
        ])
        if let response: MemoryNodeResponse = try? await client.request(
            "memory_node", params: params, as: MemoryNodeResponse.self
        ) {
            selectedNode = response
        }
    }

    // MARK: - Settings / assets

    func applySettings(_ patch: JSONValue) async -> Bool {
        do {
            let snapshot: SettingsSnapshot = try await client.request(
                "update_settings", params: patch, as: SettingsSnapshot.self
            )
            self.snapshot = snapshot
            onboardingComplete = snapshot.settings.onboardingComplete
            if patch["model"] != nil || patch["base_url"] != nil {
                await refreshModels()
            }
            await refreshInspector()
            return true
        } catch {
            banner = localizedError(error)
            return false
        }
    }

    /// Applies a language preference immediately. The UI re-renders from the
    /// preference; the engine switches to the effective language's saved prompt.
    func setLanguage(_ preference: AppLanguagePreference) async -> Bool {
        let old = languagePreference
        languagePreference = preference
        UserDefaults.standard.set(preference.rawValue, forKey: "rustybot.languagePreference")
        let effective = preference.effectiveCode
        if snapshot?.settings.language == effective {
            return true
        }
        let saved = await applySettings(.object(["language": .string(effective)]))
        if !saved {
            languagePreference = old
            UserDefaults.standard.set(old.rawValue, forKey: "rustybot.languagePreference")
        }
        return saved
    }

    func increaseChatFontSize() {
        setChatFontLevel(chatFontScale.level + 1)
    }

    func decreaseChatFontSize() {
        setChatFontLevel(chatFontScale.level - 1)
    }

    func resetChatFontSize() {
        setChatFontLevel(ChatFontScale.defaultLevel)
    }

    private func setChatFontLevel(_ level: Int) {
        let next = ChatFontScale(level: level)
        guard next != chatFontScale else { return }
        chatFontScale = next
        UserDefaults.standard.set(next.level, forKey: ChatFontScale.storageKey)
    }

    func localizedError(_ error: Error) -> String {
        if let client = error as? ServiceClientError {
            switch client {
            case .notConnected:
                return t("The engine helper is not connected.")
            case .connectionClosed:
                return t("The engine helper closed the connection.")
            case .timeout:
                return t("The engine helper did not respond in time.")
            case .invalidResponse:
                return t("The engine helper returned an invalid response.")
            case .server(let code, let message):
                if let key = errorKey(for: code) {
                    return t(key)
                }
                if message.localizedCaseInsensitiveContains("did not start") {
                    return t("The engine helper did not start. Check the logs.")
                }
                return t("Could not connect to the engine helper.")
            }
        }
        return error.localizedDescription
    }

    func localizedError(code: String?, message: String?) -> String {
        if let key = errorKey(for: code) {
            return t(key)
        }
        return message ?? t("Something went wrong inside the engine.")
    }

    private func errorKey(for code: String?) -> String? {
        switch code {
        case "bad_request": return "The app sent a request the engine could not read."
        case "unknown_method": return "The app requested an unsupported action."
        case "invalid_params": return "The engine rejected the settings."
        case "not_found": return "The requested item was not found."
        case "busy": return "A response is already in progress."
        case "llm_error": return "The model provider returned an error."
        case "llm_http": return "The model provider rejected the request."
        case "llm_timeout": return "The model provider timed out."
        case "llm_auth": return "The model provider rejected the API key."
        case "llm_stream": return "The response stream was interrupted."
        case "store_error": return "The memory database could not complete the request."
        case "asset_error": return "A memory asset could not be downloaded or read."
        case "restart_required": return "Restart Rustybot to apply this change."
        case "internal": return "Something went wrong inside the engine."
        default: return nil
        }
    }

    func saveApiKey(_ key: String) async {
        guard !key.isEmpty else { return }
        KeychainStore.save(key)
        let params: JSONValue = .object(["api_key": .string(key)])
        _ = try? await client.request("set_api_key", params: params, as: JSONValue.self)
        await refreshSnapshot()
    }

    func clearApiKey() async {
        KeychainStore.delete()
        _ = await applySettings(.object(["clear_api_key": .bool(true)]))
    }

    func testConnection() async {
        isTestingConnection = true
        defer { isTestingConnection = false }
        await refreshModels(probe: true)
    }

    func refreshModels(probe: Bool = true) async {
        isRefreshingModels = true
        defer { isRefreshingModels = false }
        let params: JSONValue = .object(["probe": .bool(probe)])
        do {
            let response: ModelsResponse = try await client.request(
                "models", params: params, as: ModelsResponse.self
            )
            models = response
            providerModels = response.providerModels
            providerError = response.providerError
        } catch {
            providerError = localizedError(error)
        }
    }

    /// Settings/Onboarding only. The engine applies the switch on the next
    /// turn; an in-flight reply keeps its model. No tokenizer is sent, so the
    /// engine resets registry tokenizers to `auto` while preserving `char`,
    /// `tiktoken:*`, and custom paths.
    func switchModel(_ info: ModelInfo) async -> Bool {
        guard info.id != modelName else { return true }
        isSwitchingModel = true
        defer { isSwitchingModel = false }
        var patch: [String: JSONValue] = ["model": .string(info.id)]
        if info.contextWindow > 0 {
            patch["context_window"] = .number(Double(info.contextWindow))
            let currentMax = Int(settings?.maxTokens ?? 4096)
            let ceiling = max(1, info.contextWindow - 1024)
            if currentMax > ceiling {
                patch["max_tokens"] = .number(Double(ceiling))
            }
        }
        if info.advertisesThinking == false {
            // Known not to support thinking; do not send an effort it rejects.
            patch["clear_reasoning_effort"] = .bool(true)
        }
        return await applySettings(.object(patch))
    }

    func downloadAssets(weights: Bool, tokenizers: [String]? = nil) {
        guard !isDownloadingAssets else { return }
        isDownloadingAssets = true
        assetProgress = nil
        let tokenizerValue: JSONValue = tokenizers.map { values in
            .array(values.map { .string($0) })
        } ?? .null
        let params: JSONValue = .object([
            "tokenizers": tokenizerValue,
            "weights": .bool(weights),
        ])
        Task {
            let stream = client.stream("download_assets", params: params)
            do {
                for try await envelope in stream {
                    if envelope.event == "asset_progress",
                       let data = envelope.data,
                       let progress = try? data.decode(AssetProgress.self) {
                        assetProgress = progress
                    } else if envelope.event == "finished",
                              let data = envelope.data,
                              let status = try? data.decode(AssetsStatus.self) {
                        assets = status
                    }
                }
            } catch {
                banner = localizedError(error)
            }
            isDownloadingAssets = false
            await refreshInspector()
        }
    }

    func completeOnboarding() async {
        _ = await applySettings(.object(["onboarding_complete": .bool(true)]))
        onboardingComplete = true
    }

    func openLogs() {
        guard let path = snapshot?.resolved.logsDir else { return }
        NSWorkspace.shared.open(URL(fileURLWithPath: path))
    }

    func reveal(_ path: String) {
        NSWorkspace.shared.selectFile(nil, inFileViewerRootedAtPath: path)
    }
}
