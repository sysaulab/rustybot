import Foundation
import RustybotKit
import Testing

@Test func ndjsonSplitsAcrossChunks() {
    var decoder = NDJSONDecoder()
    #expect(decoder.append(Data(#"{"id":"1""#.utf8)).isEmpty)
    let lines = decoder.append(Data(#"}\n{"id":"2"}\n"#.utf8))
    #expect(lines.count == 2)
    #expect(String(data: lines[0], encoding: .utf8) == #"{"id":"1"}"#)
}

@Test func envelopeDecoding() throws {
    let json = #"{"v":1,"id":"x","event":"finished","data":{"final_answer":"hi"}}"#
    let envelope = try JSONDecoder().decode(ServiceEnvelope.self, from: Data(json.utf8))
    #expect(envelope.event == "finished")
    #expect(envelope.data?["final_answer"]?.stringValue == "hi")
}

@Test func jsonValueDecodesTypedEvent() throws {
    let json = #"{"type":"assistant_delta","turn_id":"t1","text":"Hello"}"#
    let value = try JSONDecoder().decode(JSONValue.self, from: Data(json.utf8))
    let event = try value.decode(AgentEventData.self)
    #expect(event.type == "assistant_delta")
    #expect(event.turnId == "t1")
    #expect(event.text == "Hello")
}

private func snakeCaseDecoder() -> JSONDecoder {
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    return decoder
}

@Test func modelsResponseDecodesCatalog() throws {
    let json = """
    {
      "model": "beam:cloud",
      "context_window": 1048576,
      "suggested": [],
      "provider_models": ["beam:cloud", "deepseek-v4-pro:cloud"],
      "provider_error": null,
      "tokenizers": [],
      "catalog": [{
        "id": "beam:cloud",
        "family": "deepseek",
        "tokenizer": "tiktoken:o200k",
        "context_window": 1048576,
        "parameter_size": "501B",
        "quantization": "FP8",
        "capabilities": {
          "completion": true, "tools": true, "thinking": true,
          "vision": false, "audio": false, "other": []
        },
        "capabilities_known": true,
        "source": "merged",
        "is_current": true
      }]
    }
    """
    let response = try snakeCaseDecoder().decode(ModelsResponse.self, from: Data(json.utf8))
    #expect(response.catalog.count == 1)
    #expect(response.catalog[0].id == "beam:cloud")
    #expect(response.catalog[0].contextWindow == 1_048_576)
    #expect(response.catalog[0].advertisesTools == true)
    #expect(response.catalog[0].advertisesThinking == true)
    #expect(response.catalog[0].formattedContextWindow == "1M")
    #expect(response.catalog[0].metadataLine.contains("tools"))
    #expect(response.catalog[0].isCurrent)
}

@Test func modelsResponseDecodesLegacyShape() throws {
    let json = #"{"model":"beam:cloud","context_window":1048576}"#
    let response = try snakeCaseDecoder().decode(ModelsResponse.self, from: Data(json.utf8))
    #expect(response.catalog.isEmpty)
    #expect(response.suggested.isEmpty)
    #expect(response.providerModels.isEmpty)
    #expect(response.providerError == nil)
    #expect(response.tokenizers.isEmpty)
}

@Test func modelInfoDecodesWithMissingOptionalFields() throws {
    let json = #"{"id":"mystery:1b"}"#
    let info = try snakeCaseDecoder().decode(ModelInfo.self, from: Data(json.utf8))
    #expect(info.family == "unknown")
    #expect(info.contextWindow == 0)
    #expect(info.capabilitiesKnown == false)
    #expect(info.advertisesTools == nil)
    #expect(info.advertisesThinking == nil)
}
