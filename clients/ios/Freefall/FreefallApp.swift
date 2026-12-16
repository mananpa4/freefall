import PhotosUI
import SwiftUI

@main
struct FreefallApp: App {
    var body: some Scene {
        WindowGroup { ContentView() }
    }
}

struct ContentView: View {
    @StateObject private var guide = Guide()
    @AppStorage("provider") private var provider = ""
    @State private var key = ""
    @State private var request = ""
    @State private var picked: PhotosPickerItem?
    @State private var notice: LocalizedStringKey?

    var body: some View {
        Form {
            Section {
                Text("ios_about").font(.footnote)
                PhotosPicker("pick", selection: $picked, matching: .images)
                if let picture = guide.picture {
                    Image(uiImage: picture).resizable().scaledToFit()
                        .overlay { Marks(marks: guide.marks) }
                }
                TextField("request_hint", text: $request, axis: .vertical)
                if guide.working {
                    HStack {
                        ProgressView()
                        Text("working")
                        Spacer()
                        Button("stop", role: .destructive) { guide.stop() }
                    }
                } else {
                    Button("start", action: start).disabled(guide.picture == nil || request.isEmpty)
                }
                if let notice { Text(notice).foregroundStyle(.red) }
                if !guide.answer.isEmpty { Text(verbatim: guide.answer).textSelection(.enabled) }
            }
            Section("model") {
                TextField("model_hint", text: $provider).textInputAutocapitalization(.never).autocorrectionDisabled()
                SecureField("key_hint", text: $key)
                Button("save") {
                    if Keychain.save(key.trimmingCharacters(in: .whitespacesAndNewlines), vendor: vendor) { key = "" }
                }
                .disabled(key.isEmpty || vendor.isEmpty)
            }
        }
        .onChange(of: picked) { _, item in
            Task {
                guard let data = try? await item?.loadTransferable(type: Data.self) else { return }
                guide.stop()
                guide.picture = UIImage(data: data)
            }
        }
    }

    private var vendor: String { provider.split(separator: ":").first.map(String.init) ?? "" }

    private func start() {
        guard let key = Keychain.load(vendor: vendor) else {
            notice = "need_model"
            return
        }
        notice = nil
        guide.ask(request, provider: provider.trimmingCharacters(in: .whitespaces), key: key)
    }
}

/// What the brain drew on the picture.
private struct Marks: View {
    let marks: [Guide.Mark]

    var body: some View {
        Canvas { context, size in
            for m in marks {
                let at = m.point("x", "y", in: size)
                var path = Path()
                var label = at
                switch m.verb {
                case "point": path.addEllipse(in: CGRect(x: at.x - 18, y: at.y - 18, width: 36, height: 36))
                case "circle":
                    let r = m.point("r", "y", in: size).x
                    path.addEllipse(in: CGRect(x: at.x - r, y: at.y - r, width: 2 * r, height: 2 * r))
                case "highlight":
                    let far = m.point("w", "h", in: size)
                    path.addRect(CGRect(x: at.x, y: at.y, width: far.x, height: far.y))
                case "arrow":
                    let (from, to) = (m.point("x1", "y1", in: size), m.point("x2", "y2", in: size))
                    let angle = atan2(to.y - from.y, to.x - from.x)
                    path.move(to: from)
                    path.addLine(to: to)
                    for side in [2.6, -2.6] {
                        path.move(to: to)
                        path.addLine(to: CGPoint(x: to.x + 14 * cos(angle + side), y: to.y + 14 * sin(angle + side)))
                    }
                    label = to
                default: continue
                }
                context.stroke(path, with: .color(.red), lineWidth: 3)
                context.draw(Text(verbatim: m.label).bold().foregroundStyle(.red), at: CGPoint(x: label.x, y: label.y - 28))
            }
        }
        .allowsHitTesting(false)
    }
}
