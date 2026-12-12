import CoreGraphics
import Foundation

/// App-owned chat text scale.
///
/// SwiftUI's Dynamic Type is inert on macOS, so the app applies its own
/// multiplier to the chat typography. Level 0 is the system default at 1.00.
struct ChatFontScale: Equatable, Sendable {
    static let storageKey = "rustybot.chatFontLevel"
    static let minLevel = -3
    static let maxLevel = 6
    static let defaultLevel = 0

    static let multipliers: [CGFloat] = [
        0.80, 0.86, 0.93, 1.00, 1.07,
        1.15, 1.24, 1.34, 1.45, 1.60,
    ]

    let level: Int

    init(level: Int = ChatFontScale.defaultLevel) {
        self.level = min(max(level, Self.minLevel), Self.maxLevel)
    }

    var scale: CGFloat {
        Self.multipliers[level - Self.minLevel]
    }

    var canIncrease: Bool { level < Self.maxLevel }
    var canDecrease: Bool { level > Self.minLevel }
    var isDefault: Bool { level == Self.defaultLevel }
}
