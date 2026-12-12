import Darwin
import Foundation
import RustybotKit

enum ServiceClientError: Error, LocalizedError {
    case notConnected
    case connectionClosed
    case timeout
    case server(code: String?, message: String)
    case invalidResponse

    var errorDescription: String? {
        switch self {
        case .notConnected: return "The engine helper is not connected."
        case .connectionClosed: return "The engine helper closed the connection."
        case .timeout: return "The engine helper did not respond in time."
        case .server(_, let message): return message
        case .invalidResponse: return "The engine helper returned an invalid response."
        }
    }
}

/// Persistent NDJSON client for the Rust helper over a Unix socket.
actor ServiceClient {
    private var fd: Int32 = -1
    private var handle: FileHandle?
    private var ndjson = NDJSONDecoder()
    private var pending: [String: CheckedContinuation<ServiceEnvelope, Error>] = [:]
    private var streams: [String: AsyncThrowingStream<ServiceEnvelope, Error>.Continuation] = [:]

    func connect(path: String) throws {
        closeInternal()
        let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else {
            throw ServiceClientError.server(code: nil, message: "could not create a Unix socket")
        }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = path.utf8CString
        guard pathBytes.count <= MemoryLayout.size(ofValue: address.sun_path) else {
            Darwin.close(descriptor)
            throw ServiceClientError.server(code: nil, message: "socket path is too long")
        }
        withUnsafeMutablePointer(to: &address.sun_path) { pointer in
            pointer.withMemoryRebound(to: CChar.self, capacity: pathBytes.count) { destination in
                pathBytes.withUnsafeBufferPointer { source in
                    destination.update(from: source.baseAddress!, count: pathBytes.count)
                }
            }
        }
        let result = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { socketAddress in
                Darwin.connect(descriptor, socketAddress, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard result == 0 else {
            let code = errno
            Darwin.close(descriptor)
            throw ServiceClientError.server(
                code: nil,
                message: "could not connect to \(path) (errno \(code))"
            )
        }
        fd = descriptor
        ndjson.reset()
        let fileHandle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: false)
        handle = fileHandle
        fileHandle.readabilityHandler = { [weak self] readable in
            let data = readable.availableData
            if data.isEmpty {
                readable.readabilityHandler = nil
                Task { await self?.connectionClosed() }
            } else {
                Task { await self?.receive(data) }
            }
        }
    }

    func close() {
        closeInternal()
        connectionClosed()
    }

    func request<T: Decodable>(
        _ method: String,
        params: JSONValue = .object([:]),
        as type: T.Type
    ) async throws -> T {
        let id = UUID().uuidString
        let envelope = RequestEnvelope(id: id, method: method, params: params)
        let response: ServiceEnvelope = try await withCheckedThrowingContinuation { continuation in
            pending[id] = continuation
            Task {
                do {
                    try await self.send(envelope)
                } catch {
                    await self.fail(id: id, error: error)
                }
            }
            Task {
                try? await Task.sleep(nanoseconds: 60_000_000_000)
                await self.fail(id: id, error: ServiceClientError.timeout)
            }
        }
        guard response.ok == true, let result = response.result else {
            throw ServiceClientError.server(
                code: response.error?.code,
                message: response.error?.message ?? "request failed"
            )
        }
        return try result.decode(T.self)
    }

    nonisolated func stream(_ method: String, params: JSONValue = .object([:])) -> AsyncThrowingStream<ServiceEnvelope, Error> {
        let id = UUID().uuidString
        let envelope = RequestEnvelope(id: id, method: method, params: params)
        return AsyncThrowingStream { continuation in
            continuation.onTermination = { [weak self] _ in
                Task { await self?.removeStream(id) }
            }
            Task {
                await self.registerAndSend(id: id, envelope: envelope, continuation: continuation)
            }
        }
    }

    private func registerAndSend(
        id: String,
        envelope: RequestEnvelope,
        continuation: AsyncThrowingStream<ServiceEnvelope, Error>.Continuation
    ) async {
        streams[id] = continuation
        do {
            try await send(envelope)
        } catch {
            streams.removeValue(forKey: id)
            continuation.finish(throwing: error)
        }
    }

    private func removeStream(_ id: String) {
        streams.removeValue(forKey: id)
    }

    private func send(_ envelope: RequestEnvelope) throws {
        guard fd >= 0 else { throw ServiceClientError.notConnected }
        var data = try JSONEncoder().encode(envelope)
        data.append(0x0A)
        try data.withUnsafeBytes { raw in
            var offset = 0
            while offset < raw.count {
                let written = Darwin.write(fd, raw.baseAddress!.advanced(by: offset), raw.count - offset)
                if written <= 0 {
                    throw ServiceClientError.connectionClosed
                }
                offset += written
            }
        }
    }

    private func receive(_ data: Data) {
        let decoder = JSONDecoder()
        for line in ndjson.append(data) {
            guard let envelope = try? decoder.decode(ServiceEnvelope.self, from: line),
                  let id = envelope.id else { continue }
            if let event = envelope.event {
                if event == "finished" || event == "cancelled" {
                    streams[id]?.yield(envelope)
                    streams[id]?.finish()
                    streams.removeValue(forKey: id)
                } else if let stream = streams[id] {
                    stream.yield(envelope)
                }
                continue
            }
            if envelope.ok == false {
                if let continuation = pending.removeValue(forKey: id) {
                    continuation.resume(returning: envelope)
                } else if let stream = streams.removeValue(forKey: id) {
                    stream.finish(throwing: ServiceClientError.server(
                        code: envelope.error?.code,
                        message: envelope.error?.message ?? "request failed"
                    ))
                }
                continue
            }
            if let continuation = pending.removeValue(forKey: id) {
                continuation.resume(returning: envelope)
            }
        }
    }

    private func fail(id: String, error: Error) {
        if let continuation = pending.removeValue(forKey: id) {
            continuation.resume(throwing: error)
        }
    }

    private func connectionClosed() {
        for (_, continuation) in pending {
            continuation.resume(throwing: ServiceClientError.connectionClosed)
        }
        pending.removeAll()
        for (_, stream) in streams {
            stream.finish(throwing: ServiceClientError.connectionClosed)
        }
        streams.removeAll()
        closeInternal()
    }

    private func closeInternal() {
        handle?.readabilityHandler = nil
        handle = nil
        if fd >= 0 {
            Darwin.close(fd)
            fd = -1
        }
    }
}
