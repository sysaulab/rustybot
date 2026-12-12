import SwiftUI

/// The paged conversation timeline.
///
/// It is deliberately a plain `VStack` inside the `ScrollView`: paging keeps
/// the list small, and lazy stacks make `scrollTo` unreliable when rows have
/// not been realized yet (which produced blank/mid-list windows).
struct ConversationTimelineView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc
    @Environment(\.chatTypography) private var typography

    private static let bottomAnchor = "chat.bottom"
    private static let topLoadDistance: CGFloat = 160
    private static let topRearmDistance: CGFloat = 360
    private static let bottomReattachDistance: CGFloat = 48
    private static let bottomDetachDistance: CGFloat = 240

    @State private var scrollOffset: CGFloat = 0
    @State private var lastMetrics: ScrollMetrics?
    @State private var topTriggerArmed = false
    @State private var followsBottom = true

    private var showsProcess: Bool {
        app.settings?.showReasoning ?? true
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    if app.hasOlderMessages || app.isLoadingOlder {
                        olderHeader(proxy: proxy)
                    }

                    ForEach(app.messages) { item in
                        MessageView(
                            item: item,
                            showsProcess: showsProcess,
                            typography: typography,
                            loc: loc
                        )
                        .equatable()
                        .id(item.id)
                    }

                    Color.clear
                        .frame(maxWidth: .infinity)
                        .frame(height: 1)
                        .id(Self.bottomAnchor)
                }
                .padding(.horizontal, 30)
                .padding(.vertical, 26)
            }
            .scrollIndicators(.never)
            .defaultScrollAnchor(followsBottom ? .bottom : nil)
            .modifier(
                ChatScrollMetricsModifier { metrics in
                    handleScrollMetrics(metrics, proxy: proxy)
                }
            )
            .onChange(of: lastMessageSignal) { old, new in
                guard new.id != nil else { return }
                if old.id != new.id {
                    if !app.liveMessages.isEmpty {
                        followsBottom = true
                        scrollToBottom(proxy)
                    } else if followsBottom {
                        scrollToBottom(proxy)
                    }
                } else if followsBottom {
                    scrollToBottom(proxy)
                }
            }
            .onChange(of: app.hasOlderMessages) { _, _ in
                evaluateTopTrigger(proxy: proxy)
            }
            .onChange(of: app.isLoadingOlder) { _, loading in
                if !loading { evaluateTopTrigger(proxy: proxy) }
            }
            .onChange(of: app.isLoadingConversation) { _, loading in
                if !loading { evaluateTopTrigger(proxy: proxy) }
            }
            .onChange(of: app.isStreaming) { _, streaming in
                if !streaming {
                    if let lastMetrics {
                        updateFollowsState(lastMetrics)
                    }
                    evaluateTopTrigger(proxy: proxy)
                }
            }
            .onChange(of: typography) { _, _ in
                guard followsBottom else { return }
                Task { @MainActor in
                    await Task.yield()
                    scrollToBottom(proxy)
                }
            }
            .onAppear {
                Task { @MainActor in
                    await Task.yield()
                    scrollToBottom(proxy)
                    // macOS window restoration can reapply the previous
                    // scroll offset after the first layout. Pin to the
                    // newest content once more after the window settles.
                    try? await Task.sleep(nanoseconds: 250_000_000)
                    scrollToBottom(proxy)
                }
            }
        }
    }

    // MARK: - Older messages

    @ViewBuilder
    private func olderHeader(proxy: ScrollViewProxy) -> some View {
        ZStack {
            if app.isLoadingOlder {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel(loc.t("Loading older messages…"))
            } else if app.hasOlderMessages && !topTriggerArmed {
                Button(loc.t("Load earlier messages")) {
                    // The user asked to see the older content, so leave the
                    // viewport where it is instead of compensating.
                    followsBottom = false
                    loadOlder(preservePosition: false, proxy: proxy)
                }
                .buttonStyle(.link)
                .font(typography.caption)
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: 30)
    }

    private func evaluateTopTrigger(proxy: ScrollViewProxy) {
        guard topTriggerArmed,
              scrollOffset < Self.topLoadDistance,
              app.hasOlderMessages,
              !app.isLoadingOlder,
              !app.isLoadingConversation,
              !app.isStreaming,
              !app.messages.isEmpty else { return }

        topTriggerArmed = false
        loadOlder(preservePosition: true, proxy: proxy)
    }

    private func loadOlder(preservePosition: Bool, proxy: ScrollViewProxy) {
        let anchor = preservePosition ? app.persistedMessages.first?.id : nil
        Task { @MainActor in
            let loaded = await app.loadOlderConversation()
            guard loaded, let anchor else { return }
            // Let the prepended entries reach layout before restoring the
            // oldest visible row to the top of the viewport.
            await Task.yield()
            var transaction = Transaction()
            transaction.disablesAnimations = true
            withTransaction(transaction) {
                proxy.scrollTo(anchor, anchor: .top)
            }
        }
    }

    // MARK: - Scroll metrics

    private func handleScrollMetrics(_ metrics: ScrollMetrics, proxy: ScrollViewProxy) {
        scrollOffset = metrics.offsetY
        lastMetrics = metrics
        updateFollowsState(metrics)
        if metrics.offsetY > Self.topRearmDistance {
            topTriggerArmed = true
        }
        evaluateTopTrigger(proxy: proxy)
    }

    private func updateFollowsState(_ metrics: ScrollMetrics) {
        // While a reply streams, content growth must not be mistaken for the
        // user scrolling away. Sending a message sets `followsBottom = true`
        // and every streamed change scrolls back down.
        guard !app.isStreaming, metrics.containerHeight > 0 else { return }
        let distance = metrics.contentHeight - (metrics.offsetY + metrics.containerHeight)
        if distance < Self.bottomReattachDistance {
            followsBottom = true
        } else if distance > Self.bottomDetachDistance {
            followsBottom = false
        }
    }

    private func scrollToBottom(_ proxy: ScrollViewProxy) {
        guard !app.messages.isEmpty else { return }
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            proxy.scrollTo(Self.bottomAnchor, anchor: .bottom)
        }
    }

    private var lastMessageSignal: LastMessageSignal {
        guard let last = app.messages.last else {
            return LastMessageSignal(
                id: nil,
                textCount: 0,
                reasoningCount: 0,
                toolCount: 0,
                errorLength: 0,
                isStreaming: false
            )
        }
        return LastMessageSignal(
            id: last.id,
            textCount: last.text.count,
            reasoningCount: last.reasoning.count,
            toolCount: last.toolActivities.count,
            errorLength: last.errorMessage?.count ?? 0,
            isStreaming: last.isStreaming
        )
    }
}

private struct LastMessageSignal: Equatable {
    let id: UUID?
    let textCount: Int
    let reasoningCount: Int
    let toolCount: Int
    let errorLength: Int
    let isStreaming: Bool
}

private struct ScrollMetrics: Equatable {
    var offsetY: CGFloat
    var contentHeight: CGFloat
    var containerHeight: CGFloat
}

/// `onScrollGeometryChange` is macOS 15+, but the app targets macOS 14.
/// On older systems the explicit "Load earlier messages" button remains the
/// fallback and the initial bottom anchor still works.
private struct ChatScrollMetricsModifier: ViewModifier {
    let action: (ScrollMetrics) -> Void

    func body(content: Content) -> some View {
        if #available(macOS 15.0, *) {
            content.onScrollGeometryChange(for: ScrollMetrics.self) { geometry in
                ScrollMetrics(
                    offsetY: geometry.contentOffset.y,
                    contentHeight: geometry.contentSize.height,
                    containerHeight: geometry.containerSize.height
                )
            } action: { _, newValue in
                action(newValue)
            }
        } else {
            content
        }
    }
}
