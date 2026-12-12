import RustybotKit
import SwiftUI

struct MemoryInspectorView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc

    var body: some View {
        @Bindable var app = app
        VStack(spacing: 0) {
            Picker("", selection: $app.inspectorTab) {
                ForEach(InspectorTab.allCases) { tab in
                    Text(loc.t(tab.title)).tag(tab)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(12)

            Divider()

            switch app.inspectorTab {
            case .search:
                MemorySearchView()
            case .eras:
                EraTimelineView()
            case .scratchpad:
                ScratchpadView()
            case .stats:
                StatsView()
            }
        }
        .navigationTitle(loc.t("Memory"))
    }
}

struct MemorySearchView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc

    var body: some View {
        @Bindable var app = app
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField(loc.t("Search memories"), text: $app.searchQuery)
                    .textFieldStyle(.plain)
                if app.isSearching {
                    ProgressView().controlSize(.small)
                }
            }
            .padding(9)
            .background(Theme.cardBackground, in: RoundedRectangle(cornerRadius: 8))
            .padding(.horizontal, 12)
            .padding(.top, 10)

            Picker("", selection: $app.searchMode) {
                Text(loc.t("Focused")).tag("focused")
                Text(loc.t("Biography")).tag("biography")
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(.horizontal, 12)
            .padding(.vertical, 10)

            NavigationStack {
                List(app.searchResults) { hit in
                    NavigationLink {
                        NodeDetailView(nodeId: hit.node.id)
                    } label: {
                        MemoryRow(hit: hit)
                    }
                }
                .listStyle(.inset)
                .overlay {
                    if app.searchResults.isEmpty && !app.isSearching {
                        ContentUnavailableView(
                            loc.t("No memories"),
                            systemImage: "brain",
                            description: Text(loc.t("Commit a memory or finish a conversation."))
                        )
                    }
                }
            }
        }
        .task(id: app.searchQuery) {
            try? await Task.sleep(nanoseconds: 300_000_000)
            if !Task.isCancelled {
                await app.searchMemory(query: app.searchQuery)
            }
        }
        .onChange(of: app.searchMode) { _, _ in
            Task { await app.searchMemory(query: app.searchQuery) }
        }
    }
}

struct MemoryRow: View {
    @Environment(\.loc) private var loc
    let hit: MemoryHit

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                KindBadge(kind: hit.node.kind)
                ProvenanceBadge(provenance: hit.node.provenance)
                Spacer()
                Text(String(format: "%.2f", hit.score))
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.tertiary)
            }
            Text(hit.node.content)
                .font(.callout)
                .lineLimit(3)
            HStack(spacing: 8) {
                if let year = hit.node.eventYear {
                    Text(String(year))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                SalienceBar(value: hit.node.effectiveSalience)
                    .frame(width: 70)
                Spacer()
                if let via = hit.via.first?.via {
                    Text(loc.t(via.replacingOccurrences(of: "_", with: " ")))
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                }
            }
        }
        .padding(.vertical, 3)
    }
}

