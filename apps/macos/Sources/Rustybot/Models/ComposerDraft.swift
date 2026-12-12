import Observation

/// The composer's draft text. Owning it in an observable object lets
/// `ComposerView` be the only view invalidated on each keystroke; keeping it as
/// `@State` on `ChatView` re-rendered the whole conversation timeline.
@Observable
final class ComposerDraft {
    var text = ""
}
