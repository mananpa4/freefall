import SwiftUI
import UIKit

/// One question about one screenshot.
@MainActor
final class Guide: ObservableObject {
    /// A drawing; places are fractions of the picture.
    struct Mark: Identifiable {
        let id = UUID()
        let verb: String
        let label: String
        private let numbers: [String: Double]

        init(_ m: Brain.Message) {
            verb = m["verb"] as? String ?? ""
            label = m["label"] as? String ?? ""
            numbers = m.compactMapValues { $0 as? Double }
        }

        func point(_ x: String, _ y: String, in size: CGSize) -> CGPoint {
            CGPoint(x: (numbers[x] ?? 0) * size.width, y: (numbers[y] ?? 0) * size.height)
        }
    }

    @Published var picture: UIImage?
    @Published private(set) var answer = ""
    @Published private(set) var marks: [Mark] = []
    @Published private(set) var working = false

    private let net = Net()
    private var brain: Brain?
    /// The first "working" off only says that a new session is idle.
    private var started = false
    private var listener: Task<Void, Never>?

    func ask(_ text: String, provider: String, key: String) {
        guard let jpeg = picture.flatMap(Guide.jpeg) else { return }
        stop()
        answer = ""
        marks = []
        let vendor = provider.split(separator: ":").first.map(String.init) ?? ""
        let data = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        do {
            let brain = try Brain(settings: [
                "provider": provider,
                "keys": [vendor: key],
                "mode": "guide",
                "acts": false, // iOS lets no app control another one
                "language": Locale.current.language.languageCode?.identifier ?? "",
                "data_dir": data.path,
            ])
            self.brain = brain
            working = true
            guard brain.frame(jpeg), brain.send(["op": "say", "text": text]) else {
                working = false
                return
            }
            listener = Task.detached { [weak self] in
                while !Task.isCancelled {
                    if let m = brain.next() { await self?.handle(m, from: brain) }
                }
            }
        } catch let failure as Brain.Failure {
            answer = failure.reason
        } catch {
            answer = error.localizedDescription
        }
    }

    func stop() {
        brain?.send(["op": "stop"])
        listener?.cancel()
        listener = nil
        net.cancelAll()
        brain = nil
        working = false
        started = false
    }

    private func handle(_ m: Brain.Message, from sender: Brain) {
        guard sender === brain else { return }
        switch m["op"] as? String {
        case "http": net.start(m, for: sender)
        case "http_cancel": (m["id"] as? Int).map(net.cancel)
        case "say": add(m["text"])
        case "error": add(m["message"])
        case "draw":
            let mark = Mark(m)
            if mark.verb == "clear" { marks = [] } else { marks.append(mark) }
        case "working":
            let on = m["on"] as? Bool ?? false
            if started, !on { stop() } else { started = on }
        default: break
        }
    }

    private func add(_ text: Any?) {
        guard let text = text as? String, !text.isEmpty else { return }
        answer += (answer.isEmpty ? "" : "\n") + text
    }

    private static func jpeg(_ image: UIImage) -> Data? {
        let scale = min(1, 1280 / max(image.size.width, image.size.height))
        let size = CGSize(width: image.size.width * scale, height: image.size.height * scale)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        return UIGraphicsImageRenderer(size: size, format: format).jpegData(withCompressionQuality: 0.8) { _ in
            image.draw(in: CGRect(origin: .zero, size: size))
        }
    }
}
