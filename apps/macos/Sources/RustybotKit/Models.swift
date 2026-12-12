import Foundation

// These mirror the serde wire shapes from rustybot-core. The app decodes with
// `.convertFromSnakeCase`, so `turn_id` becomes `turnId`, etc.

public struct YearRange: Decodable, Sendable {
    public let start: Int
    public let end: Int
}

public struct YearSpan: Decodable, Sendable, Equatable {
    public let start: Int
    public let end: Int
}

public struct Usage: Decodable, Sendable, Equatable {
    public let promptTokens: Int
    public let completionTokens: Int
    public let totalTokens: Int
    public let cachedTokens: Int
}

public struct ContextUsage: Decodable, Sendable, Equatable {
    public let estimatedPromptTokens: Int
    public let contextWindow: Int
    public let compactAtTokens: Int
    public let compactToTokens: Int
    public let historyTokens: Int
    public let fixedTokens: Int
    public let percent: Double
}

public struct NodeView: Decodable, Sendable, Identifiable, Equatable {
    public let id: String
    public let kind: String
    public let provenance: String
    public let content: String
    public let eventYear: Int?
    public let span: YearSpan?
    public let createdAtMs: Int64
    public let updatedAtMs: Int64
    public let salienceAnchor: Double
    public let effectiveSalience: Double
    public let accessCount: UInt32
    public let sourceTurnIds: [String]
}

public struct Via: Decodable, Sendable {
    public let via: String
    public let similarity: Double?
    public let kind: String?
    public let from: String?
    public let hops: Int?
}

public struct RunSummary: Decodable, Sendable {
    public let turnId: String
    public let sessionId: String
    public let userTurnId: String
    public let assistantTurnId: String?
    public let iterations: Int
    public let toolCalls: Int
    public let reasoningCommits: Int
    public let conversationCommits: Int
    public let promotions: Int
    public let recallCalls: Int
    public let expandCalls: Int
    public let scratchpadEdits: Int
    public let overflowErrors: Int
    public let conflicts: Int
    public let rolledOff: Int
    public let finalAnswer: String?
    public let finishReason: String?
    public let cancelled: Bool
    public let compaction: NodeView?
    public let lastUsage: Usage?
    public let context: ContextUsage
    public let durationMs: UInt64
    public let model: String
    public let counterName: String
}

/// Flexible event payload emitted by the service as `agent_event`.
public struct AgentEventData: Decodable, Sendable {
    public let type: String
    public let turnId: String?
    public let sessionId: String?
    public let userTurnId: String?
    public let text: String?
    public let name: String?
    public let callId: String?
    public let arguments: JSONValue?
    public let result: JSONValue?
    public let resultTruncated: Bool?
    public let ok: Bool?
    public let durationMs: UInt64?
    public let content: String?
    public let finishReason: String?
    public let version: UInt64?
    public let tokenCount: Int?
    public let budgetTokens: Int?
    public let sections: [String: String]?
    public let render: String?
    public let node: NodeView?
    public let usage: Usage?
    public let context: ContextUsage?
    public let summary: RunSummary?
    public let partialText: String?
    public let rolledOff: Int?
    public let tokensBefore: Int?
    public let tokensAfter: Int?
    public let code: String?
    public let message: String?
    public let retryable: Bool?
}

// MARK: - Transcript

public struct SessionInfo: Decodable, Sendable {
    public let sessionId: String
    public let title: String?
    public let createdAtMs: Int64
    public let updatedAtMs: Int64
    public let entryCount: Int
    public let lastPreview: String?
}

public struct TranscriptEntry: Decodable, Sendable {
    public let role: String
    public let id: String?
    public let content: String?
    public let reasoning: String?
    public let tokenCount: Int?
    public let finishReason: String?
    /// The model that produced an assistant answer; absent in older transcripts.
    public let model: String?
    public let cancelled: Bool?
    public let usage: Usage?
    public let callId: String?
    public let name: String?
    public let arguments: JSONValue?
    public let result: JSONValue?
    public let ok: Bool?
    public let durationMs: UInt64?
    public let nodeId: String?
    public let rolledOff: Int?
    public let tokensBefore: Int?
    public let tokensAfter: Int?
    public let code: String?
    public let message: String?
    public let createdAtMs: Int64?
}

