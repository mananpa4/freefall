import Foundation

/// Sends the brain's requests with the phone's own HTTPS and certificates.
final class Net: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private var running: [Int: Task<Void, Never>] = [:]
    private lazy var session = URLSession(configuration: .ephemeral, delegate: self, delegateQueue: nil)

    func start(_ request: Brain.Message, for brain: Brain) {
        guard let id = request["id"] as? Int,
              let url = (request["url"] as? String).flatMap(URL.init(string:)), url.scheme == "https"
        else {
            brain.send(["op": "http", "id": request["id"] ?? 0, "end": true, "error": "only https"])
            return
        }
        var r = URLRequest(url: url, timeoutInterval: (request["timeout_ms"] as? Double ?? 120_000) / 1000)
        r.httpMethod = "POST"
        r.httpBody = Data((request["body"] as? String ?? "").utf8)
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.setValue("freefall", forHTTPHeaderField: "User-Agent")
        for (name, value) in request["headers"] as? [String: String] ?? [:] {
            r.setValue(value, forHTTPHeaderField: name)
        }
        let prepared = r
        lock.withLock {
            running[id] = Task {
                await self.run(prepared, id: id, brain: brain)
                self.lock.withLock { self.running[id] = nil }
            }
        }
    }

    func cancel(_ id: Int) {
        lock.withLock { running.removeValue(forKey: id) }?.cancel()
    }

    func cancelAll() {
        for id in lock.withLock({ Array(running.keys) }) { cancel(id) }
    }

    private func run(_ request: URLRequest, id: Int, brain: Brain) async {
        do {
            let (bytes, response) = try await session.bytes(for: request)
            let http = response as? HTTPURLResponse
            let type = http?.value(forHTTPHeaderField: "Content-Type") ?? ""
            brain.send(["op": "http", "id": id, "status": http?.statusCode ?? 0, "type": type])
            // Whole lines, so a character is never cut between two messages.
            var line = Data()
            for try await byte in bytes {
                line.append(byte)
                if byte == 0x0A {
                    brain.send(["op": "http", "id": id, "data": String(decoding: line, as: UTF8.self)])
                    line.removeAll(keepingCapacity: true)
                }
            }
            brain.send(["op": "http", "id": id, "data": String(decoding: line, as: UTF8.self), "end": true])
        } catch {
            // The kind of failure only: a message may hold the address.
            let code = (error as? URLError)?.code.rawValue ?? 0
            brain.send(["op": "http", "id": id, "end": true, "error": "network: \(code)"])
        }
    }

    // A redirect could carry the key to another host.
    func urlSession(
        _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest
    ) async -> URLRequest? {
        nil
    }
}
