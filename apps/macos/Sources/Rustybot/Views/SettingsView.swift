import RustybotKit
import SwiftUI

struct SettingsView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc

    private enum SettingsTab: Hashable {
        case general, model, prompt, memory, advanced
    }

    @State private var selectedTab: SettingsTab = .general
    @State private var languagePreference: AppLanguagePreference = .system
    @State private var model = ""
    @State private var baseUrl = ""
    @State private var apiKey = ""
    @State private var contextWindow = ""
    @State private var compactAt = 50.0
    @State private var compactTo = 25.0
    @State private var maxTokens = ""
    @State private var reasoningEffort = "low"
    @State private var tokenizer = "auto"
    @State private var customTokenizerPath = ""
    @State private var botName = ""
    @State private var systemPrompt = ""
    @State private var embedder = "fast"
    @State private var showReasoning = true
    @State private var isSaving = false
    @State private var saveMessage: String?
    @State private var modelStatus: String?

    private var appVersion: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
            ?? "1.0-beta"
    }

    var body: some View {
        VStack(spacing: 0) {
            TabView(selection: $selectedTab) {
                general
                    .tabItem { Label(loc.t("General"), systemImage: "gearshape") }
                    .tag(SettingsTab.general)
                modelTab
                    .tabItem { Label(loc.t("Model"), systemImage: "brain") }
                    .tag(SettingsTab.model)
                promptTab
                    .tabItem { Label(loc.t("Prompt"), systemImage: "text.quote") }
                    .tag(SettingsTab.prompt)
                memoryTab
                    .tabItem { Label(loc.t("Memory"), systemImage: "internaldrive") }
                    .tag(SettingsTab.memory)
                advanced
                    .tabItem { Label(loc.t("Advanced"), systemImage: "wrench.and.screwdriver") }
                    .tag(SettingsTab.advanced)
            }

            Divider()

            HStack {
                if let saveMessage {
                    Text(saveMessage).font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button(loc.t("Save Changes")) {
                    Task { await save() }
                }
                .buttonStyle(.borderedProminent)
                .disabled(isSaving || !canSave)
                .keyboardShortcut("s", modifiers: .command)
            }
            .padding(12)
        }
        .onAppear(perform: load)
        .task {
            if app.models == nil {
                await app.refreshModels()
            }
            if app.assets == nil {
                await app.refreshAssets()
            }
        }
        .onChange(of: app.settings?.model) { _, newValue in
            guard let newValue, newValue != model else { return }
            // Do not clobber an unsaved persona or host draft when the
            // catalog menu switches models.
            loadModelFields(preserveProviderDraft: true)
        }
    }

    private var general: some View {
        Form {
            Section(loc.t("Language")) {
                Picker(loc.t("Language"), selection: $languagePreference) {
                    Text(loc.t("System")).tag(AppLanguagePreference.system)
                    Text("English").tag(AppLanguagePreference.en)
                    Text("Français").tag(AppLanguagePreference.fr)
                    Text("Español").tag(AppLanguagePreference.es)
                }
                .onChange(of: languagePreference) { _, newValue in
                    Task { await changeLanguage(newValue) }
                }
                Text(loc.t("Changes apply immediately."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            Section(loc.t("Engine")) {
                if let snapshot = app.snapshot {
                    LabeledContent(loc.t("Version"), value: appVersion)
                    LabeledContent(loc.t("Tenant"), value: snapshot.settings.tenantName)
                    LabeledContent(loc.t("Session"), value: snapshot.settings.activeSessionId ?? "—")
                    LabeledContent(loc.t("Tokenizer"), value: snapshot.tokenizerName)
                    LabeledContent(loc.t("Embedder"), value: snapshot.settings.embedder)
                } else {
                    Text(loc.t("Connecting…")).foregroundStyle(.secondary)
                }
            }

            Section(loc.t("Behaviour")) {
                Toggle(loc.t("Show thinking and tool activity in replies"), isOn: $showReasoning)
            }

            Section(loc.t("Onboarding")) {
                Button(loc.t("Run onboarding again")) {
                    Task {
                        _ = await app.applySettings(.object(["onboarding_complete": .bool(false)]))
                        app.onboardingComplete = false
                    }
                }
            }
        }
        .formStyle(.grouped)
    }

    private var modelTab: some View {
        Form {
            Section(loc.t("Provider")) {
                ProviderHostPicker(baseUrl: $baseUrl)
                TextField(loc.t("Base URL"), text: $baseUrl)
                TextField(loc.t("Model"), text: $model)
                if providerDraftDiffers && app.apiKeySet {
                    Label(
                        loc.t("The stored API key will be sent to this host. Replace it below if it belongs to another provider."),
                        systemImage: "exclamationmark.triangle"
                    )
                    .font(.caption)
                    .foregroundStyle(.orange)
                }

                if providerDraftDiffers {
                    Text(loc.t("Apply & Test to load models for this host."))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else if app.isRefreshingModels {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(loc.t("Loading models…"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                } else if app.effectiveCatalog.isEmpty {
                    Button(loc.t("Refresh models")) {
                        Task { await app.refreshModels() }
                    }
                } else {
                    Menu {
                        ForEach(app.effectiveCatalog) { info in
                            Button {
                                Task { await choose(info) }
                            } label: {
                                Label(
                                    "\(info.id) — \(metadataLine(info))",
                                    systemImage: info.isCurrent ? "checkmark" : "brain"
                                )
                            }
                            .disabled(info.isCurrent || app.isSwitchingModel)
                        }
                        Divider()
                        Button(loc.t("Refresh models")) {
                            Task { await app.refreshModels() }
                        }
                    } label: {
                        Label(
                            chooseModelsLabel(app.effectiveCatalog.count),
                            systemImage: "chevron.up.chevron.down"
                        )
                    }
                    .disabled(app.isSwitchingModel)

                    if let info = app.effectiveCatalog.first(where: { $0.id == model }) {
                        Text(metadataLine(info))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        if info.advertisesTools == false {
                            Label(
                                loc.t("This model does not advertise tool calling; memory tools may be ignored."),
                                systemImage: "exclamationmark.triangle"
                            )
                            .font(.caption)
                            .foregroundStyle(.orange)
                        }
                    }
                }

                if let modelStatus {
                    Text(modelStatus)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if app.modelAppliesNextTurn, let streaming = app.streamingModel {
                    Label(
                        loc.t(
                            "The current reply uses %@; this model applies to the next message.",
                            streaming
                        ),
                        systemImage: "clock"
                    )
                    .font(.caption)
                    .foregroundStyle(.orange)
                }

                HStack {
                    Button(loc.t("Apply & Test")) {
                        Task {
                            await applyProvider()
                            await app.testConnection()
                        }
                    }
                    .disabled(app.isTestingConnection)
                    if app.isTestingConnection {
                        ProgressView().controlSize(.small)
                    }
                    Spacer()
                }
                if let error = app.providerError, !providerDraftDiffers {
                    Text(loc.t("The model provider could not be reached."))
                        .font(.caption)
                        .foregroundStyle(.red)
                        .help(error)
                }
            }

            Section(loc.t("Assistant")) {
                TextField(loc.t("Name"), text: $botName, prompt: Text("Rusty"))
                    .disabled(!app.supportsPersonaSettings)
                    .onChange(of: botName) { _, value in
                        if value.count > botNameLimit {
                            botName = String(value.prefix(botNameLimit))
                        }
                    }
                Text(loc.t("The name appears in the system prompt and the empty-chat welcome."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack {
                    Button(loc.t("Edit system prompt")) {
                        selectedTab = .prompt
                    }
                    .disabled(!app.supportsPersonaSettings)
                    Spacer()
                }
                if !app.supportsPersonaSettings {
                    Label(
                        loc.t("Update the helper to edit the assistant persona."),
                        systemImage: "info.circle"
                    )
                    .font(.caption)
                    .foregroundStyle(.orange)
                }
            }

            Section(loc.t("Tokenizer")) {
                Picker(loc.t("Active tokenizer"), selection: $tokenizer) {
                    ForEach(tokenizerChoices) { choice in
                        Text(choice.label).tag(choice.id)
                    }
                }
                .pickerStyle(.menu)

                if let choice = tokenizerChoices.first(where: { $0.id == tokenizer }) {
                    Text(choice.detail)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    if choice.available == false {
                        Label(
                            loc.t("This tokenizer file is not downloaded; the engine falls back to tiktoken o200k."),
                            systemImage: "exclamationmark.triangle"
                        )
                        .font(.caption)
                        .foregroundStyle(.orange)
                        Button(loc.t("Download this tokenizer")) {
                            app.downloadAssets(weights: false, tokenizers: [choice.id])
                        }
                        .disabled(app.isDownloadingAssets)
                    }
                }

                if tokenizer == "custom" {
                    TextField(loc.t("Path to tokenizer.json"), text: $customTokenizerPath)
                    if !customPathValid {
                        Label(
                            loc.t("Enter the path to a tokenizer.json file."),
                            systemImage: "exclamationmark.triangle"
                        )
                        .font(.caption)
                        .foregroundStyle(.orange)
                    }
                }

                LabeledContent(loc.t("Active"), value: app.activeTokenizerLabel)
                    .help(app.snapshot?.tokenizerName ?? "")
                if app.isTokenizerApproximate {
                    Text(loc.t("Approximate counts; choose a cached family tokenizer for exact counts."))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                HStack {
                    Button(loc.t("Refresh status")) {
                        Task { await app.refreshAssets() }
                    }
                    if app.isDownloadingAssets {
                        ProgressView().controlSize(.small)
                    }
                    Spacer()
                }

                Text(loc.t("`auto` follows the model family. Saved tokenizer changes apply to the next message; token counts are recomputed."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                if app.isStreaming {
                    Label(
                        loc.t("The current reply uses the previous tokenizer."),
                        systemImage: "clock"
                    )
                    .font(.caption)
                    .foregroundStyle(.orange)
                }
            }

            Section(loc.t("Credentials")) {
                SecureField(loc.t("API key"), text: $apiKey)
                HStack {
                    Button(loc.t("Save Key")) {
                        Task {
                            await app.saveApiKey(apiKey)
                            apiKey = ""
                        }
                    }
                    .disabled(apiKey.isEmpty)
                    Button(loc.t("Clear Key")) {
                        Task { await app.clearApiKey() }
                    }
                    Spacer()
                    Text(app.apiKeySet ? loc.t("Stored in Keychain") : loc.t("No key stored"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }

            Section(loc.t("Context")) {
                TextField(loc.t("Context window (tokens)"), text: $contextWindow)
                TextField(loc.t("Max output tokens"), text: $maxTokens)
                Picker(loc.t("Reasoning effort"), selection: $reasoningEffort) {
                    ForEach(["none", "low", "medium", "high", "xhigh", "max"], id: \.self) { effort in
                        Text(loc.t(effort)).tag(effort)
                    }
                }
            }
        }
        .formStyle(.grouped)
    }

    private var promptTab: some View {
        Form {
            Section(loc.t("System prompt")) {
                VStack(alignment: .leading, spacing: 8) {
                    TextEditor(text: $systemPrompt)
                        .font(.body)
                        .frame(minHeight: 300)
                        .textSelection(.enabled)
                        .overlay(
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .strokeBorder(.quaternary)
                        )
                        .disabled(!app.supportsPersonaSettings)

                    HStack(alignment: .firstTextBaseline) {
                        Text(loc.t("Use {bot_name} where the assistant's name should appear."))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Text("\(systemPrompt.count.formatted()) / \(promptLimit.formatted())")
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(systemPrompt.count > promptLimit ? Color.red : Color.secondary)
                    }

                    HStack {
                        Button(loc.t("Reset prompt to default")) {
                            systemPrompt = app.defaultSystemPrompt ?? systemPrompt
                        }
                        .disabled(app.defaultSystemPrompt == nil)
                        Spacer()
                    }

                    if systemPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                       app.supportsPersonaSettings {
                        Label(loc.t("The prompt cannot be empty."), systemImage: "exclamationmark.triangle")
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                    if !app.supportsPersonaSettings {
                        Label(
                            loc.t("Update the helper to edit the assistant persona."),
                            systemImage: "info.circle"
                        )
                        .font(.caption)
                        .foregroundStyle(.orange)
                    }
                    if app.isStreaming {
                        Label(
                            loc.t("The current reply keeps the previous prompt; saved changes apply to the next message."),
                            systemImage: "clock"
                        )
                        .font(.caption)
                        .foregroundStyle(.orange)
                    }
                }
            }

            Section(loc.t("Assistant")) {
                Text(loc.t("The assistant's name is currently %@.", app.botName))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Button(loc.t("Edit name in Model")) {
                    selectedTab = .model
                }
            }
        }
        .formStyle(.grouped)
    }

    private var memoryTab: some View {
        Form {
            Section(loc.t("Embedder")) {
                Picker(loc.t("Embedder"), selection: $embedder) {
                    Text(loc.t("Fast (multilingual E5)")).tag("fast")
                    Text(loc.t("Hash (development)")).tag("hash")
                }
                Text(loc.t("The active tokenizer is selected in the Model tab."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            Section(loc.t("Context compression")) {
                Slider(value: $compactAt, in: 10...90, step: 5) {
                    Text(loc.t("Compact at %@", "\(Int(compactAt))%"))
                }
                Slider(value: $compactTo, in: 5...80, step: 5) {
                    Text(loc.t("Target after compaction %@", "\(Int(compactTo))%"))
                }
                Text(
                    loc.t(
                        "Trigger at %@ tokens; target %@ tokens.",
                        compactAtTokens.formatted(),
                        compactToTokens.formatted()
                    )
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }

            Section(loc.t("Assets")) {
                if let assets = app.assets {
                    ForEach(assets.tokenizers) { asset in
                        HStack {
                            Image(systemName: asset.present ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(asset.present ? Color.green : Color.gray)
                            Text(asset.name)
                            Spacer()
                            Text(ByteCountFormatter.string(fromByteCount: Int64(asset.sizeBytes), countStyle: .file))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    HStack {
                        Image(systemName: assets.weights.present ? "checkmark.circle.fill" : "circle")
                            .foregroundStyle(assets.weights.present ? Color.green : Color.gray)
                        Text(loc.t("Embedding weights"))
                        Spacer()
                        Text(ByteCountFormatter.string(fromByteCount: Int64(assets.weights.sizeBytes), countStyle: .file))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                } else {
                    Text(loc.t("Asset status unavailable.")).foregroundStyle(.secondary)
                }

                HStack {
                    Button(loc.t("Download Tokenizers")) { app.downloadAssets(weights: false) }
                    Button(loc.t("Download Weights")) { app.downloadAssets(weights: true) }
                    if app.isDownloadingAssets {
                        ProgressView().controlSize(.small)
                    }
                    Spacer()
                }
                .disabled(app.isDownloadingAssets)

                if let progress = app.assetProgress {
                    Text(loc.t("%@: %@ %d%%", progress.asset, assetPhaseLabel(progress.phase), Int(progress.percent ?? 0)))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }

            Section(loc.t("Cache")) {
                pathRow(loc.t("Data"), app.snapshot?.resolved.dataDir)
                pathRow(loc.t("Weights"), app.snapshot?.resolved.weightsDir)
                pathRow(loc.t("Tokenizers"), app.snapshot?.resolved.tokenizersDir)
            }
        }
        .formStyle(.grouped)
    }

    private var advanced: some View {
        Form {
            Section(loc.t("Service")) {
                LabeledContent(loc.t("Socket"), value: app.snapshot?.resolved.socketPath ?? "—")
                LabeledContent(loc.t("Settings"), value: app.snapshot?.resolved.settingsPath ?? "—")
                Button(loc.t("Open Logs")) { app.openLogs() }
            }

        }
        .formStyle(.grouped)
    }

    @ViewBuilder
    private func pathRow(_ title: String, _ path: String?) -> some View {
        HStack {
            Text(title).foregroundStyle(.secondary)
            Text(path ?? "—")
                .font(.caption.monospaced())
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer()
            Button(loc.t("Reveal")) {
                if let path { app.reveal(path) }
            }
            .disabled(path == nil)
        }
    }

    private var windowTokens: Int {
        Int(contextWindow) ?? app.settings?.contextWindow ?? 1_048_576
    }

    private var compactAtTokens: Int {
        Int(Double(windowTokens) * compactAt / 100)
    }

    private var compactToTokens: Int {
        Int(Double(windowTokens) * compactTo / 100)
    }

    private var promptLimit: Int {
        app.snapshot?.maxSystemPromptChars ?? 20_000
    }

    private var botNameLimit: Int {
        app.snapshot?.maxBotNameChars ?? 40
    }

    private var customPathValid: Bool {
        !customTokenizerPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// True when the Base URL draft differs from the host the engine has
    /// applied. The visible catalog belongs to the persisted host until the
    /// draft is applied.
    private var providerDraftDiffers: Bool {
        guard let saved = app.settings?.baseUrl else { return false }
        return ProviderPreset.normalize(baseUrl) != ProviderPreset.normalize(saved)
    }

    private var canSave: Bool {
        if app.supportsPersonaSettings {
            let prompt = systemPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !prompt.isEmpty, systemPrompt.count <= promptLimit else { return false }
        }
        if tokenizer == "custom" { return customPathValid }
        return true
    }

    private var tokenizerChoices: [TokenizerChoice] {
        var choices: [TokenizerChoice] = [
            TokenizerChoice(
                id: "auto",
                label: loc.t("Auto (derive from model)"),
                detail: loc.t("Uses the model-family tokenizer when present; otherwise tiktoken o200k."),
                available: nil
            ),
            TokenizerChoice(
                id: "tiktoken:o200k",
                label: loc.t("tiktoken o200k (approximate)"),
                detail: loc.t("Approximate fallback for unknown families."),
                available: true
            ),
            TokenizerChoice(
                id: "tiktoken:cl100k",
                label: loc.t("tiktoken cl100k (approximate)"),
                detail: loc.t("Approximate cl100k fallback."),
                available: true
            ),
            TokenizerChoice(
                id: "char",
                label: loc.t("Characters / 4"),
                detail: loc.t("Fast character-based estimate."),
                available: true
            ),
        ]

        for asset in app.tokenizerAssets {
            let size = ByteCountFormatter.string(
                fromByteCount: Int64(asset.sizeBytes), countStyle: .file
            )
            let name = "\(asset.name) · \(asset.family)"
            choices.append(
                TokenizerChoice(
                    id: asset.name,
                    label: asset.present
                        ? name
                        : loc.t("%@ (not downloaded)", name),
                    detail: asset.present
                        ? loc.t("Downloaded (%@).", size)
                        : loc.t("Not downloaded · %@ expected.", size),
                    available: asset.present
                )
            )
        }

        choices.append(
            TokenizerChoice(
                id: "custom",
                label: loc.t("Custom tokenizer.json path…"),
                detail: customTokenizerPath.isEmpty
                    ? loc.t("Enter a path below.")
                    : customTokenizerPath,
                available: nil
            )
        )

        if tokenizer != "custom",
           !choices.contains(where: { $0.id == tokenizer }) {
            choices.append(
                TokenizerChoice(
                    id: tokenizer,
                    label: loc.t("Current: %@", tokenizer),
                    detail: loc.t("Alias or path set outside the app; the engine will resolve it or fall back."),
                    available: nil
                )
            )
        }
        return choices
    }

    private func metadataLine(_ info: ModelInfo) -> String {
        var parts = [loc.t("%@ context", info.formattedContextWindow)]
        if let size = info.parameterSize { parts.append(size) }
        if let quant = info.quantization { parts.append(quant) }
        var capabilities: [String] = []
        if info.capabilitiesKnown {
            if info.capabilities.tools { capabilities.append(loc.t("tools")) }
            if info.capabilities.thinking { capabilities.append(loc.t("thinking")) }
            if info.capabilities.vision { capabilities.append(loc.t("vision")) }
            if info.capabilities.audio { capabilities.append(loc.t("audio")) }
        }
        if !capabilities.isEmpty {
            parts.append(capabilities.joined(separator: ", "))
        }
        return parts.joined(separator: " · ")
    }

    private func chooseModelsLabel(_ count: Int) -> String {
        loc.t(
            count == 1
                ? "Choose from %@ server model"
                : "Choose from %@ server models",
            "\(count)"
        )
    }

    private func assetPhaseLabel(_ phase: String) -> String {
        switch phase {
        case "started": return loc.t("Started")
        case "downloading": return loc.t("Downloading")
        case "verifying": return loc.t("Verifying")
        case "finished": return loc.t("Finished")
        case "failed": return loc.t("Failed")
        case "skipped": return loc.t("Skipped")
        default: return phase
        }
    }

    private func load() {
        loadModelFields()
        languagePreference = app.languagePreference
        let name = app.settings?.botName?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        botName = name.isEmpty ? app.defaultBotName : name
        let prompt = app.settings?.systemPrompt ?? ""
        systemPrompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? (app.defaultSystemPrompt ?? "")
            : prompt
    }

    private func changeLanguage(_ preference: AppLanguagePreference) async {
        // Keep an unsaved prompt draft in the language being left.
        if let active = app.settings?.systemPrompt,
           !systemPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           systemPrompt != active {
            _ = await app.applySettings(.object(["system_prompt": .string(systemPrompt)]))
        }
        let previous = app.languagePreference
        if await app.setLanguage(preference) {
            load()
        } else {
            languagePreference = previous
        }
    }

    private func loadModelFields(preserveProviderDraft: Bool = false) {
        guard let settings = app.settings else { return }
        if !preserveProviderDraft
            || ProviderPreset.normalize(baseUrl) == ProviderPreset.normalize(settings.baseUrl)
        {
            baseUrl = settings.baseUrl
        }
        model = settings.model
        contextWindow = String(settings.contextWindow)
        compactAt = settings.compactAtRatio * 100
        compactTo = settings.compactToRatio * 100
        maxTokens = String(settings.maxTokens)
        reasoningEffort = settings.reasoningEffort ?? "none"
        loadTokenizer(settings.tokenizer)
        embedder = settings.embedder
        showReasoning = settings.showReasoning
    }

    private func loadTokenizer(_ value: String) {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.contains("/") || trimmed.contains("\\") || trimmed.hasSuffix(".json") {
            tokenizer = "custom"
            customTokenizerPath = trimmed
        } else {
            tokenizer = trimmed.isEmpty ? "auto" : trimmed
            customTokenizerPath = ""
        }
    }

    private func applyProvider() async {
        // Save a typed key first so a cloud host can be probed in one step;
        // mirrors save().
        if !apiKey.isEmpty {
            await app.saveApiKey(apiKey)
            apiKey = ""
        }
        _ = await app.applySettings(.object([
            "model": .string(model),
            "base_url": .string(baseUrl),
        ]))
    }

    /// The catalog is the only model switcher; the chat window has no pill.
    private func choose(_ info: ModelInfo) async {
        guard info.id != app.modelName else { return }
        guard await app.switchModel(info) else { return }
        model = info.id
        if let settings = app.settings {
            contextWindow = String(settings.contextWindow)
            maxTokens = String(settings.maxTokens)
            loadTokenizer(settings.tokenizer)
            reasoningEffort = settings.reasoningEffort ?? "none"
        }
        modelStatus = app.isStreaming
            ? loc.t("Applies to the next message")
            : loc.t("Model switched")
        let current = modelStatus
        try? await Task.sleep(nanoseconds: 2_500_000_000)
        if modelStatus == current { modelStatus = nil }
    }

    private func save() async {
        guard canSave else {
            saveMessage = loc.t("Fix the highlighted fields")
            return
        }
        isSaving = true
        let resolvedTokenizer = tokenizer == "custom"
            ? customTokenizerPath.trimmingCharacters(in: .whitespacesAndNewlines)
            : tokenizer
        var patch: [String: JSONValue] = [
            "model": .string(model),
            "base_url": .string(baseUrl),
            "context_window": .number(Double(contextWindow) ?? Double(windowTokens)),
            "compact_at_ratio": .number(compactAt / 100),
            "compact_to_ratio": .number(compactTo / 100),
            "max_tokens": .number(Double(maxTokens) ?? 4096),
            "tokenizer": .string(resolvedTokenizer),
            "embedder": .string(embedder),
            "show_reasoning": .bool(showReasoning),
            "language": .string(app.languagePreference.effectiveCode),
        ]
        if app.supportsPersonaSettings {
            patch["bot_name"] = .string(botName)
            patch["system_prompt"] = .string(systemPrompt)
        }
        if reasoningEffort == "none" {
            patch["clear_reasoning_effort"] = .bool(true)
        } else {
            patch["reasoning_effort"] = .string(reasoningEffort)
        }
        if !apiKey.isEmpty {
            await app.saveApiKey(apiKey)
            apiKey = ""
        }
        let saved = await app.applySettings(.object(patch))
        saveMessage = saved ? loc.t("Saved") : loc.t("Could not save")
        isSaving = false
        if saved {
            load()
            try? await Task.sleep(nanoseconds: 1_200_000_000)
            saveMessage = nil
        }
    }
}

private struct TokenizerChoice: Identifiable {
    let id: String
    let label: String
    let detail: String
    let available: Bool?
}
