import SwiftUI

struct ChatView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc
    @State private var draft = ComposerDraft()
    @FocusState private var composerFocused: Bool

    private var typography: ChatTypography {
        ChatTypography(scale: app.chatFontScale.scale)
    }

    var body: some View {
        @Bindable var app = app
        VStack(spacing: 0) {
            VStack(spacing: 0) {
                if app.messages.isEmpty {
                    conversationStatus
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ConversationTimelineView()
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }

                ComposerView(
                    draft: draft,
                    isStreaming: app.isStreaming,
                    onSend: { app.send($0) },
                    onStop: { app.stop() },
                    composerFocused: $composerFocused
                )
                .padding(.horizontal, 26)
                .padding(.top, 8)
                .padding(.bottom, 18)
            }
            .font(typography.body)
            .environment(\.chatTypography, typography)
        }
        .background(Color(nsColor: .textBackgroundColor))
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                ContextGauge()
                Button {
                    app.showInspector.toggle()
                } label: {
                    Image(systemName: "sidebar.right")
                }
                .help(loc.t("Toggle Memory Inspector (⌘⇧M)"))

            }
        }
        .inspector(isPresented: $app.showInspector) {
            MemoryInspectorView()
                .inspectorColumnWidth(min: 320, ideal: 380, max: 520)
        }
        .onAppear { composerFocused = true }
    }

    @ViewBuilder
    private var conversationStatus: some View {
        if app.isLoadingConversation {
            HStack {
                Spacer()
                ProgressView(loc.t("Loading conversation…"))
                Spacer()
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if app.conversationLoadFailed {
            VStack(spacing: 12) {
                Text(loc.t("Couldn’t load conversation history."))
                    .foregroundStyle(.secondary)
                Button(loc.t("Retry")) {
                    Task { await app.refreshConversation() }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            EmptyChatView(botName: app.botName) { suggestion in
                draft.text = suggestion
                composerFocused = true
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .padding(.horizontal, 30)
        }
    }
}

struct ContextGauge: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc

    var body: some View {
        if let context = app.messages.last?.context {
            HStack(spacing: 6) {
                ProgressView(value: min(max(context.percent / 100.0, 0), 1))
                    .frame(width: 52)
                Text("\(Int(context.percent.rounded()))%")
                    .font(.caption2)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
            .help(
                loc.t(
                    "Estimated context: %@ / %@ tokens",
                    context.estimatedPromptTokens.formatted(),
                    context.contextWindow.formatted()
                )
            )
            .accessibilityElement(children: .combine)
            .accessibilityLabel(
                loc.t("Context usage %@ percent", "\(Int(context.percent.rounded()))")
            )
        }
    }
}

struct EmptyChatView: View {
    @Environment(\.loc) private var loc
    @Environment(\.chatTypography) private var typography
    let botName: String
    let suggest: (String) -> Void

    private let suggestions = [
        "Remember something about me",
        "What do you remember?",
        "Search my memory for a person",
    ]

    var body: some View {
        VStack(spacing: 18) {
            Image(systemName: "brain.head.profile")
                .font(.system(size: 54, weight: .light))
                .foregroundStyle(.tint)
            Text(loc.t("Talk to %@", botName))
                .font(typography.title2.weight(.semibold))
            Text(
                loc.t(
                    "%@ is a biographer with a long memory. Tell a story, and it will help you map the edges and the gaps.",
                    botName
                )
            )
            .font(typography.body)
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
            .frame(maxWidth: 460)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) { suggestionButtons }
                VStack(spacing: 8) { suggestionButtons }
            }
            .padding(.top, 4)
        }
    }

    @ViewBuilder
    private var suggestionButtons: some View {
        ForEach(suggestions, id: \.self) { suggestion in
            Button {
                suggest(loc.t(suggestion))
            } label: {
                Text(loc.t(suggestion))
                    .font(typography.body)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
        }
    }
}

struct ComposerView: View {
    @Environment(\.loc) private var loc
    @Environment(\.chatTypography) private var typography
    @Bindable var draft: ComposerDraft
    let isStreaming: Bool
    let onSend: (String) -> Void
    let onStop: () -> Void
    @FocusState.Binding var composerFocused: Bool

    private var canSend: Bool {
        !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var editorHeight: CGFloat {
        let lines = min(max(draft.text.components(separatedBy: "\n").count, 1), 8)
        return CGFloat(lines) * typography.lineHeight + typography.editorChrome
    }

    private func submit() {
        guard canSend, !isStreaming else { return }
        let message = draft.text
        draft.text = ""
        onSend(message)
    }

    var body: some View {
        HStack(alignment: .bottom, spacing: 10) {
            ZStack(alignment: .topLeading) {
                if draft.text.isEmpty {
                    Text(loc.t("Message Rustybot…"))
                        .font(typography.body)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, typography.placeholderHorizontalInset)
                        .padding(.vertical, typography.placeholderVerticalInset)
                        .allowsHitTesting(false)
                }

                TextEditor(text: $draft.text)
                    .scrollContentBackground(.hidden)
                    .scrollIndicators(.never)
                    .font(typography.body)
                    .padding(.horizontal, typography.composerHorizontalInset)
                    .padding(.vertical, typography.composerVerticalInset)
                    .frame(height: editorHeight)
                    .textSelection(.enabled)
                    .focused($composerFocused)
                    .accessibilityLabel(loc.t("Message"))
                    .onKeyPress(.return, phases: .down) { press in
                        // Shift-Return inserts a newline at the cursor; plain
                        // Return sends (⌘↩ also sends).
                        if press.modifiers.contains(.shift) {
                            return .ignored
                        }
                        submit()
                        return .handled
                    }
            }
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .strokeBorder(.quaternary.opacity(0.6))
            )

            if isStreaming {
                Button(action: onStop) {
                    Image(systemName: "stop.fill")
                        .frame(width: 22, height: 22)
                }
                .buttonStyle(.borderedProminent)
                .tint(.red)
                .keyboardShortcut(".", modifiers: .command)
                .help(loc.t("Stop response (⌘.)"))
            } else {
                Button(action: submit) {
                    Image(systemName: "arrow.up")
                        .frame(width: 22, height: 22)
                }
                .buttonStyle(.borderedProminent)
                .disabled(!canSend)
                .keyboardShortcut(.return, modifiers: .command)
                .help(loc.t("Send (⌘↩)"))
            }
        }
    }
}
