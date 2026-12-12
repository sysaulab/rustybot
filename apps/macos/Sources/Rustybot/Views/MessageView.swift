import RustybotKit
import SwiftUI

struct MessageView: View, Equatable {
    let item: ChatItem
    let showsProcess: Bool
    let typography: ChatTypography
    let loc: Localizer

    var body: some View {
        switch item.role {
        case .user:
            HStack {
                Spacer(minLength: 90)
                Text(item.text)
                    .font(typography.body)
                    .padding(.horizontal, 15)
                    .padding(.vertical, 10)
                    .background(Theme.userBubble, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .foregroundStyle(.white)
                    .textSelection(.enabled)
            }
       	case .assistant:
            VStack(alignment: .leading, spacing: 10) {
                if let notice = item.compactionNotice {
                    Label(notice, systemImage: "arrow.triangle.2.circlepath")
                        .font(typography.caption)
                        .foregroundStyle(.secondary)
                }

                if !item.text.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        MarkdownText(text: item.text)
                        CopyButton(
                            text: item.text,
                            titleKey: "Copy response",
                            copiedKey: "Copied"
                        )
                        .frame(maxWidth: .infinity, alignment: .trailing)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                } else if item.isStreaming {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(loc.t("Thinking…"))
                            .font(typography.callout)
                            .foregroundStyle(.secondary)
                    }
                }

                if showsProcess {
                    ProcessTabs(reasoning: item.reasoning, activities: item.toolActivities)
                }

                if let error = item.errorMessage {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .font(typography.callout)
                        .foregroundStyle(.red)
                        .textSelection(.enabled)
                }

                if item.cancelled {
                    Text(loc.t("Stopped"))
                        .font(typography.caption)
                        .foregroundStyle(.secondary)
                }

                if item.usage != nil || item.model != nil {
                    UsageFooter(model: item.model, usage: item.usage, context: item.context)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        case .system:
            HStack {
                Spacer()
                Label(item.text, systemImage: "arrow.triangle.2.circlepath")
                    .font(typography.caption)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(.quaternary.opacity(0.35), in: Capsule())
                Spacer()
            }
        }
    }
}

// MARK: - Thinking and tool tabs

private enum ProcessSelection: Hashable {
    case reasoning
    case tool(String)
}

private struct ProcessTabs: View {
    @Environment(\.loc) private var loc
    @Environment(\.chatTypography) private var typography
    let reasoning: String
    let activities: [ToolActivity]

    @State private var selection: ProcessSelection?