public struct StoredTranscriptEntry: Decodable, Sendable {
    public let seq: UInt64
    public let entry: TranscriptEntry
}

public struct TranscriptPage: Decodable, Sendable {
    public let session: SessionInfo
    public let entries: [StoredTranscriptEntry]
    public let hasMore: Bool
}

/// Cursor into the merged, tenant-wide conversation timeline.
public struct ConversationCursor: Decodable, Sendable, Equatable {
    public let createdAtMs: Int64
    public let sessionId: String
    public let seq: UInt64
}

public struct ConversationEntry: Decodable, Sendable, Identifiable {
    public var id: String { "\(sessionId)-\(seq)" }
    public let sessionId: String
    public let seq: UInt64
    public let entry: TranscriptEntry
}

public struct ConversationPage: Decodable, Sendable {
    public let entries: [ConversationEntry]
    public let hasMore: Bool
    public let oldest: ConversationCursor?
}

// MARK: - Memory inspector

public struct RecallStats: Decodable, Sendable {
    public let scannedVectors: Int
    public let seedCandidates: Int
    public let seeds: Int
    public let expanded: Int
    public let droppedByYear: Int
    public let truncated: Bool
}

public struct MemoryHit: Decodable, Sendable, Identifiable {
    public var id: String { node.id }
    public let node: NodeView
    public let score: Double
    public let via: [Via]
}

public struct MemorySearchResponse: Decodable, Sendable {
    public let mode: String
    public let query: String
    public let yearRange: YearRange?
    public let results: [MemoryHit]
    public let stats: RecallStats
    public let truncated: Bool
    public let totalCandidates: Int
    public let counterName: String
}

public struct NeighborView: Decodable, Sendable, Identifiable {
    public var id: String { "\(edgeKind)-\(direction)-\(node.id)" }
    public let edgeKind: String
    public let weight: Double
    public let direction: String
    public let node: NodeView
}

public struct MemoryNodeResponse: Decodable, Sendable {
    public let node: NodeView
    public let neighbors: [NeighborView]
    public let summarizedBy: [NodeView]
}

public struct EraView: Decodable, Sendable, Identifiable {
    public var id: String { era.id }
    public let era: NodeView
    public let memberCount: Int
    public let memberIds: [String]
}

public struct TimelineEntry: Decodable, Sendable, Identifiable {
    public var id: String { node.id }
    public let node: NodeView
}

public struct ListErasResponse: Decodable, Sendable {
    public let eras: [EraView]
    public let timeline: [TimelineEntry]
    public let undatedCount: Int
}

public struct ScratchpadResponse: Decodable, Sendable {
    public let version: UInt64
    public let tokenCount: Int
    public let budgetTokens: Int
    public let sections: [String: String]
    public let render: String
    public let updatedAtMs: Int64

    public static let empty = ScratchpadResponse(
        version: 0, tokenCount: 0, budgetTokens: 1000,
        sections: [:], render: "", updatedAtMs: 0
    )

    public init(
        version: UInt64,
        tokenCount: Int,
        budgetTokens: Int,
        sections: [String: String],
        render: String,
        updatedAtMs: Int64
    ) {
        self.version = version
        self.tokenCount = tokenCount
        self.budgetTokens = budgetTokens
        self.sections = sections
        self.render = render
        self.updatedAtMs = updatedAtMs
    }
}

// MARK: - Settings

public struct Settings: Decodable, Sendable {
    public let schemaVersion: Int?
    public let baseUrl: String
    public let model: String
    public let contextWindow: Int
    public let compactAtRatio: Double
    public let compactToRatio: Double
    public let maxTokens: UInt32
    public let temperature: Double?
    public let reasoningEffort: String?
    public let timeoutSecs: UInt64
    public let tokenizer: String
    /// Optional for version skew with an older helper.
    public let botName: String?
    public let systemPrompt: String?
    public let language: String?
    public let embedder: String
    public let tenantName: String
    public let activeSessionId: String?
    public let onboardingComplete: Bool
    public let showReasoning: Bool
    public let streaming: Bool
}

