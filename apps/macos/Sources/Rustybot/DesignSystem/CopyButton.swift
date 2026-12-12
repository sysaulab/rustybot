import AppKit
import SwiftUI

/// Copies the given text to the pasteboard and briefly confirms the action.
/// The title/confirmation strings are localization keys resolved through the
/// app-owned `Localizer`.
struct CopyButton: View {
    @Environment(\.loc) private var loc
    @Environment(\.chatTypography) private var typography
    let text: String
    let titleKey: String
    let copiedKey: String

    @State private var copied = false

    var body: some View {
        Button {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text, forType: .string)
            copied = true
        } label: {
            Label(
                loc.t(copied ? copiedKey : titleKey),
                systemImage: copied ? "checkmark" : "doc.on.doc"
            )
            .font(typography.caption)
            .foregroundStyle(.secondary)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(loc.t(titleKey))
        .accessibilityLabel(loc.t(copied ? copiedKey : titleKey))
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(nanoseconds: 1_200_000_000)
            copied = false
        }
    }
}
