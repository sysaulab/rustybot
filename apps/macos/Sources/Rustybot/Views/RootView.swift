import SwiftUI

struct RootView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc

    var body: some View {
        Group {
            switch app.connection {
            case .starting:
                VStack(spacing: 14) {
                    ProgressView()
                    Text(loc.t("Starting the memory engine…"))
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            case .failed(let message):
                ConnectionFailureView(message: message)
            case .ready:
                if app.onboardingComplete {
                    ChatView()
                } else {
                    OnboardingView()
                }
            }
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .overlay(alignment: .bottom) {
            if let banner = app.banner {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill")
                    Text(banner).lineLimit(2)
                    Spacer()
                    Button(loc.t("Dismiss")) { app.banner = nil }
                        .buttonStyle(.link)
                }
                .font(.callout)
                .padding(12)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
                .padding(16)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
    }
}

struct ConnectionFailureView: View {
    @Environment(AppState.self) private var app
    @Environment(\.loc) private var loc
    let message: String

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "bolt.horizontal.circle")
                .font(.system(size: 42))
                .foregroundStyle(.secondary)
            Text(loc.t("Engine unavailable"))
                .font(.title2.weight(.semibold))
            Text(message)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 420)
            HStack {
                Button(loc.t("Retry")) {
                    Task { await app.retryConnection() }
                }
                .buttonStyle(.borderedProminent)
                Button(loc.t("Open Logs")) { app.openLogs() }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(40)
    }
}
