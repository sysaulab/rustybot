import RustybotKit
import Testing

@Test func parsesHeadingsCodeAndLists() {
    let text = """
    # Title

    Hello **world**

    ```swift
    let x = 1
    ```

    - one
    - two
    """
    let blocks = MarkdownParser.parse(text)
    #expect(blocks.contains(.heading(level: 1, text: "Title")))
    #expect(blocks.contains(.code(language: "swift", text: "let x = 1")))
    let bulletItems = blocks.compactMap { block -> [String]? in
        if case .bullet(let items) = block { return items }
        return nil
    }.first
    #expect(bulletItems == ["one", "two"])
}

@Test func incompleteFenceBecomesCode() {
    #expect(MarkdownParser.parse("```\npartial") == [.code(language: nil, text: "partial")])
}
