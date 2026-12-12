import SwiftUI

struct MarkdownText: View {
    @Environment(\.chatTypography) private var typography
    @Environment(\.loc) private var loc
    let text: String

    var body: some View {
        MarkdownTextView(text: text, typography: typography, codeLabel: loc.t("code"))
    }
}
