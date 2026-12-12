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
        context.coordinator.updateInputs(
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
        // SwiftUI can measure before `updateNSView` runs; keep the storage in
        // sync so the measurement matches this representable. Normally a no-op.
        context.coordinator.updateInputs(
            text: text,
            typography: typography,
            codeLabel: codeLabel,
            to: nsView
        )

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
            storage: nsView.textStorage
        )
        return CGSize(width: width, height: height)
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var text: String
        var typography: ChatTypography
        var codeLabel: String

        private var lastText: String?
        private var lastScale: CGFloat?
        private var lastCodeLabel: String?

        // Measurement runs on a separate layout manager so SwiftUI's width
        // probes never disturb the live text view's own container. Heights are
        // cached per revision and width; SwiftUI measures the same view many
        // times per pass, and historical replies never change.
        private var revision: UInt64 = 0
        private var cachedHeights: [MeasurementKey: CGFloat] = [:]
        private var measurementManager: NSLayoutManager?
        private var measurementContainer: NSTextContainer?
        private var measurementStorage: NSTextStorage?

        private struct MeasurementKey: Hashable {
            let revision: UInt64
            let usableWidth: CGFloat
        }

        init(text: String, typography: ChatTypography, codeLabel: String) {
            self.text = text
            self.typography = typography
            self.codeLabel = codeLabel
        }

        func updateInputs(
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

        func measuredHeight(width: CGFloat, inset: NSSize, storage: NSTextStorage?) -> CGFloat {
            let usableWidth = max(1, width - inset.width * 2)
            let key = MeasurementKey(revision: revision, usableWidth: usableWidth)
            if let cached = cachedHeights[key] { return cached }

            guard let storage else { return max(1, inset.height * 2 + 4) }
            let (layoutManager, container) = measurementLayout(for: storage)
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

        private func measurementLayout(
            for storage: NSTextStorage
        ) -> (NSLayoutManager, NSTextContainer) {
            if let manager = measurementManager,
               let container = measurementContainer,
               measurementStorage === storage {
                return (manager, container)
            }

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

            measurementManager = manager
            measurementContainer = container
            measurementStorage = storage
            cachedHeights.removeAll(keepingCapacity: true)
            return (manager, container)
        }

        func apply(to view: NSTextView) {
            guard lastText != text
                || lastScale != typography.scale
                || lastCodeLabel != codeLabel
            else { return }

            guard let storage = view.textStorage else { return }

            let selection = view.selectedRange()
            let attributed = MarkdownAttributedStringBuilder.build(
                text: text,
                typography: typography,
                codeLabel: codeLabel
            )

            storage.beginEditing()
            storage.setAttributedString(attributed)
            storage.endEditing()

            let length = storage.length
            let location = min(selection.location, length)
            let selectedLength = min(selection.length, length - location)
            view.setSelectedRange(NSRange(location: location, length: selectedLength))

            lastText = text
            lastScale = typography.scale
            lastCodeLabel = codeLabel
            revision &+= 1
            cachedHeights.removeAll(keepingCapacity: true)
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
