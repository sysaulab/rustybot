import AppKit
import CoreText
import SwiftUI

/// The chat's typography. SwiftUI's semantic fonts do not scale with
/// `dynamicTypeSize` on macOS, so the fonts are derived from AppKit's preferred
/// text styles and multiplied by an app-owned scale.
struct ChatTypography: Equatable, Sendable {
    let scale: CGFloat

    private func font(_ style: NSFont.TextStyle) -> Font {
        let base = NSFont.preferredFont(forTextStyle: style)
        let scaled = NSFont(
            descriptor: base.fontDescriptor,
            size: base.pointSize * scale
        ) ?? base
        return Font(scaled as CTFont)
    }

    private func monospaced(_ style: NSFont.TextStyle) -> Font {
        let base = NSFont.preferredFont(forTextStyle: style)
        let font = NSFont.monospacedSystemFont(
            ofSize: base.pointSize * scale,
            weight: .regular
        )
        return Font(font as CTFont)
    }

    var body: Font { font(.body) }
    var callout: Font { font(.callout) }
    var caption: Font { font(.caption1) }
    var caption2: Font { font(.caption2) }
    var headline: Font { font(.headline) }
    var title2: Font { font(.title2) }
    var title3: Font { font(.title3) }
    var title3Bold: Font { font(.title3).bold() }
    var monospacedCallout: Font { monospaced(.callout) }
    var monospacedCaption: Font { monospaced(.caption1) }

    var lineHeight: CGFloat { 20 * scale }
    var editorChrome: CGFloat { 18 * scale }
    var composerHorizontalInset: CGFloat { 10 * scale }
    var composerVerticalInset: CGFloat { 6 * scale }
    var placeholderHorizontalInset: CGFloat { 15 * scale }
    var placeholderVerticalInset: CGFloat { 11 * scale }
    var processIconSize: CGFloat { 11 * scale }
}

private struct ChatTypographyKey: EnvironmentKey {
    static let defaultValue = ChatTypography(scale: 1)
}

extension EnvironmentValues {
    var chatTypography: ChatTypography {
        get { self[ChatTypographyKey.self] }
        set { self[ChatTypographyKey.self] = newValue }
    }
}
