import SwiftUI

@main
struct Entry {
    @MainActor static func main() {
        #if os(macOS) || targetEnvironment(simulator)
        if CommandLine.arguments.contains("--verify") {
            do { try verify(); return }
            catch { print("验证失败：\(error)"); exit(1) }
        }
        #endif
        TideGarden.main()
    }
}

struct TideGarden: App {
    var body: some Scene {
        #if os(macOS)
        Window("潮庭", id: "game") { GameView() }
            .defaultSize(width: 1160, height: 760)
        #else
        WindowGroup("潮庭") { GameView() }
        #endif
    }
}
