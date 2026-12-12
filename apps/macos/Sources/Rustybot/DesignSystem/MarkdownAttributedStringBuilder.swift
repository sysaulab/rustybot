import AppKit
import Foundation
import RustybotKit

/// Converts the parser's markdown blocks into one attributed string so a single
/// `NSTextView` can render (and select across) a whole assistant reply.
enum MarkdownAttributedStringBuilder {
    static func build(
        text: String,
        typography: ChatTypography,
        codeLabel: String
    ) -> NSAttributedString {
        let blocks = MarkdownParser.parse(text)
        let result = NSMutableAttributedString()

        for (index, block) in blocks.enumerated() {
            let isLast = index == blocks.count - 1
            append(block, to: result, typography: typography, codeLabel: codeLabel, isLast: isLast)
        }
        return result
    }

    // MARK: - Blocks

    private static func append(
        _ block: MarkdownBlock,
        to result: NSMutableAttributedString,
        typography: ChatTypography,
        codeLabel: String,
        isLast: Bool
    ) {
        switch block {
        case .paragraph(let value):
            let style = bodyStyle(typography)
            result.append(inline(value, font: typography.nsBody, color: .labelColor, style: style))
            appendNewlineIfNeeded(to: result, style: style, isLast: isLast)

        case .heading(let level, let value):
            let style = bodyStyle(typography)
            style.paragraphSpacingBefore = level <= 2 ? 4 : 0
            let font = level <= 2 ? typography.nsTitle3Bold : typography.nsHeadline
            result.append(inline(value, font: font, color: .labelColor, style: style))
            appendNewlineIfNeeded(to: result, style: style, isLast: isLast)

        case .code(let language, let value):
            appendCode(
                language: language,
                code: value,
                to: result,
                typography: typography,
                codeLabel: codeLabel,
                isLast: isLast
            )

        case .bullet(let items):
            appendList(
                items,
                marker: { _ in "•" },
                indent: 18 * typography.scale,
                to: result,
                typography: typography,
                isLast: isLast
            )

        case .numbered(let items):
            appendList(
                items,
                marker: { "\($0 + 1)." },
                indent: 24 * typography.scale,
                to: result,
                typography: typography,
                isLast: isLast
            )

        case .quote(let value):
            let style = bodyStyle(typography)
            let block = NSTextBlock()
            block.setValue(100, type: .percentageValueType, for: .width)
            block.setBorderColor(.quaternaryLabelColor)
            block.setWidth(3, type: .absoluteValueType, for: .border, edge: .minX)
            block.setWidth(10, type: .absoluteValueType, for: .padding, edge: .minX)
            style.textBlocks = [block]
            let singleParagraph = value.replacingOccurrences(of: "\n", with: " ")
            result.append(
                inline(singleParagraph, font: typography.nsBody, color: .secondaryLabelColor, style: style)
            )
            appendNewlineIfNeeded(to: result, style: style, isLast: isLast)

        case .rule:
            let style = bodyStyle(typography)
            style.paragraphSpacing = 9 * typography.scale
            let attachment = NSTextAttachment()
            attachment.attachmentCell = SeparatorAttachmentCell()
            let divider = NSMutableAttributedString(attachment: attachment)
            divider.addAttribute(
                .paragraphStyle,
                value: style,
                range: NSRange(location: 0, length: divider.length)
            )
            result.append(divider)
            appendNewlineIfNeeded(to: result, style: style, isLast: isLast)
        }
    }

    private static func appendCode(
        language: String?,
        code: String,
        to result: NSMutableAttributedString,
        typography: ChatTypography,
        codeLabel: String,
        isLast: Bool
    ) {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 2
        style.lineBreakMode = .byCharWrapping
        style.paragraphSpacing = 9 * typography.scale

        let block = NSTextBlock()
        block.setValue(100, type: .percentageValueType, for: .width)
        block.backgroundColor = NSColor.textBackgroundColor.withAlphaComponent(0.75)
        block.setBorderColor(.quaternaryLabelColor)
        for edge: NSRectEdge in [.minX, .maxX, .minY, .maxY] {
            block.setWidth(1, type: .absoluteValueType, for: .border, edge: edge)
        }
        block.setWidth(10, type: .absoluteValueType, for: .padding, edge: .minX)
        block.setWidth(10, type: .absoluteValueType, for: .padding, edge: .maxX)
        block.setWidth(6, type: .absoluteValueType, for: .padding, edge: .minY)
        block.setWidth(6, type: .absoluteValueType, for: .padding, edge: .maxY)
        style.textBlocks = [block]

        let caption = language ?? codeLabel
        result.append(
            NSAttributedString(
                string: caption + "\n",
                attributes: [
                    .font: typography.nsCaption,
                    .foregroundColor: NSColor.secondaryLabelColor,
                    .paragraphStyle: style,
                ]
            )
        )
        result.append(
            NSAttributedString(
                string: code,
                attributes: [
                    .font: typography.nsMonospacedCallout,
                    .foregroundColor: NSColor.labelColor,
                    .paragraphStyle: style,
                ]
            )
        )
        appendNewlineIfNeeded(to: result, style: style, isLast: isLast)
    }

