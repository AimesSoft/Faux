import SwiftUI

private let benchmarking = CommandLine.arguments.contains("--benchmark")

private func benchmark() -> Never {
    do {
        let reply = try Engine().request(#"{"op":"benchmark"}"#)
        guard let result = try JSONSerialization.jsonObject(with: Data(reply.utf8)) as? [String: Any],
              result["frames"] as? Int == 2000, result["cases"] as? Int == 2 else {
            print("基准失败：\(reply)")
            exit(1)
        }
        print("FAUX_BENCH_OK \(reply)")
        fflush(stdout)
        exit(0)
    } catch {
        print("基准失败：\(error)")
        exit(1)
    }
}

@main
struct Entry {
    @MainActor static func main() {
        #if os(macOS) || targetEnvironment(simulator)
        if benchmarking { benchmark() }
        if CommandLine.arguments.contains("--verify") {
            do { try verify(); return }
            catch { print("验证失败：\(error)"); exit(1) }
        }
        #endif
        FauxStream.main()
    }
}

struct FauxStream: App {
    var body: some Scene {
        #if os(macOS)
        Window("Faux 流处理", id: "stream") { StreamView() }
            .defaultSize(width: 1160, height: 760)
        #else
        WindowGroup("Faux 流处理") {
            if benchmarking {
                // 先完成真机启动，长采样在工作线程执行，不创建网页或绘制场景。
                Color.clear.onAppear {
                    DispatchQueue.global(qos: .userInitiated).async { benchmark() }
                }
            } else {
                StreamView()
            }
        }
        #endif
    }
}
