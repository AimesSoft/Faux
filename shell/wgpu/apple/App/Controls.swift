import SwiftUI

struct Controls: Decodable {
  struct Pad: Decodable {
    let x, y, r: CGFloat
    let label, key: String?
    let mouse, wheel: Int?
    let keys: [String]?
    let always: Bool?
    func center(_ size: CGSize) -> CGPoint {
      CGPoint(x: x >= 0 ? x : size.width + x, y: y >= 0 ? y : size.height + y)
    }
    func event(_ down: Bool) -> Event? {
      if let key { return ["Key": [key, down]] }
      if let mouse { return ["MouseButton": [mouse, down]] }
      if down, let wheel { return ["Wheel": [wheel]] }
      return nil
    }
  }
  struct Grid: Decodable {
    let locked: Bool
    let x, y, step: CGFloat
    let columns, rows, first: Int
    let anchor: String
    let prefix: String?
    func tap(_ p: CGPoint, _ size: CGSize) -> [Event]? {
      let dx = p.x - floor(size.width / 2) - x
      let dy = p.y - (anchor == "bottom" ? size.height : floor(size.height / 2)) - y
      guard step > 0, dx >= 0, dy >= 0, dx < step * CGFloat(columns), dy < step * CGFloat(rows)
      else { return nil }
      let index = first + Int(dy / step) * columns + Int(dx / step)
      if let prefix { return [true, false].map { ["Key": [prefix + String(index), $0]] } }
      return [["Wheel": [index]]]
    }
  }
  let stick: Pad?
  let buttons: [Pad]?
  let sensitivity: CGFloat?
  let grids: [Grid]?
  var pads: [Pad] { (stick.map { [$0] } ?? []) + (buttons ?? []) }
}

typealias Event = [String: [Any]]

final class TouchMap: ObservableObject {
  let config: Controls
  @Published var locked = true
  @Published var offset = CGSize.zero
  var pending = [Event]()
  /// 屏幕四周留给圆角和系统手势的边距；按键避开它，画面仍铺满。
  var margin = (left: CGFloat(0), top: CGFloat(0), right: CGFloat(0), bottom: CGFloat(0))
  private enum Contact {
    case pad(Controls.Pad)
    case drag(CGPoint)
    case stick(Set<String>)
    case pointer
    case raw
    case consumed
  }
  private var contacts = [Int: Contact]()
  init(_ config: Controls) { self.config = config }

  private func center(_ pad: Controls.Pad, _ size: CGSize) -> CGPoint {
    let c = pad.center(
      CGSize(
        width: size.width - margin.left - margin.right,
        height: size.height - margin.top - margin.bottom))
    return CGPoint(x: c.x + margin.left, y: c.y + margin.top)
  }

  func touch(_ id: Int, _ phase: Int, _ p: CGPoint, _ size: CGSize) {
    let end = phase >= 2
    if phase == 0 {
      if let pad = config.pads.first(where: {
        let c = center($0, size)
        return (locked || $0.always == true) && hypot(c.x - p.x, c.y - p.y) <= $0.r
      }) {
        if pad.keys != nil {
          guard
            !contacts.values.contains(where: {
              if case .stick = $0 { return true }
              return false
            })
          else { return }
          contacts[id] = .stick([])
        } else {
          if let e = pad.event(true) { pending.append(e) }
          contacts[id] = .pad(pad)
        }
      } else if let hit = config.grids?.filter({ $0.locked == locked }).compactMap({
        $0.tap(p, size)
      }).first {
        pending += hit
        contacts[id] = .consumed
      } else if config.sensitivity == nil {
        contacts[id] = .raw
      } else if locked {
        contacts[id] = .drag(p)
      } else {
        contacts[id] = .pointer
      }
    }
    switch contacts[id] {
    case .raw: pending.append(["Touch": [id, phase, p.x, p.y]])
    case .pointer:
      pending.append(["PointerPos": [p.x, p.y]])
      if phase != 1 { pending.append(["MouseButton": [0, !end]]) }
    case .pad(let pad):
      if end, let e = pad.event(false) { pending.append(e) }
    case .drag(let last):
      if phase == 1, let speed = config.sensitivity {
        pending.append(["PointerDelta": [(p.x - last.x) * speed, (p.y - last.y) * speed]])
        contacts[id] = .drag(p)
      }
    case .stick(let held):
      guard let stick = config.stick, let keys = stick.keys, keys.count == 4 else { return }
      let center = center(stick, size)
      let dx = p.x - center.x
      let dy = p.y - center.y
      let radius = stick.r * 0.67
      let scale = end ? 0 : radius / max(radius, hypot(dx, dy))
      offset = CGSize(width: dx * scale, height: dy * scale)
      let next = Set(
        zip(keys, [-dy, dy, -dx, dx]).compactMap { $1 * scale > radius * 0.3 ? $0 : nil })
      for k in held.symmetricDifference(next).sorted() {
        pending.append(["Key": [k, next.contains(k)]])
      }
      contacts[id] = .stick(next)
    default: break
    }
    if end { contacts[id] = nil }
  }
  func cancel() {
    for id in Array(contacts.keys) { touch(id, 3, .zero, .zero) }
  }
}

struct PadOverlay: View {
  @ObservedObject var input: TouchMap
  var body: some View {
    GeometryReader { geo in
      ForEach(Array(input.config.pads.enumerated()), id: \.offset) { _, pad in
        if input.locked || pad.always == true {
          ZStack {
            Circle().fill(.black.opacity(0.34)).overlay(
              Circle().stroke(.white.opacity(0.7), lineWidth: 1.4))
            if pad.keys != nil {
              Circle().fill(.white.opacity(0.72)).frame(width: pad.r * 0.72).offset(input.offset)
            } else {
              Text(pad.label ?? "").font(.system(size: 19, weight: .semibold)).foregroundStyle(
                .white)
            }
          }.frame(width: pad.r * 2, height: pad.r * 2).position(pad.center(geo.size))
        }
      }
    }.allowsHitTesting(false)
  }
}
