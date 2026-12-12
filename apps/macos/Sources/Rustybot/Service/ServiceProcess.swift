import Foundation

@MainActor
final class ServiceProcess {
    private var process: Process?
    private let socketPath: String
    private let logPath: String
    private let weightsPath: String

    init() {
        let root = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".rustybot")
        socketPath = root.appendingPathComponent("run/rustybot.sock").path
        logPath = root.appendingPathComponent("logs/helper.log").path
        weightsPath = root.appendingPathComponent("weights").path
    }

    var isRunning: Bool {
        process?.isRunning == true
    }

    func startIfNeeded(fake: Bool = false) throws {
        if isRunning { return }
        guard let executable = helperExecutable() else {
            throw NSError(
                domain: "Rustybot",
                code: 2,
                userInfo: [NSLocalizedDescriptionKey: "rustybot-service was not found. Build it with `cargo build --release -p rustybot-service`."]
            )
        }
        let fileManager = FileManager.default
        try fileManager.createDirectory(
            atPath: (logPath as NSString).deletingLastPathComponent,
            withIntermediateDirectories: true
        )
        try fileManager.createDirectory(
            atPath: (socketPath as NSString).deletingLastPathComponent,
            withIntermediateDirectories: true
        )
        if !fileManager.fileExists(atPath: logPath) {
            fileManager.createFile(atPath: logPath, contents: nil)
        }

        let process = Process()
        process.executableURL = executable
        var arguments = [
            "--socket", socketPath,
            "--tenant", "local",
            "--parent-pid", String(ProcessInfo.processInfo.processIdentifier),
            "--log-level", "info",
        ]
        if fake { arguments.append("--fake") }
        process.arguments = arguments
        var environment = ProcessInfo.processInfo.environment
        environment["HF_HOME"] = weightsPath
        if environment["RUSTYBOT_WEIGHTS_DIR"] == nil {
            environment["RUSTYBOT_WEIGHTS_DIR"] = weightsPath
        }
        process.environment = environment
        if let logHandle = FileHandle(forWritingAtPath: logPath) {
            logHandle.seekToEndOfFile()
            process.standardOutput = logHandle
            process.standardError = logHandle
        }
        try process.run()
        self.process = process
    }

    func stop() {
        process?.terminate()
        process = nil
    }

    private func helperExecutable() -> URL? {
        let bundle = Bundle.main.bundleURL
            .appendingPathComponent("Contents/Helpers/rustybot-service")
        if FileManager.default.isExecutableFile(atPath: bundle.path) {
            return bundle
        }
        if let override = ProcessInfo.processInfo.environment["RUSTYBOT_SERVICE_BIN"],
           FileManager.default.isExecutableFile(atPath: override) {
            return URL(fileURLWithPath: override)
        }
        let candidates = [
            "target/release/rustybot-service",
            "target/debug/rustybot-service",
            "../target/release/rustybot-service",
            "../target/debug/rustybot-service",
            "../../target/release/rustybot-service",
            "../../target/debug/rustybot-service",
        ]
        let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        for candidate in candidates {
            let url = root.appendingPathComponent(candidate)
            if FileManager.default.isExecutableFile(atPath: url.path) {
                return url
            }
        }
        return nil
    }
}
