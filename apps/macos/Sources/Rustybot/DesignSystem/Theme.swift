import SwiftUI

enum Theme {
    static let userBubble = Color.accentColor
    static let cardBackground = Color(nsColor: .controlBackgroundColor)
    static let secondaryBackground = Color(nsColor: .underPageBackgroundColor)

    static func kindColor(_ kind: String) -> Color {
        switch kind.lowercased() {
        case "episodic": return .blue
        case "biographical": return .purple
        case "coreanchor": return .orange
        case "erasummary": return .teal
        default: return .secondary
        }
    }

    static func kindLabel(_ kind: String) -> String {
        switch kind.lowercased() {
        case "episodic": return "Episodic"
        case "biographical": return "Biographical"
        case "coreanchor": return "Core Anchor"
        case "erasummary": return "Era"
        default: return kind
        }
    }

    static func provenanceColor(_ provenance: String) -> Color {
        switch provenance.lowercased() {
        case "reasoning": return .green
        case "promotion": return .mint
        case "conversation": return .secondary
        case "compaction": return .brown
        case "import": return .indigo
        default: return .secondary
        }
    }
}

struct KindBadge: View {
    @Environment(\.loc) private var loc
    let kind: String

    private var label: String {
        switch kind.lowercased().replacingOccurrences(of: "_", with: "") {
        case "episodic": return loc.t("Episodic")
        case "biographical": return loc.t("Biographical")
        case "coreanchor": return loc.t("Core Anchor")
        case "erasummary": return loc.t("Era")
        default: return kind
        }
    }

    var body: some View {
        Text(label)
            .font(.caption2.weight(.semibold))
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(Theme.kindColor(kind).opacity(0.14), in: Capsule())
            .foregroundStyle(Theme.kindColor(kind))
    }
}

struct ProvenanceBadge: View {
    @Environment(\.loc) private var loc
    let provenance: String

    private var label: String {
        switch provenance.lowercased() {
        case "reasoning": return loc.t("Reasoning")
        case "promotion": return loc.t("Promotion")
        case "conversation": return loc.t("Conversation")
        case "compaction": return loc.t("Compaction")
        case "import": return loc.t("Import")
        default: return provenance
        }
    }

    var body: some View {
        Text(label)
            .font(.caption2.weight(.medium))
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(Theme.provenanceColor(provenance).opacity(0.12), in: Capsule())
            .foregroundStyle(Theme.provenanceColor(provenance))
    }
}

struct SalienceBar: View {
    @Environment(\.loc) private var loc
    let value: Double

    var body: some View {
        GeometryReader { geometry in
            ZStack(alignment: .leading) {
                Capsule().fill(.quaternary)
                Capsule()
                    .fill(LinearGradient(
                        colors: [.green, .teal],
                        startPoint: .leading,
                        endPoint: .trailing
                    ))
                    .frame(width: max(3, geometry.size.width * min(max(value, 0), 1)))
            }
        }
        .frame(height: 4)
        .accessibilityLabel(loc.t("Effective salience"))
        .accessibilityValue(String(format: "%.2f", value))
    }
}

struct StatTile: View {
    let title: String
    let value: String
    let symbol: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(title, systemImage: symbol)
                .font(.caption)
                .foregroundStyle(.secondary)
            Text(value)
                .font(.title3.weight(.semibold))
                .monospacedDigit()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(Theme.cardBackground, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}
