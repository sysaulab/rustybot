import AppKit
import SwiftUI

@main
struct RustybotApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @State private var app = AppState()

    var body: some Scene {
        Window("Rustybot", id: "main") {
            LocalizedRoot { RootView() }
                .environment(app)
                .task { await app.start() }
                .frame(minWidth: 760, minHeight: 520)
        }
        .defaultSize(width: 1120, height: 780)
        .windowResizability(.contentMinSize)
        .commands {
            CommandMenu(Text(app.t("Chat"))) {
                Button {
                    app.stop()
                } label: {
                    Text(app.t("Stop Response"))
                }
                .keyboardShortcut(".", modifiers: .command)
                .disabled(!app.isStreaming)

                OpenMemoryInspectorCommand(title: app.t("Open Memory Inspector"))

                Divider()

                Button {
                    Task { await app.refreshInspector() }
                } label: {
                    Text(app.t("Refresh Memory"))
                }
                .keyboardShortcut("r", modifiers: .command)
            }

            CommandGroup(after: .toolbar) {
                Divider()

                Button {
                    app.increaseChatFontSize()
                } label: {
                    Text(app.t("Increase Font Size"))
                }
                .keyboardShortcut("=", modifiers: .command)
                .disabled(!app.chatFontScale.canIncrease)

                Button {
                    app.decreaseChatFontSize()
                } label: {
                    Text(app.t("Decrease Font Size"))
                }
                .keyboardShortcut("-", modifiers: .command)
                .disabled(!app.chatFontScale.canDecrease)

                Button {
                    app.resetChatFontSize()
                } label: {
                    Text(app.t("Reset Font Size"))
                }
                .keyboardShortcut("0", modifiers: .command)
                .disabled(app.chatFontScale.isDefault)
            }
        }

        MenuBarExtra {
            LocalizedRoot { MenuBarContent() }
                .environment(app)
        } label: {
            TrayLabel()
        }
        .menuBarExtraStyle(.menu)

        Settings {
            LocalizedRoot { SettingsView() }
                .environment(app)
                .frame(width: 680, height: 560)
        }

        Window("Memory", id: "memory") {
            LocalizedRoot { MemoryInspectorView() }
                .environment(app)
                .frame(minWidth: 360, minHeight: 480)
        }
        .defaultSize(width: 420, height: 640)
        .windowResizability(.contentMinSize)
    }
}

@MainActor
final class WindowBridge {
    static let shared = WindowBridge()
    var open: (() -> Void)?

    private init() {}
}

@MainActor
private func installWindowBridge(_ openWindow: OpenWindowAction) {
    WindowBridge.shared.open = {
        openWindow(id: "main")
        if let window = NSApp.windows.first(where: {
            $0.identifier?.rawValue == "main" || $0.title == "Rustybot"
        }) {
            window.deminiaturize(nil)
            window.makeKeyAndOrderFront(nil)
        }
    }
}

struct OpenMemoryInspectorCommand: View {
    @Environment(\.openWindow) private var openWindow
    let title: String

    var body: some View {
        Button {
            openWindow(id: "memory")
        } label: {
            Text(title)
        }
        .keyboardShortcut("m", modifiers: [.command, .shift])
    }
}

struct TrayLabel: View {
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Group {
            if let image = TrayIcon.image {
                Image(nsImage: image)
                    .renderingMode(.template)
            } else {
                Image(systemName: "brain.head.profile")
            }
        }
        .onAppear {
            installWindowBridge(openWindow)
        }
    }
}

enum TrayIcon {
    @MainActor static var image: NSImage? {
        guard let url = Bundle.main.url(forResource: "trayicon", withExtension: "svg"),
              let image = NSImage(contentsOf: url) else {
            return nil
        }
        image.isTemplate = true
        image.size = NSSize(width: 18, height: 18)
        return image
    }
}

struct MenuBarContent: View {
    @Environment(AppState.self) private var app
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Text("\(app.botName) · \(app.modelName)")
            .font(.caption)
            .foregroundStyle(.secondary)

        Divider()

        Button {
            installWindowBridge(openWindow)
            WindowBridge.shared.open?()
            NSApp.activate(ignoringOtherApps: true)
        } label: {
            Text(app.t("Open Rustybot"))
        }

        SettingsLink {
            Text(app.t("Settings…"))
        }

        Divider()

        Button {
            NSApp.terminate(nil)
        } label: {
            Text(app.t("Quit Rustybot"))
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }

    func applicationShouldHandleReopen(
        _ sender: NSApplication,
        hasVisibleWindows flag: Bool
    ) -> Bool {
        if !flag {
            WindowBridge.shared.open?()
            NSApp.activate(ignoringOtherApps: true)
        }
        return true
    }
}
