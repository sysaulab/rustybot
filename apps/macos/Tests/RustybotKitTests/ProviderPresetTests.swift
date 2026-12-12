import RustybotKit
import Testing

@Test func providerPresetMatchesExactURLs() {
    #expect(ProviderPreset.matching("http://localhost:11434/v1")?.id == "ollama")
    #expect(ProviderPreset.matching("https://api.openai.com/v1")?.id == "openai")
    #expect(
        ProviderPreset.matching(
            "https://generativelanguage.googleapis.com/v1beta/openai"
        )?.id == "gemini"
    )
}

@Test func providerPresetNormalizesCaseWhitespaceAndSlashes() {
    #expect(ProviderPreset.matching("  HTTPS://API.OPENAI.COM/V1/  ")?.id == "openai")
    #expect(ProviderPreset.matching("http://localhost:1234/v1//")?.id == "lmstudio")
}

@Test func providerPresetStripsChatCompletions() {
    #expect(
        ProviderPreset.matching("http://localhost:11434/v1/chat/completions")?.id
            == "ollama"
    )
    #expect(
        ProviderPreset.matching("https://api.openai.com/v1/chat/completions/")?.id
            == "openai"
    )
}

@Test func providerPresetRejectsUnknownAndEmpty() {
    #expect(ProviderPreset.matching("") == nil)
    #expect(ProviderPreset.matching("   \n") == nil)
    #expect(ProviderPreset.matching("https://example.com/v1") == nil)
}

@Test func normalizeIsIdempotent() {
    let value = ProviderPreset.normalize(
        " HTTPS://API.OPENAI.COM/V1/chat/completions/ "
    )
    #expect(value == "https://api.openai.com/v1")
    #expect(ProviderPreset.normalize(value) == value)
}

@Test func providerPresetsAreUnique() {
    let ids = Set(ProviderPreset.all.map(\.id))
    let urls = Set(ProviderPreset.all.map { ProviderPreset.normalize($0.baseURL) })
    #expect(ids.count == ProviderPreset.all.count)
    #expect(urls.count == ProviderPreset.all.count)
    #expect(!ids.contains(ProviderPreset.customID))
    #expect(ProviderPreset.all == ProviderPreset.local + ProviderPreset.cloud)
}
