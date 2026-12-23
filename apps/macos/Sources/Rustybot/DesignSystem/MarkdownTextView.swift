import AppKit
import SwiftUI

/// A read-only, selectable text surface for one assistant reply. Rendering the
/// whole reply in a single `NSTextView` lets selection, ⌘A and ⌘C span every
/// markdown block instead of stopping at a paragraph boundary.
struct MarkdownTextView: NSViewRepresentable {
    let text: String
    let typography: ChatTypography
    let codeLabel: String

    func makeCoordinator() -> Coordinator {
        Coordinator(text: text, typography: typography, codeLabel: codeLabel)
    }

    func makeNSView(context: Context) -> SelectableTextView {
        let textView = SelectableTextView(usingTextLayoutManager: false)
        textView.isEditable = false
        textView.isSelectable = true
        textView.isRichText = true
        textView.drawsBackground = false
        textView.backgroundColor = .clear
        textView.textColor = .labelColor
        textView.textContainerInset = .zero
        textView.textContainer?.lineFragmentPadding = 0
        // Content-sized (non-scrolling) layout: the container tracks the width
        // SwiftUI proposes and grows to the full content height. The clamps below
        // are required: without them the content-sized text view resizes its own
        // frame mid-layout-pass, which invalidates SwiftUI's hosting constraints
        // and crashes via -[NSWindow _postWindowNeedsUpdateConstraints].
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.minSize = .zero
        textView.maxSize = NSSize(
            width: CGFloat.greatestFiniteMagnitude,
            height: CGFloat.greatestFiniteMagnitude
        )
        textView.textContainer?.widthTracksTextView = true
        textView.textContainer?.heightTracksTextView = false
        textView.textContainer?.containerSize = NSSize(
            width: 0,
            height: CGFloat.greatestFiniteMagnitude
        )
        textView.focusRingType = .none
        textView.linkTextAttributes = [
            .foregroundColor: NSColor.linkColor,
            .underlineStyle: NSUnderlineStyle.single.rawValue,
            .cursor: NSCursor.pointingHand,
        ]
        textView.delegate = context.coordinator
        context.coordinator.apply(to: textView)
        return textView
    }

    func updateNSView(_ textView: SelectableTextView, context: Context) {
        context.coordinator.update(
            text: text,
            typography: typography,
            codeLabel: codeLabel,
            to: textView
        )
    }

