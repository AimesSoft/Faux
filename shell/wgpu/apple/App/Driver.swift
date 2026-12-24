import Combine
import Foundation
import QuartzCore

private let args = ProcessInfo.processInfo.arguments
private let root = Bundle.main.resourceURL!
private let manager = FileManager.default
private let dataDir = manager.urls(for: .documentDirectory, in: .userDomainMask)[0]
  .appendingPathComponent("Faux")
private let cacheDir = manager.urls(for: .cachesDirectory, in: .userDomainMask)[0]
  .appendingPathComponent("Faux")

private func send(_ msg: [String: Any], _ layer: CAMetalLayer? = nil) -> [String: Any] {
  let data = try! JSONSerialization.data(withJSONObject: msg)
  let p = faux_surface(
    layer.map { Unmanaged.passUnretained($0).toOpaque() }, String(decoding: data, as: UTF8.self))
  defer { faux_surface_free(p) }
  let reply = Data(String(cString: p).utf8)
  return (try? JSONSerialization.jsonObject(with: reply) as? [String: Any]) ?? [:]
}

final class Driver: ObservableObject {
  let input: TouchMap
  let mods: [String]
  let benchmark = args.contains("--benchmark")
  let verifying = args.contains("--verify")
  @Published var enabled: Set<String> = []
  @Published var error = ""
  @Published var status = ""
  @Published var hud = args.contains("--stats")
  @Published var menu = false
  var active = true {
    didSet { sound?.active = active }
  }
  var reload = true
  var last: Double = 0
  var count = 0
  var samples = [[Double]]()
  var loadPeak = 0.0
  var second = false
  var taps = [CGPoint]()
  private var sound: Sound?

  init() {
    let controls = try! Data(contentsOf: root.appendingPathComponent("Controls.json"))
    input = TouchMap(try! JSONDecoder().decode(Controls.self, from: controls))
    mods = try! manager.contentsOfDirectory(
      at: root.appendingPathComponent("Mods"), includingPropertiesForKeys: nil
    )
    .filter { $0.pathExtension == "json" }.map { $0.deletingPathExtension().lastPathComponent }
    .sorted()
    if !benchmark && args.contains("--all-mods") { enabled = Set(mods) }
    for i in args.indices where args[i] == "--tap" && i + 2 < args.count {
      if let x = Double(args[i + 1]), let y = Double(args[i + 2]) {
        taps.append(CGPoint(x: x, y: y))
      }
    }
    if verifying {
      var msg = loadMessage()
      msg["op"] = "verify"
      msg["mods"] = mods
      msg["verify"] =
        (try! JSONSerialization.jsonObject(with: controls) as! [String: Any])["verify"] ?? []
      let request = msg
      let thread = Thread {
        if let e = send(request)["error"] {
          print("FAUX_VERIFY_ERROR", e)
          exit(1)
        }
        exit(0)
      }
      thread.stackSize = 16 << 20
      thread.start()
    }
  }

  func loadMessage() -> [String: Any] {
    [
      "op": "load", "root": root.path, "cache": cacheDir.path, "data": dataDir.path,
      "mods": mods.filter { enabled.contains($0) },
    ]
  }
  func pause() {
    input.cancel()
    last = 0
  }
  func close() { _ = send(["op": "close"]) }
  func restart() {
    menu = false
    pause()
    reload = true
    error = ""
    input.locked = true
    input.pending = []
    count = 0
    loadPeak = 0
  }
  func check(_ reply: [String: Any]) -> Bool {
    if let reason = reply["error"] as? String {
      error = reason
      print("FAUX_ERROR", reason)
      if benchmark { exit(1) }
      return false
    }
    return true
  }

  func frame(_ layer: CAMetalLayer, _ size: CGSize, _ scale: CGFloat) {
    guard active, !verifying, !menu, error.isEmpty, size.width >= 1, size.height >= 1 else { return }
    let px = CGSize(width: (size.width * scale).rounded(), height: (size.height * scale).rounded())
    if layer.drawableSize != px {
      pause()
      layer.contentsScale = scale
      layer.drawableSize = px
    }
    if reload {
      guard check(send(loadMessage(), layer)) else { return }
      reload = false
      last = 0
    }
    let now = CACurrentMediaTime()
    let interval = last == 0 || benchmark ? 1.0 / 60 : now - last
    let dt = min(interval, 0.05)
    last = now
    if !benchmark && count > 0 && !taps.isEmpty {
      let tap = taps.removeFirst()
      for phase in [0, 2] { input.touch(-1, phase, tap, size) }
    }
    let reply = send([
      "op": "frame", "benchmark": benchmark, "dt": dt, "events": input.pending,
      "size": [Int(size.width), Int(size.height), Int(px.width), Int(px.height)],
    ])
    guard check(reply), reply["retry"] == nil else { return }
    input.pending = []
    if let locked = reply["locked"] as? Bool, locked != input.locked {
      input.cancel()
      input.locked = locked
    }
    if sound == nil, reply["sound"] as? Bool == true { sound = Sound() }
    count += 1
    if hud && count % 12 == 0 {
      status = String(
        format: "%.1f ms · %.1f + %.1f", interval * 1000, reply["sim"] as! Double,
        reply["view"] as! Double)
    }
    if benchmark && count <= 90 { loadPeak = max(loadPeak, reply["upload"] as! Double) }
    if benchmark && count > 90 {
      let keys = ["sim", "view", "upload", "submit", "draw", "wait", "gpu"]
      samples.append(keys.map { reply[$0] as? Double ?? -1 })
      if samples.count == 180 {
        var result: [String: Any] = [
          "mods": enabled.count, "size": [Int(px.width), Int(px.height)], "frames": samples.count,
        ]
        for (i, k) in keys.enumerated() {
          let sorted = samples.map { $0[i] }.filter { $0 >= 0 }.sorted()
          if !sorted.isEmpty {
            result[k + "_ms"] = [
              "p50": sorted[sorted.count / 2], "p95": sorted[sorted.count * 95 / 100],
            ]
          } else {
            result[k + "_ms"] = NSNull()
          }
        }
        result["visible_chunks"] = reply["visible"]
        result["resident_chunks"] = reply["resident"]
        result["warmup_peak_upload_ms"] = loadPeak
        let line = try! JSONSerialization.data(withJSONObject: result, options: .sortedKeys)
        print("FAUX_BENCH", String(decoding: line, as: UTF8.self))
        if second {
          print("FAUX_BENCH_OK")
          fflush(stdout)
          exit(0)
        }
        second = true
        samples = []
        enabled = Set(mods)
        restart()
      }
    }
  }
}
