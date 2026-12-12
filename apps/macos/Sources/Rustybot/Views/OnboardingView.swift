import RustybotKit
import SwiftUI

struct OnboardingView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc

    @State private var model = "beam:cloud"
    @State private var baseUrl = "http://localhost:11434/v1"
    @State private var apiKey = ""
    @State private var finishing = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                HStack(alignment: .top, spacing: 16) {
                    Image(systemName: "brain.head.profile")
                        .font(.system(size: 46, weight: .light))
                        .foregroundStyle(.tint)
                    VStack(alignment: .leading, spacing: 6) {
                        Text(loc.t("Welcome to Rustybot"))
                            .font(.largeTitle.weight(.bold))
                        Text(loc.t("A long-lived assistant with a memory you can inspect."))
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.bottom, 4)

                SectionCard(loc.t("Model provider")) {
                    ProviderHostPicker(baseUrl: $baseUrl)
                    TextField(loc.t("Base URL"), text: $baseUrl)
                        .textFieldStyle(.roundedBorder)
                    TextField(loc.t("Model"), text: $model)
                        .textFieldStyle(.roundedBorder)
                    SecureField(loc.t("API key (optional for local servers)"), text: $apiKey)
                        .textFieldStyle(.roundedBorder)
                    if providerDraftDiffers && app.apiKeySet {
                        Label(
                            loc.t("The stored API key will be sent to this host. Replace it below if it belongs to another provider."),
                            systemImage: "exclamationmark.triangle"
                        )
                        .font(.caption)
                        .foregroundStyle(.orange)
                    }
                    HStack(spacing: 10) {
                        Button(loc.t("Apply & Test")) {
                            Task {
                                if !apiKey.isEmpty {
                                    await app.saveApiKey(apiKey)
                                    apiKey = ""
                                }
                                _ = await app.applySettings(.object([
                                    "model": .string(model),
                                    "base_url": .string(baseUrl),
                                ]))
                                await app.testConnection()
                            }
                        }
                        if app.isTestingConnection {
                            ProgressView().controlSize(.small)
                        }
                        Spacer()
                        if let error = app.providerError, !providerDraftDiffers {
                            Text(loc.t("The model provider could not be reached."))
                                .font(.caption)
                                .foregroundStyle(.red)
                                .lineLimit(2)
                                .help(error)
                        }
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
                                    model = info.id
                                } label: {
                                    Label(
                                        "\(info.id) — \(metadataLine(info))",
                                        systemImage: info.isCurrent ? "checkmark" : "brain"
                                    )
                                }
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
                }

                SectionCard(loc.t("Memory assets")) {
                    if let assets = app.assets {
                        HStack(spacing: 8) {
                            Image(systemName: assets.weights.present ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(assets.weights.present ? Color.green : Color.gray)
                            Text(loc.t("Embedding weights (multilingual E5)"))
                            Spacer()
                            Text(ByteCountFormatter.string(fromByteCount: Int64(assets.weights.sizeBytes), countStyle: .file))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        let missing = assets.tokenizers.filter { !$0.present }
                        HStack(spacing: 8) {
                            Image(systemName: missing.isEmpty ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(missing.isEmpty ? Color.green : Color.gray)
                            Text(
                                missing.isEmpty
                                    ? loc.t("Tokenizers cached")
                                    : loc.t("%@ tokenizers missing", "\(missing.count)")
                            )
                            Spacer()
                        }
                    } else {
                        Text(loc.t("Checking assets…")).foregroundStyle(.secondary)
                    }

                    HStack(spacing: 10) {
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

                    Text(loc.t("You can start with the hash fallback; semantic search improves once the weights are present."))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                SectionCard(loc.t("Where things live")) {
                    Text(loc.t("Memories and settings live in ~/.rustybot. Model weights and tokenizers stay in the same cache, and your API key is stored in the macOS Keychain — never in the database or logs."))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }

                HStack {
                    Spacer()
                    Button(loc.t("Start chatting")) {
                        Task { await finish() }
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .disabled(finishing)
                }
            }
            .padding(36)
            .frame(maxWidth: 760, alignment: .leading)
        }
        .onAppear(perform: load)
    }

    private func load() {
        guard let settings = app.settings else { return }
        model = settings.model
        baseUrl = settings.baseUrl
    }

    /// True when the Base URL draft differs from the applied host; the visible
    /// catalog belongs to the persisted host until the draft is applied.
    private var providerDraftDiffers: Bool {
        guard let saved = app.settings?.baseUrl else { return false }
        return ProviderPreset.normalize(baseUrl) != ProviderPreset.normalize(saved)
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

    private func finish() async {
        finishing = true
        if !apiKey.isEmpty {
            await app.saveApiKey(apiKey)
        }
        var patch: [String: JSONValue] = [
            "model": .string(model),
            "base_url": .string(baseUrl),
            "language": .string(app.languagePreference.effectiveCode),
            "onboarding_complete": .bool(true),
        ]
        if !providerDraftDiffers,
           let info = app.effectiveCatalog.first(where: { $0.id == model })
        {
            if info.contextWindow > 0 {
                patch["context_window"] = .number(Double(info.contextWindow))
            }
            patch["tokenizer"] = .string("auto")
            if info.advertisesThinking == false {
                patch["clear_reasoning_effort"] = .bool(true)
            }
        }
        _ = await app.applySettings(.object(patch))
        await app.completeOnboarding()
        finishing = false
    }
}

private struct SectionCard<Content: View>: View {
    let title: String
    let content: Content

    init(_ title: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).font(.headline)
            content
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Theme.cardBackground, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(.quaternary.opacity(0.5))
        )
    }
}