    func sizeThatFits(
        _ proposal: ProposedViewSize,
        nsView: SelectableTextView,
        context: Context
    ) -> CGSize? {
        // Pure measurement: derive the width, then measure the input text with
        // a detached layout manager. This must not mutate `nsView`, which
        // AppKit can re-measure in the middle of a layout pass (for example
        // when the inspector split view resizes the chat pane).
        let width: CGFloat
        if let proposed = proposal.width, proposed.isFinite, proposed > 0 {
            width = proposed
        } else if nsView.bounds.width > 0 {
            width = nsView.bounds.width
        } else if let superWidth = nsView.superview?.bounds.width, superWidth > 0 {
            width = superWidth
        } else {
            return nil
        }

        let height = context.coordinator.measuredHeight(
            width: width,
            inset: nsView.textContainerInset,
            text: text,
            typography: typography,
            codeLabel: codeLabel
        )
        return CGSize(width: width, height: height)
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var text: String
        var typography: ChatTypography
        var codeLabel: String

        // Tracks the inputs the built attributed string was produced from.
        private var builtText: String?
        private var builtScale: CGFloat?
        private var builtCodeLabel: String?

        // Tracks the inputs last written into the live text view.
        private var appliedText: String?
        private var appliedScale: CGFloat?
        private var appliedCodeLabel: String?

        // Cached built string for the current inputs, reused by both the
        // measurement path and `apply`.
        private var built: NSAttributedString?

        // Measurement runs on a fully detached text stack (its own storage,
        // layout manager and container) so SwiftUI's width probes never touch
        // the live text view. Heights are cached per revision and width;
        // SwiftUI measures the same view many times per pass, and historical
        // replies never change.
        private var revision: UInt64 = 0
        private var cachedHeights: [MeasurementKey: CGFloat] = [:]
        private var measurementStorage: NSTextStorage?
        private var measurementManager: NSLayoutManager?
        private var measurementContainer: NSTextContainer?

        private struct MeasurementKey: Hashable {
            let revision: UInt64
            let usableWidth: CGFloat
        }

        init(text: String, typography: ChatTypography, codeLabel: String) {
            self.text = text
            self.typography = typography
            self.codeLabel = codeLabel
        }

        func update(
            text: String,
            typography: ChatTypography,
            codeLabel: String,
            to view: NSTextView
        ) {
            self.text = text
            self.typography = typography
            self.codeLabel = codeLabel
            apply(to: view)
        }

        func measuredHeight(
            width: CGFloat,
            inset: NSSize,
            text: String,
            typography: ChatTypography,
            codeLabel: String
        ) -> CGFloat {
            let attributed = buildIfNeeded(
                text: text,
                typography: typography,
                codeLabel: codeLabel
            )
            let usableWidth = max(1, width - inset.width * 2)
            let key = MeasurementKey(revision: revision, usableWidth: usableWidth)
            if let cached = cachedHeights[key] { return cached }

            let (layoutManager, container) = measurementLayout(for: attributed)
            container.containerSize = NSSize(
                width: usableWidth,
                height: CGFloat.greatestFiniteMagnitude
            )
            layoutManager.ensureLayout(for: container)
            let used = layoutManager.usedRect(for: container)
            // The small epsilon keeps text-block borders drawn at the last line
            // from being clipped.
            let height = max(1, ceil(used.height) + inset.height * 2 + 4)

            if cachedHeights.count >= 16 { cachedHeights.removeAll(keepingCapacity: true) }
            cachedHeights[key] = height
            return height
        }

        private func buildIfNeeded(
            text: String,
            typography: ChatTypography,
            codeLabel: String
        ) -> NSAttributedString {
            let scale = typography.scale
            if let built, builtText == text, builtScale == scale, builtCodeLabel == codeLabel {
                return built
            }

            let attributed = MarkdownAttributedStringBuilder.build(
                text: text,
                typography: typography,
                codeLabel: codeLabel
            )
            built = attributed
            builtText = text
            builtScale = scale
            builtCodeLabel = codeLabel

            revision &+= 1
            cachedHeights.removeAll(keepingCapacity: true)
            measurementStorage = nil
            measurementManager = nil
            measurementContainer = nil
            return attributed
        }

        private func measurementLayout(
            for attributed: NSAttributedString
        ) -> (NSLayoutManager, NSTextContainer) {
            if let manager = measurementManager,
               let container = measurementContainer {
                return (manager, container)
            }

            // Detached stack: its own storage, never the live text view's.
            let storage = NSTextStorage(attributedString: attributed)
            let container = NSTextContainer(
                size: NSSize(width: 1, height: CGFloat.greatestFiniteMagnitude)
            )
            container.lineFragmentPadding = 0
            container.widthTracksTextView = false
            container.heightTracksTextView = false

            let manager = NSLayoutManager()
            // usedRect must cover the whole text, not just the visible part.
            manager.allowsNonContiguousLayout = false
            manager.addTextContainer(container)
            storage.addLayoutManager(manager)

            measurementStorage = storage
            measurementManager = manager
            measurementContainer = container
            return (manager, container)
        }

        func apply(to view: NSTextView) {
            let scale = typography.scale
            guard appliedText != text
                || appliedScale != scale
                || appliedCodeLabel != codeLabel
            else { return }

            let attributed = buildIfNeeded(
                text: text,
                typography: typography,
                codeLabel: codeLabel
            )
            guard let storage = view.textStorage else { return }

            let selection = view.selectedRange()
            storage.beginEditing()
            storage.setAttributedString(attributed)
            storage.endEditing()

            let length = storage.length
            let location = min(selection.location, length)
            let selectedLength = min(selection.length, length - location)
            view.setSelectedRange(NSRange(location: location, length: selectedLength))

            appliedText = text
            appliedScale = scale
            appliedCodeLabel = codeLabel
            view.needsDisplay = true
        }

        func textView(
            _ textView: NSTextView,
            clickedOnLink link: Any,
            at charIndex: Int
        ) -> Bool {
            let url: URL?
            if let value = link as? URL {
                url = value
            } else if let value = link as? String {
                url = URL(string: value)
            } else {
                url = nil
            }

            guard let url,
                  ["http", "https", "mailto"].contains(url.scheme?.lowercased() ?? "")
            else { return false }

            NSWorkspace.shared.open(url)
            return true
        }
    }
}

/// Keeps the conversation's `ScrollView` scrollable when the pointer is over
/// reply text; a standalone text view has nothing of its own to scroll.
final class SelectableTextView: NSTextView {
    override func scrollWheel(with event: NSEvent) {
        if let nextResponder {
            nextResponder.scrollWheel(with: event)
        } else {
            super.scrollWheel(with: event)
        }
    }
}