struct NodeDetailView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc
    let nodeId: String

    var body: some View {
        ScrollView {
            if let detail = app.selectedNode, detail.node.id == nodeId {
                VStack(alignment: .leading, spacing: 16) {
                    HStack(spacing: 6) {
                        KindBadge(kind: detail.node.kind)
                        ProvenanceBadge(provenance: detail.node.provenance)
                        Spacer()
                    }

                    Text(detail.node.content)
                        .font(.body)
                        .textSelection(.enabled)

                    Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 7) {
                        GridRow {
                            Text(loc.t("Year")).foregroundStyle(.secondary)
                            Text(detail.node.eventYear.map { String($0) } ?? "—")
                        }
                        GridRow {
                            Text(loc.t("Span")).foregroundStyle(.secondary)
                            if let span = detail.node.span {
                                Text("\(span.start)–\(span.end)")
                            } else {
                                Text("—")
                            }
                        }
                        GridRow {
                            Text(loc.t("Salience")).foregroundStyle(.secondary)
                            HStack(spacing: 8) {
                                SalienceBar(value: detail.node.effectiveSalience).frame(width: 100)
                                Text(String(format: "%.2f", detail.node.effectiveSalience))
                                    .monospacedDigit()
                            }
                        }
                        GridRow {
                            Text(loc.t("Accesses")).foregroundStyle(.secondary)
                            Text("\(detail.node.accessCount)")
                        }
                        GridRow {
                            Text(loc.t("Node ID")).foregroundStyle(.secondary)
                            Text(detail.node.id).font(.caption.monospaced()).textSelection(.enabled)
                        }
                    }

                    if !detail.summarizedBy.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(loc.t("Summarized by")).font(.callout.weight(.semibold))
                            ForEach(detail.summarizedBy) { era in
                                Text(era.content).font(.callout).foregroundStyle(.secondary)
                            }
                        }
                    }

                    if !detail.neighbors.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(loc.t("Neighbors")).font(.callout.weight(.semibold))
                            ForEach(detail.neighbors) { neighbor in
                                NavigationLink {
                                    NodeDetailView(nodeId: neighbor.node.id)
                                } label: {
                                    HStack(alignment: .top, spacing: 8) {
                                        Image(systemName: neighbor.direction == "out" ? "arrow.up.right" : "arrow.down.left")
                                            .font(.caption)
                                            .foregroundStyle(.tertiary)
                                        VStack(alignment: .leading, spacing: 3) {
                                            HStack(spacing: 6) {
                                                KindBadge(kind: neighbor.node.kind)
                                                Text(loc.t(neighbor.edgeKind.replacingOccurrences(of: "_", with: " ").capitalized))
                                                    .font(.caption2)
                                                    .foregroundStyle(.tertiary)
                                            }
                                            Text(neighbor.node.content)
                                                .font(.callout)
                                                .lineLimit(2)
                                        }
                                        Spacer()
                                    }
                                    .padding(8)
                                    .background(Theme.cardBackground, in: RoundedRectangle(cornerRadius: 8))
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
                .padding(16)
            } else {
                ProgressView().padding(40)
            }
        }
        .navigationTitle(loc.t("Memory"))
        .task(id: nodeId) {
            await app.openNode(nodeId)
        }
    }
}

struct EraTimelineView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc

    var body: some View {
        NavigationStack {
            List {
                if let eras = app.eras {
                    Section(loc.t("Eras")) {
                        ForEach(eras.eras) { era in
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 6) {
                                    KindBadge(kind: "EraSummary")
                                    if let span = era.era.span {
                                        Text("\(span.start)–\(span.end)")
                                            .font(.caption2)
                                            .foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    Text(loc.t("%@ events", "\(era.memberCount)"))
                                        .font(.caption2)
                                        .foregroundStyle(.tertiary)
                                }
                                Text(era.era.content).font(.callout).lineLimit(3)
                                SalienceBar(value: era.era.effectiveSalience)
                            }
                            .padding(.vertical, 3)
                        }
                    }

                    Section(loc.t("Timeline")) {
                        ForEach(eras.timeline) { entry in
                            NavigationLink {
                                NodeDetailView(nodeId: entry.node.id)
                            } label: {
                                HStack(spacing: 10) {
                                    Text(entry.node.eventYear.map { String($0) } ?? "—")
                                        .font(.caption.monospacedDigit())
                                        .foregroundStyle(.secondary)
                                        .frame(width: 38, alignment: .leading)
                                    KindBadge(kind: entry.node.kind)
                                    Text(entry.node.content).font(.callout).lineLimit(1)
                                }
                            }
                        }
                    }

                    if eras.undatedCount > 0 {
                        Section {
                            Text(loc.t("%@ undated memories", "\(eras.undatedCount)"))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                } else {
                    ProgressView()
                }
            }
            .listStyle(.inset)
        }
        .task { await app.refreshInspector() }
    }
}

