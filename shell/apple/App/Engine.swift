import Foundation

struct Engine {
    private let mods = Bundle.main.resourceURL!.appendingPathComponent("Mods")
    let data: URL
    let cache: URL

    init() {
        #if os(macOS) || targetEnvironment(simulator)
        if let root = ProcessInfo.processInfo.environment["FAUX_APP_DATA"] {
            data = URL(fileURLWithPath: root, isDirectory: true)
            cache = data.appendingPathComponent("Cache")
            return
        }
        #endif
        let files = FileManager.default
        data = files.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("Faux")
        cache = files.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("Faux")
    }

    func request(_ message: String) throws -> String {
        let reply = faux_apple_request(message, mods.path, data.path, cache.path)
        defer { faux_apple_free(reply) }
        return String(cString: reply)
    }
}
