import Foundation
import RustybotKit

struct ChatItem: Identifiable, Sendable, Equatable {
    enum Role: String, Sendable {
        case user
        case assistant
        case system
    }

    var id: UUID
    var role: Role
    var text: String
    var reasoning: String
    var isStreaming: Bool
    var toolActivities: [ToolActivity]
    var usage: Usage?
    var model: String?
    var context: ContextUsage?
    var finishReason: String?
    var cancelled: Bool
    var errorMessage: String?
    var compactionNotice: String?

    init(
        id: UUID = UUID(),
        role: Role,
        text: String,
        reasoning: String = "",
        isStreaming: Bool = false,
        toolActivities: [ToolActivity] = [],
        usage: Usage? = nil,
        model: String? = nil,
        context: ContextUsage? = nil,
        finishReason: String? = nil,
        cancelled: Bool = false,
        errorMessage: String? = nil,
        compactionNotice: String? = nil
    ) {
        self.id = id
        self.role = role
        self.text = text
        self.reasoning = reasoning
        self.isStreaming = isStreaming
        self.toolActivities = toolActivities
        self.usage = usage
        self.model = model
        self.context = context
        self.finishReason = finishReason
        self.cancelled = cancelled
        self.errorMessage = errorMessage
        self.compactionNotice = compactionNotice
    }
}

struct ToolActivity: Identifiable, Sendable, Equatable {
    enum State: String, Sendable {
        case running
        case succeeded
        case failed
    }

    let id: String
    let name: String
    var arguments: String
    var result: String?
    var state: State
    var durationMs: UInt64?

    init(
        id: String,
        name: String,
        arguments: String,
        result: String? = nil,
        state: State,
        durationMs: UInt64? = nil
    ) {
        self.id = id
        self.name = name
        self.arguments = arguments
        self.result = result
        self.state = state
        self.durationMs = durationMs
    }
}

struct PingResult: Decodable, Sendable {
    let pong: Bool
    let version: String?
    let engine: PingEngine?
}

struct PingEngine: Decodable, Sendable {
    let tenant: String?
    let tenantName: String?
    let sessionId: String?
    let model: String?
    let contextWindow: Int?
    let tokenizerName: String?
    let embedder: String?
    let apiKeySet: Bool?
    let degraded: [DegradedReason]?
}

enum InspectorTab: String, CaseIterable, Identifiable {
    case search
    case eras
    case scratchpad
    case stats

    var id: String { rawValue }

    var title: String {
        switch self {
        case .search: return "Search"
        case .eras: return "Eras"
        case .scratchpad: return "Scratchpad"
        case .stats: return "Stats"
        }
    }

    var symbol: String {
        switch self {
        case .search: return "magnifyingglass"
        case .eras: return "calendar"
        case .scratchpad: return "note.text"
        case .stats: return "chart.bar"
        }
    }
}