public struct ResolvedPaths: Decodable, Sendable {
    public let rustybotDir: String
    public let dataDir: String
    public let weightsDir: String
    public let tokenizersDir: String
    public let runDir: String
    public let logsDir: String
    public let settingsPath: String
    public let socketPath: String
}

public struct DegradedReason: Decodable, Sendable, Identifiable {
    public var id: String { "\(kind)-\(requested ?? "")-\(model ?? "")-\(path ?? "")" }
    public let kind: String
    public let requested: String?
    public let used: String?
    public let model: String?
    public let reason: String?
    public let name: String?
    public let path: String?
}

public struct SettingsSnapshot: Decodable, Sendable {
    public let settings: Settings
    public let apiKeySet: Bool
    public let resolved: ResolvedPaths
    public let tokenizerName: String
    public let modelContextWindow: Int
    public let degraded: [DegradedReason]
    public let defaultBotName: String?
    public let defaultSystemPrompt: String?
    public let maxBotNameChars: Int?
    public let maxSystemPromptChars: Int?
}

// MARK: - Assets

public struct TokenizerAssetStatus: Decodable, Sendable, Identifiable {
    public var id: String { name }
    public let name: String
    public let family: String
    public let filename: String
    public let path: String
    public let present: Bool
    public let sizeBytes: UInt64
    public let url: String
}

public struct WeightsStatus: Decodable, Sendable {
    public let backend: String
    public let modelId: String
    public let dir: String
    public let present: Bool
    public let sizeBytes: UInt64
    public let files: [String]
}

public struct CacheDirStatus: Decodable, Sendable {
    public let path: String
    public let sizeBytes: UInt64
    public let fileCount: Int
}

public struct AssetsStatus: Decodable, Sendable {
    public let tokenizers: [TokenizerAssetStatus]
    public let weights: WeightsStatus
    public let cacheDirs: ResolvedPaths
    public let db: CacheDirStatus
}

public struct AssetProgress: Decodable, Sendable {
    public let asset: String
    public let phase: String
    public let bytesDownloaded: UInt64
    public let bytesTotal: UInt64?
    public let percent: Double?
    public let message: String?
}

// MARK: - Stats / models

public struct StatsResponse: Decodable, Sendable {
    public let nodes: Int
    public let edges: Int
    public let vectors: Int
    public let byKind: [String: Int]
    public let transcriptEntries: Int
    public let hotBufferTokens: Int
    public let scratchpadTokens: Int
    public let scratchpadBudget: Int
    public let lastUsage: Usage?
    public let lastContext: ContextUsage?
    public let assets: AssetsStatus
    public let settings: SettingsSnapshot
}

public struct ModelCapabilities: Decodable, Sendable, Equatable {
    public let completion: Bool
    public let tools: Bool
    public let thinking: Bool
    public let vision: Bool
    public let audio: Bool
    public let other: [String]

    public init(
        completion: Bool = false,
        tools: Bool = false,
        thinking: Bool = false,
        vision: Bool = false,
        audio: Bool = false,
        other: [String] = []
    ) {
        self.completion = completion
        self.tools = tools
        self.thinking = thinking
        self.vision = vision
        self.audio = audio
        self.other = other
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        completion = try container.decodeIfPresent(Bool.self, forKey: .completion) ?? false
        tools = try container.decodeIfPresent(Bool.self, forKey: .tools) ?? false
        thinking = try container.decodeIfPresent(Bool.self, forKey: .thinking) ?? false
        vision = try container.decodeIfPresent(Bool.self, forKey: .vision) ?? false
        audio = try container.decodeIfPresent(Bool.self, forKey: .audio) ?? false
        other = try container.decodeIfPresent([String].self, forKey: .other) ?? []
    }

    private enum CodingKeys: String, CodingKey {
        case completion, tools, thinking, vision, audio, other
    }
}

public struct ModelInfo: Decodable, Sendable, Identifiable, Equatable {
    public let id: String
    public let family: String
    public let tokenizer: String
    public let contextWindow: Int
    public let parameterSize: String?
    public let quantization: String?
    public let capabilities: ModelCapabilities
    public let capabilitiesKnown: Bool
    public let source: String
    public let isCurrent: Bool

