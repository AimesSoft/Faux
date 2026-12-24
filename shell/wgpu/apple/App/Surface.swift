import QuartzCore
import SwiftUI

#if os(iOS)
  struct CanvasView: UIViewRepresentable {
    let app: Driver
    func makeUIView(context: Context) -> Panel { Panel(app) }
    func updateUIView(_ view: Panel, context: Context) {}
    static func dismantleUIView(_ view: Panel, coordinator: ()) { view.stop() }
  }

  final class Panel: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    let app: Driver
    var display: CADisplayLink?
    var fingers = [ObjectIdentifier: Int]()
    var nextID = 0
    init(_ app: Driver) {
      self.app = app
      super.init(frame: .zero)
      isMultipleTouchEnabled = true
      let link = CADisplayLink(target: self, selector: #selector(tick))
      display = link
      let rate = Float(UIScreen.main.maximumFramesPerSecond)
      link.preferredFrameRateRange = CAFrameRateRange(
        minimum: 60, maximum: rate, preferred: rate)
      link.add(to: .main, forMode: .common)
    }
    required init?(coder: NSCoder) { fatalError() }
    @objc func tick() {
      guard let window, let metal = layer as? CAMetalLayer else { return }
      app.frame(metal, bounds.size, window.screen.scale)
    }
    override func safeAreaInsetsDidChange() {
      super.safeAreaInsetsDidChange()
      let s = safeAreaInsets
      app.input.margin = (s.left, s.top, s.right, s.bottom)
    }
    func stop() {
      display?.invalidate()
      app.close()
    }
    func send(_ touches: Set<UITouch>, _ phase: Int) {
      for t in touches {
        let key = ObjectIdentifier(t)
        if phase == 0 {
          nextID += 1
          fingers[key] = nextID
        }
        guard let id = fingers[key] else { continue }
        app.input.touch(id, phase, t.location(in: self), bounds.size)
        if phase >= 2 { fingers[key] = nil }
      }
    }
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) { send(touches, 0) }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) { send(touches, 1) }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) { send(touches, 2) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
      send(touches, 3)
    }
  }
#else
  struct CanvasView: NSViewRepresentable {
    let app: Driver
    func makeNSView(context: Context) -> Panel { Panel(app) }
    func updateNSView(_ view: Panel, context: Context) {}
    static func dismantleNSView(_ view: Panel, coordinator: ()) { view.stop() }
  }

  final class Panel: NSView {
    let app: Driver
    var timer: Timer?
    override var acceptsFirstResponder: Bool { true }
    override var isFlipped: Bool { true }
    init(_ app: Driver) {
      self.app = app
      super.init(frame: .zero)
      layer = CAMetalLayer()
      wantsLayer = true
      timer = Timer.scheduledTimer(withTimeInterval: 1 / 60, repeats: true) { [weak self] _ in
        self?.tick()
      }
    }
    required init?(coder: NSCoder) { fatalError() }
    override func viewDidMoveToWindow() {
      window?.makeFirstResponder(self)
      window?.acceptsMouseMovedEvents = true
    }
    func tick() {
      guard let window, let metal = layer as? CAMetalLayer else { return }
      app.frame(metal, bounds.size, window.backingScaleFactor)
    }
    func stop() {
      timer?.invalidate()
      app.close()
    }
    func key(_ e: NSEvent, _ down: Bool) {
      let code = [
        49: "Space", 53: "Escape", 123: "ArrowLeft", 124: "ArrowRight", 125: "ArrowDown",
        126: "ArrowUp", 99: "F3", 36: "Enter", 51: "Backspace",
      ][Int(e.keyCode)]
      let char = e.charactersIgnoringModifiers?.uppercased() ?? ""
      if !e.isARepeat,
        let name = code ?? (char.isEmpty ? nil : (char.first!.isNumber ? "Digit" : "Key") + char)
      {
        app.input.pending.append(["Key": [name, down]])
      }
      if down, let text = e.characters, !text.isEmpty,
        text.rangeOfCharacter(from: .controlCharacters) == nil
      {
        app.input.pending.append(["Text": [text]])
      }
    }
    override func keyDown(with e: NSEvent) { key(e, true) }
    override func keyUp(with e: NSEvent) { key(e, false) }
    override func flagsChanged(with e: NSEvent) {
      app.input.pending += [
        ["Key": ["ShiftLeft", e.modifierFlags.contains(.shift)]],
        ["Key": ["ControlLeft", e.modifierFlags.contains(.control)]],
      ]
    }
    override func mouseMoved(with e: NSEvent) {
      let p = convert(e.locationInWindow, from: nil)
      app.input.pending.append(["PointerPos": [p.x, p.y]])
    }
    override func mouseDragged(with e: NSEvent) {
      app.input.pending.append(["PointerDelta": [e.deltaX * 0.004, e.deltaY * 0.004]])
    }
    override func mouseDown(with e: NSEvent) {
      mouseMoved(with: e)
      app.input.pending.append(["MouseButton": [0, true]])
    }
    override func mouseUp(with e: NSEvent) {
      app.input.pending.append(["MouseButton": [0, false]])
    }
    override func rightMouseDown(with e: NSEvent) {
      app.input.pending.append(["MouseButton": [2, true]])
    }
    override func rightMouseUp(with e: NSEvent) {
      app.input.pending.append(["MouseButton": [2, false]])
    }
    override func scrollWheel(with e: NSEvent) {
      app.input.pending.append(["Wheel": [e.scrollingDeltaY > 0 ? 1 : -1]])
    }
  }
#endif
