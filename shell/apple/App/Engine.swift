import Foundation

struct Engine {
    let sources: URL
    private let game = ["data", "model", "currents", "production", "weather", "rays", "commands", "render", "setup"]

    func request(_ message: String) throws -> String {
        let data = Data(message.utf8)
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw CocoaError(.propertyListReadCorrupt)
        }
        var payload = message
        if object["op"] as? String == "load" {
            let enabled = object["enabled"] as? [String] ?? []
            let paths = ["std/core", "std/shell"] + game.map { "game/\($0)" } + enabled.map { "mods/\($0)" }
            let files: [[String: Any]] = try paths.map { path in
                let name = path + ".fx"
                guard path.split(separator: "/").count == 2 else { throw CocoaError(.fileReadInvalidFileName) }
                return ["path": name, "text": try String(contentsOf: sources.appendingPathComponent(name), encoding: .utf8), "mod": path.hasPrefix("mods/")]
            }
            let load: [String: Any] = ["op": "load", "files": files, "setup": "tidegarden.setup.new_game"]
            payload = String(decoding: try JSONSerialization.data(withJSONObject: load), as: UTF8.self)
        }
        let reply = payload.withCString { faux_apple_request($0) }
        defer { faux_apple_free(reply) }
        return String(cString: reply)
    }
}