    var body: some View {
        if !reasoning.isEmpty || !activities.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                ScrollView(.horizontal) {
                    HStack(spacing: 5) {
                        if !reasoning.isEmpty {
                            tab(
                                .reasoning,
                                symbol: "sparkles",
                                tint: .secondary,
                                label: loc.t("Reasoning")
                            )
                        }

                        ForEach(activities) { activity in
                            tab(
                                .tool(activity.id),
                                symbol: toolSymbol(named: activity.name),
                                tint: toolStateTint(activity.state),
                                label: loc.t(
                                    "Tool %@, %@",
                                    activity.name,
                                    toolStateLabel(activity.state, loc: loc)
                                )
                            )
                        }

                        Spacer(minLength: 0)
                    }
                }
                .scrollIndicators(.never)
                .frame(maxWidth: .infinity, alignment: .leading)

                if let selection {
                    ProcessPanel(
                        selection: selection,
                        reasoning: reasoning,
                        activities: activities
                    )
                    .transition(.opacity.combined(with: .move(edge: .top)))
                }
            }
            .animation(.easeInOut(duration: 0.15), value: selection)
        }
    }

    private func tab(
        _ value: ProcessSelection,
        symbol: String,
        tint: Color,
        label: String
    ) -> some View {
        let selected = selection == value
        return Button {
            selection = selected ? nil : value
        } label: {
            Image(systemName: symbol)
                .font(.system(size: typography.processIconSize, weight: .semibold))
                .foregroundStyle(selected ? Color.accentColor : tint)
                .frame(
                    width: 24 * typography.scale,
                    height: 22 * typography.scale
                )
                .background(
                    selected
                        ? Color.accentColor.opacity(0.16)
                        : Color(nsColor: .quaternaryLabelColor).opacity(0.10),
                    in: RoundedRectangle(
                        cornerRadius: 7 * typography.scale,
                        style: .continuous
                    )
                )
                .overlay(
                    RoundedRectangle(
                        cornerRadius: 7 * typography.scale,
                        style: .continuous
                    )
                        .strokeBorder(selected ? Color.accentColor.opacity(0.55) : .clear)
                )
        }
        .buttonStyle(.plain)
        .help(label)
        .accessibilityLabel(label)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct ProcessPanel: View {
    @Environment(\.loc) private var loc
    @Environment(\.chatTypography) private var typography
    let selection: ProcessSelection
    let reasoning: String
    let activities: [ToolActivity]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            switch selection {
            case .reasoning:
                header(
                    title: loc.t("Reasoning"),
                    symbol: "sparkles",
                    tint: .secondary,
                    detail: nil
                )
                Text(reasoning)
                    .font(typography.callout)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)

            case .tool(let id):
                if let activity = activities.first(where: { $0.id == id }) {
                    toolPanel(activity)
                }
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(Color(nsColor: .quaternaryLabelColor).opacity(0.08))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(Color(nsColor: .quaternaryLabelColor).opacity(0.35))
        )
    }

    @ViewBuilder
    private func toolPanel(_ activity: ToolActivity) -> some View {
        let state = toolStateLabel(activity.state, loc: loc)
        header(
            title: activity.name,
            symbol: toolSymbol(named: activity.name),
            tint: toolStateTint(activity.state),
            detail: activity.durationMs.map { "\(state) · \($0) ms" } ?? state
        )

        VStack(alignment: .leading, spacing: 8) {
            if !activity.arguments.isEmpty {
                section(loc.t("Arguments"), text: activity.arguments)
            }
            if let result = activity.result, !result.isEmpty {
                section(loc.t("Result"), text: result)
            }
        }
    }

    private func header(
        title: String,
        symbol: String,
        tint: Color,
        detail: String?
    ) -> some View {
        HStack(spacing: 7) {
            Image(systemName: symbol)
                .font(typography.caption)
                .foregroundStyle(tint)
            Text(title)
                .font(typography.caption.weight(.semibold))
            Spacer(minLength: 8)
            if let detail {
                Text(detail)
                    .font(typography.caption2)
                    .foregroundStyle(.tertiary)
                    .monospacedDigit()
            }
        }
    }

    private func section(_ title: String, text: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title)
                .font(typography.caption2.weight(.semibold))
                .foregroundStyle(.secondary)
            Text(text)
                .font(typography.monospacedCaption)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

private func toolSymbol(named name: String) -> String {
    let lower = name.lowercased()
    if lower.contains("recall") { return "magnifyingglass" }
    if lower.contains("expand") { return "arrow.triangle.branch" }
    if lower.contains("scratchpad") { return "square.and.pencil" }
    if lower.contains("commit") { return "tray.and.arrow.down" }
    return "wrench.and.screwdriver"
}

private func toolStateLabel(_ state: ToolActivity.State, loc: Localizer) -> String {
    switch state {
    case .running: return loc.t("running")
    case .succeeded: return loc.t("succeeded")
    case .failed: return loc.t("failed")
    }
}

private func toolStateTint(_ state: ToolActivity.State) -> Color {
    switch state {
    case .running: return .secondary
    case .succeeded: return .green
    case .failed: return .red
    }
}

private struct UsageFooter: View {
    @Environment(\.loc) private var loc
    @Environment(\.chatTypography) private var typography
    let model: String?
    let usage: Usage?
    let context: ContextUsage?

    var body: some View {
        HStack(spacing: 12) {
            if let model {
                Label(model, systemImage: "cpu")
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            if let usage {
                Label(loc.t("%@ prompt", usage.promptTokens.formatted()), systemImage: "arrow.up")
                Label(loc.t("%@ cached", usage.cachedTokens.formatted()), systemImage: "bolt")
                Label(loc.t("%@ reply", usage.completionTokens.formatted()), systemImage: "arrow.down")
            }
            if let context {
                Label(
                    loc.t("%@ context", "\(Int(context.percent.rounded()))%"),
                    systemImage: "gauge.with.dots.needle.33percent"
                )
            }
        }
        .font(typography.caption2)
        .foregroundStyle(.tertiary)
        .monospacedDigit()
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibilityText)
    }

    private var accessibilityText: String {
        var parts: [String] = []
        if let model { parts.append(loc.t("model %@", model)) }
        if let usage {
            parts.append(loc.t("%@ prompt tokens", usage.promptTokens.formatted()))
            parts.append(loc.t("%@ reply tokens", usage.completionTokens.formatted()))
        }
        if let context {
            parts.append(loc.t("%@ context", "\(Int(context.percent.rounded()))%"))
        }
        return parts.joined(separator: ", ")
    }
}