    private static func appendList(
        _ items: [String],
        marker: (Int) -> String,
        indent: CGFloat,
        to result: NSMutableAttributedString,
        typography: ChatTypography,
        isLast: Bool
    ) {
        for (index, item) in items.enumerated() {
            let isLastItem = index == items.count - 1
            let style = NSMutableParagraphStyle()
            style.lineSpacing = 3
            style.firstLineHeadIndent = 0
            style.headIndent = indent
            style.tabStops = [NSTextTab(textAlignment: .left, location: indent, options: [:])]
            style.paragraphSpacing = (isLastItem ? 9 : 5) * typography.scale

            let markerText = marker(index) + "\t"
            result.append(
                NSAttributedString(
                    string: markerText,
                    attributes: [
                        .font: typography.nsBody,
                        .foregroundColor: NSColor.secondaryLabelColor,
                        .paragraphStyle: style,
                    ]
                )
            )
            result.append(inline(item, font: typography.nsBody, color: .labelColor, style: style))
            appendNewlineIfNeeded(to: result, style: style, isLast: isLast && isLastItem)
        }
    }

    // MARK: - Inline runs

    private static func inline(
        _ value: String,
        font: NSFont,
        color: NSColor,
        style: NSParagraphStyle
    ) -> NSAttributedString {
        let parsed: AttributedString
        do {
            parsed = try AttributedString(
                markdown: value,
                options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)
            )
        } catch {
            parsed = AttributedString(value)
        }

        let baseAttributes: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: color,
            .paragraphStyle: style,
        ]
        let result = NSMutableAttributedString()

        for run in parsed.runs {
            let fragment = String(parsed[run.range].characters)
            guard !fragment.isEmpty else { continue }

            let piece = NSMutableAttributedString(string: fragment, attributes: baseAttributes)
            let range = NSRange(location: 0, length: piece.length)
            var runFont = font

            if let intent = run.inlinePresentationIntent {
                if intent.contains(.stronglyEmphasized) {
                    runFont = NSFontManager.shared.convert(runFont, toHaveTrait: .boldFontMask)
                }
                if intent.contains(.emphasized) {
                    runFont = NSFontManager.shared.convert(runFont, toHaveTrait: .italicFontMask)
                }
                if intent.contains(.code) {
                    runFont = NSFont.monospacedSystemFont(
                        ofSize: font.pointSize * 0.92,
                        weight: .regular
                    )
                    piece.addAttribute(
                        .backgroundColor,
                        value: NSColor.quaternaryLabelColor.withAlphaComponent(0.14),
                        range: range
                    )
                }
                if intent.contains(.strikethrough) {
                    piece.addAttribute(
                        .strikethroughStyle,
                        value: NSUnderlineStyle.single.rawValue,
                        range: range
                    )
                }
            }

            if let link = run.link {
                piece.addAttribute(.link, value: link, range: range)
                piece.addAttribute(.foregroundColor, value: NSColor.linkColor, range: range)
            }

            piece.addAttribute(.font, value: runFont, range: range)
            result.append(piece)
        }
        return result
    }

    // MARK: - Helpers

    private static func bodyStyle(_ typography: ChatTypography) -> NSMutableParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3
        style.paragraphSpacing = 9 * typography.scale
        return style
    }

    private static func appendNewlineIfNeeded(
        to result: NSMutableAttributedString,
        style: NSParagraphStyle,
        isLast: Bool
    ) {
        guard !isLast else { return }
        result.append(
            NSAttributedString(string: "\n", attributes: [.paragraphStyle: style])
        )
    }
}

/// Draws a full-width 1 pt horizontal rule inside the text layout.
private final class SeparatorAttachmentCell: NSTextAttachmentCell {
    override func cellSize() -> NSSize {
        NSSize(width: 1, height: 12)
    }

    override func cellFrame(
        for textContainer: NSTextContainer,
        proposedLineFragment lineFrag: NSRect,
        glyphPosition position: NSPoint,
        characterIndex charIndex: Int
    ) -> NSRect {
        NSRect(x: 0, y: 5, width: max(1, lineFrag.width), height: 1)
    }

    override func draw(withFrame cellFrame: NSRect, in controlView: NSView?) {
        NSColor.separatorColor.setFill()
        NSBezierPath(rect: NSRect(x: cellFrame.minX, y: cellFrame.midY, width: cellFrame.width, height: 1)).fill()
    }
}
