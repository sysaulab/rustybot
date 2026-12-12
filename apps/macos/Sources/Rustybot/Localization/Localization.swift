import Foundation
import SwiftUI

/// Language preference shown in Settings. "System" follows macOS when it
/// prefers English, French, or Spanish; otherwise it falls back to English.
enum AppLanguagePreference: String, CaseIterable, Identifiable {
    case system
    case en
    case fr
    case es

    var id: String { rawValue }

    var effectiveCode: String {
        switch self {
        case .en: return "en"
        case .fr: return "fr"
        case .es: return "es"
        case .system: return Self.systemCode
        }
    }

    static var systemCode: String {
        for tag in Locale.preferredLanguages {
            let primary = tag
                .split(whereSeparator: { $0 == "-" || $0 == "_" })
                .first
                .map(String.init)?
                .lowercased()
            if let primary, ["en", "fr", "es"].contains(primary) {
                return primary
            }
        }
        return "en"
    }
}

/// Loads the app-owned Localizable.strings for one language. Keys are the
/// English source strings; missing translations fall back to English and then
/// to the key so the app never shows an empty label.
struct Localizer: Equatable {
    let language: String
    private let bundle: Bundle?

    static func == (lhs: Localizer, rhs: Localizer) -> Bool {
        lhs.language == rhs.language
    }

    init(language: String) {
        self.language = language
        guard let path = Bundle.main.path(forResource: language, ofType: "lproj") else {
            self.bundle = nil
            return
        }
        self.bundle = Bundle(path: path)
    }

    func t(_ key: String) -> String {
        bundle?.localizedString(forKey: key, value: key, table: nil) ?? key
    }

    func t(_ key: String, arguments: [CVarArg]) -> String {
        let format = t(key)
        return arguments.isEmpty ? format : String(format: format, arguments: arguments)
    }

    func t(_ key: String, _ args: CVarArg...) -> String {
        t(key, arguments: args)
    }
}

private struct LocalizerKey: EnvironmentKey {
    static let defaultValue = Localizer(language: "en")
}

extension EnvironmentValues {
    var loc: Localizer {
        get { self[LocalizerKey.self] }
        set { self[LocalizerKey.self] = newValue }
    }
}

/// Applies the active language to its content. Reading `app.effectiveLanguageCode`
/// here makes every localized view re-render when the language changes.
struct LocalizedRoot<Content: View>: View {
    @Environment(AppState.self) private var app
    private let content: Content

    init(@ViewBuilder content: () -> Content) {
        self.content = content()
    }

    var body: some View {
        content
            .environment(\.loc, Localizer(language: app.effectiveLanguageCode))
            .environment(\.locale, Locale(identifier: app.effectiveLanguageCode))
    }
}