    public init(
        id: String,
        family: String = "unknown",
        tokenizer: String = "tiktoken:o200k",
        contextWindow: Int,
        parameterSize: String? = nil,
        quantization: String? = nil,
        capabilities: ModelCapabilities = ModelCapabilities(),
        capabilitiesKnown: Bool = false,
        source: String = "current",
        isCurrent: Bool = false
    ) {
        self.id = id
        self.family = family
        self.tokenizer = tokenizer
        self.contextWindow = contextWindow
        self.parameterSize = parameterSize
        self.quantization = quantization
        self.capabilities = capabilities
        self.capabilitiesKnown = capabilitiesKnown
        self.source = source
        self.isCurrent = isCurrent
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(String.self, forKey: .id)
        family = try container.decodeIfPresent(String.self, forKey: .family) ?? "unknown"
        tokenizer = try container.decodeIfPresent(String.self, forKey: .tokenizer) ?? "tiktoken:o200k"
        contextWindow = try container.decodeIfPresent(Int.self, forKey: .contextWindow) ?? 0
        parameterSize = try container.decodeIfPresent(String.self, forKey: .parameterSize)
        quantization = try container.decodeIfPresent(String.self, forKey: .quantization)
        capabilities = try container.decodeIfPresent(ModelCapabilities.self, forKey: .capabilities)
            ?? ModelCapabilities()
        capabilitiesKnown = try container.decodeIfPresent(Bool.self, forKey: .capabilitiesKnown) ?? false
        source = try container.decodeIfPresent(String.self, forKey: .source) ?? "provider"
        isCurrent = try container.decodeIfPresent(Bool.self, forKey: .isCurrent) ?? false
    }

    /// `nil` when the server did not report capabilities.
    public var advertisesTools: Bool? { capabilitiesKnown ? capabilities.tools : nil }
    public var advertisesThinking: Bool? { capabilitiesKnown ? capabilities.thinking : nil }

    public var formattedContextWindow: String {
        if contextWindow >= 1_000_000 { return "\(contextWindow / 1_000_000)M" }
        if contextWindow >= 1_000 { return "\(contextWindow / 1_000)K" }
        return "\(contextWindow)"
    }

    public var capabilityLabels: [String] {
        guard capabilitiesKnown else { return [] }
        var labels: [String] = []
        if capabilities.tools { labels.append("tools") }
        if capabilities.thinking { labels.append("thinking") }
        if capabilities.vision { labels.append("vision") }
        if capabilities.audio { labels.append("audio") }
        labels.append(contentsOf: capabilities.other)
        return labels
    }

    public var metadataLine: String {
        var parts = ["\(formattedContextWindow) context"]
        if let parameterSize { parts.append(parameterSize) }
        if let quantization { parts.append(quantization) }
        let caps = capabilityLabels
        if !caps.isEmpty { parts.append(caps.joined(separator: ", ")) }
        return parts.joined(separator: " · ")
    }

    private enum CodingKeys: String, CodingKey {
        case id, family, tokenizer, contextWindow, parameterSize, quantization,
             capabilities, capabilitiesKnown, source, isCurrent
    }
}

public struct ModelsResponse: Decodable, Sendable {
    public let model: String
    public let contextWindow: Int
    public let suggested: [String]
    public let providerModels: [String]
    public let providerError: String?
    public let tokenizers: [TokenizerAssetStatus]
    public let catalog: [ModelInfo]

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        model = try container.decode(String.self, forKey: .model)
        contextWindow = try container.decodeIfPresent(Int.self, forKey: .contextWindow) ?? 0
        suggested = try container.decodeIfPresent([String].self, forKey: .suggested) ?? []
        providerModels = try container.decodeIfPresent([String].self, forKey: .providerModels) ?? []
        providerError = try container.decodeIfPresent(String.self, forKey: .providerError)
        tokenizers = try container.decodeIfPresent([TokenizerAssetStatus].self, forKey: .tokenizers) ?? []
        catalog = try container.decodeIfPresent([ModelInfo].self, forKey: .catalog) ?? []
    }

    private enum CodingKeys: String, CodingKey {
        case model, contextWindow, suggested, providerModels, providerError, tokenizers, catalog
    }
}
