import Foundation

/// The Rust brain (clients/mobile); its messages are listed in src/lib.rs there.
final class Brain: @unchecked Sendable {
    struct Failure: Error { let reason: String }

    typealias Message = [String: Any]

    // The library is thread safe. The pointer is freed in deinit, when no call
    // can still hold this object.
    private let phone: OpaquePointer

    init(settings: Message) throws {
        var error: UnsafeMutablePointer<CChar>?
        guard let phone = freefall_new(Brain.text(settings), &error) else {
            defer { freefall_text_free(error) }
            throw Failure(reason: error.map { String(cString: $0) } ?? "unknown")
        }
        self.phone = phone
    }

    deinit { freefall_free(phone) }

    @discardableResult
    func send(_ message: Message) -> Bool {
        freefall_send(phone, Brain.text(message))
    }

    func frame(_ jpeg: Data, about: Message = [:]) -> Bool {
        jpeg.withUnsafeBytes { bytes in
            freefall_frame(phone, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, Brain.text(about))
        }
    }

    /// The next message, or nil after a short wait.
    func next() -> Message? {
        guard let text = freefall_next(phone, 200) else { return nil }
        defer { freefall_text_free(text) }
        return (try? JSONSerialization.jsonObject(with: Data(String(cString: text).utf8))) as? Message
    }

    private static func text(_ message: Message) -> String {
        let data = (try? JSONSerialization.data(withJSONObject: message)) ?? Data("{}".utf8)
        return String(decoding: data, as: UTF8.self)
    }
}