struct ScratchpadView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Text(loc.t("Working memory")).font(.headline)
                    Spacer()
                    Text("v\(app.scratchpad.version)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                ProgressView(
                    value: Double(app.scratchpad.tokenCount) / Double(max(app.scratchpad.budgetTokens, 1))
                )
                Text(
                    loc.t(
                        "%@ / %@ tokens",
                        "\(app.scratchpad.tokenCount)",
                        "\(app.scratchpad.budgetTokens)"
                    )
                )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()

                if app.scratchpad.sections.isEmpty {
                    Text(loc.t("The assistant has not written any working notes yet."))
                        .foregroundStyle(.secondary)
                        .padding(.top, 8)
                }

                ForEach(app.scratchpad.sections.keys.sorted(), id: \.self) { name in
                    let body = app.scratchpad.sections[name] ?? ""
                    VStack(alignment: .leading, spacing: 6) {
                        Text(name)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Text(body)
                            .font(.callout)
                            .textSelection(.enabled)
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Theme.cardBackground, in: RoundedRectangle(cornerRadius: 10))
                }
            }
            .padding(14)
        }
        .task { await app.refreshInspector() }
    }
}

struct StatsView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc

    var body: some View {
        ScrollView {
            if let stats = app.stats {
                VStack(alignment: .leading, spacing: 14) {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 120), spacing: 10)], spacing: 10) {
                        StatTile(title: loc.t("Nodes"), value: "\(stats.nodes)", symbol: "circle.grid.3x3")
                        StatTile(title: loc.t("Edges"), value: "\(stats.edges)", symbol: "arrow.triangle.branch")
                        StatTile(title: loc.t("Vectors"), value: "\(stats.vectors)", symbol: "point.3.connected.trianglepath.dotted")
                        StatTile(title: loc.t("Transcript"), value: "\(stats.transcriptEntries)", symbol: "text.bubble")
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        Text(loc.t("By kind")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        ForEach(stats.byKind.keys.sorted(), id: \.self) { kind in
                            HStack {
                                KindBadge(kind: kind)
                                Spacer()
                                Text("\(stats.byKind[kind] ?? 0)").monospacedDigit()
                            }
                        }
                    }

                    VStack(alignment: .leading, spacing: 5) {
                        Text(loc.t("Runtime")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        LabeledContent(loc.t("Model"), value: stats.settings.settings.model)
                        LabeledContent(loc.t("Tokenizer"), value: stats.settings.tokenizerName)
                        LabeledContent(loc.t("Embedder"), value: stats.settings.settings.embedder)
                        LabeledContent(loc.t("Context window"), value: "\(stats.settings.modelContextWindow)")
                        LabeledContent(
                            loc.t("Scratchpad"),
                            value: loc.t("%@ / %@ tokens", "\(stats.scratchpadTokens)", "\(stats.scratchpadBudget)")
                        )
                        LabeledContent(
                            loc.t("Hot buffer"),
                            value: loc.t("%@ tokens", "\(stats.hotBufferTokens)")
                        )
                    }
                    .font(.callout)

                    if !stats.settings.degraded.isEmpty {
                        VStack(alignment: .leading, spacing: 5) {
                            Text(loc.t("Degraded")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                            ForEach(stats.settings.degraded) { reason in
                                Text(loc.t(reason.kind.replacingOccurrences(of: "_", with: " ").capitalized))
                                    .font(.caption)
                                    .foregroundStyle(.orange)
                            }
                        }
                    }

                    Divider()

                    VStack(alignment: .leading, spacing: 6) {
                        Text(loc.t("Assets")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        ForEach(stats.assets.tokenizers) { asset in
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
                            Image(systemName: stats.assets.weights.present ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(stats.assets.weights.present ? Color.green : Color.gray)
                            Text(loc.t("Embedding weights"))
                            Spacer()
                            Text(ByteCountFormatter.string(fromByteCount: Int64(stats.assets.weights.sizeBytes), countStyle: .file))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .font(.callout)
                }
                .padding(14)
            } else {
                ProgressView()
            }
        }
        .task { await app.refreshInspector() }
    }
}
