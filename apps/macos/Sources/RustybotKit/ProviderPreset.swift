import Foundation

/// A well-known OpenAI-compatible host. A preset supplies only a default Base
/// URL; the engine still stores and uses the field verbatim.
public struct ProviderPreset: Identifiable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let baseURL: String

    public init(id: String, name: String, baseURL: String) {
        self.id = id
        self.name = name
        self.baseURL = baseURL
    }

    /// Sentinel for the "Custom…" row. Never a member of `all`.
    public static let customID = "custom"

    /// Local OpenAI-compatible servers, shown first.
    public static let local: [ProviderPreset] = [
        .init(id: "ollama", name: "Ollama (local)", baseURL: "http://localhost:11434/v1"),
        .init(id: "lmstudio", name: "LM Studio (local)", baseURL: "http://localhost:1234/v1"),
        .init(id: "llamacpp", name: "llama.cpp (local)", baseURL: "http://localhost:8080/v1"),
        .init(id: "vllm", name: "vLLM (local)", baseURL: "http://localhost:8000/v1"),
    ]

    /// Cloud endpoints that speak the OpenAI wire protocol.
    ///
    /// Anthropic and Gemini are reached through their OpenAI-compatibility
    /// layers, which support a subset of parameters and may not implement
    /// `/v1/models`; the Model field stays editable either way.
    public static let cloud: [ProviderPreset] = [
        .init(id: "openai", name: "OpenAI", baseURL: "https://api.openai.com/v1"),
        .init(id: "anthropic", name: "Anthropic", baseURL: "https://api.anthropic.com/v1"),
        .init(
            id: "gemini",
            name: "Google Gemini",
            baseURL: "https://generativelanguage.googleapis.com/v1beta/openai"
        ),
        .init(id: "deepseek", name: "DeepSeek", baseURL: "https://api.deepseek.com/v1"),
        .init(id: "groq", name: "Groq", baseURL: "https://api.groq.com/openai/v1"),
        .init(id: "mistral", name: "Mistral", baseURL: "https://api.mistral.ai/v1"),
        .init(id: "openrouter", name: "OpenRouter", baseURL: "https://openrouter.ai/api/v1"),
        .init(id: "xai", name: "xAI", baseURL: "https://api.x.ai/v1"),
        .init(id: "together", name: "Together AI", baseURL: "https://api.together.xyz/v1"),
    ]

    public static let all: [ProviderPreset] = local + cloud

    /// Returns the preset whose canonical Base URL matches `baseURL`.
    public static func matching(_ baseURL: String) -> ProviderPreset? {
        let value = normalize(baseURL)
        guard !value.isEmpty else { return nil }
        return all.first { normalize($0.baseURL) == value }
    }

    /// Comparison key: trims whitespace, lowercases, drops trailing slashes,
    /// and collapses one trailing `/chat/completions`. The Rust client accepts
    /// both the base URL and the full chat endpoint, so both must match.
    public static func normalize(_ baseURL: String) -> String {
        var value = baseURL
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        while value.hasSuffix("/") {
            value.removeLast()
        }

        let suffix = "/chat/completions"
        if value.hasSuffix(suffix) {
            value.removeLast(suffix.count)
            while value.hasSuffix("/") {
                value.removeLast()
            }
        }
        return value
    }
}
