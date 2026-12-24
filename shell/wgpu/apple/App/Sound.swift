import AVFAudio
import Foundation

/// 把合成器接到系统输出。程序头一次发声时才创建；没有可用设备时保持安静，设备出现后再接上。
final class Sound {
  /// 只在主线程上改；切到后台时先淡出再停。
  var active = true {
    didSet {
      guard active != oldValue else { return }
      let on = active
      queue.async { [self] in
        wanted = on
        if on { start() } else { stop() }
      }
    }
  }
  // 打开设备可能要几百毫秒，全部在这个队列上做，不耽误画面。
  private let queue = DispatchQueue(label: "org.faux.sound", qos: .userInitiated)
  private var wanted = true
  private var engine: AVAudioEngine?
  private var watch: NSObjectProtocol?
  private var tokens = [NSObjectProtocol]()

  init() {
    #if os(iOS)
      let center = NotificationCenter.default
      let session = AVAudioSession.sharedInstance()
      // 来电等中断结束、耳机插拔以后，从停下的地方接着响。
      tokens = [
        center.addObserver(
          forName: AVAudioSession.interruptionNotification, object: session, queue: nil
        ) { [weak self] note in
          let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
          let ended = raw == AVAudioSession.InterruptionType.ended.rawValue
          self?.queue.async { if ended { self?.start() } else { self?.stop() } }
        },
        center.addObserver(
          forName: AVAudioSession.routeChangeNotification, object: session, queue: nil
        ) { [weak self] _ in
          self?.queue.async { if self?.engine?.isRunning != true { self?.start() } }
        },
        center.addObserver(
          forName: AVAudioSession.mediaServicesWereResetNotification, object: session, queue: nil
        ) { [weak self] _ in
          self?.queue.async {
            self?.drop()
            self?.start()
          }
        },
      ]
    #endif
    queue.async { [self] in start() }
  }

  deinit {
    tokens.forEach(NotificationCenter.default.removeObserver)
    if let watch { NotificationCenter.default.removeObserver(watch) }
    engine?.stop()
  }

  /// 可以重复调用：已经在响就什么也不做。
  private func start() {
    guard wanted else { return }
    #if os(iOS)
      // ambient 跟随静音键，也不打断别的应用正在放的音乐。
      let session = AVAudioSession.sharedInstance()
      try? session.setCategory(.ambient)
      try? session.setPreferredIOBufferDuration(0.008)
      try? session.setActive(true)
    #endif
    let engine = self.engine ?? AVAudioEngine()
    self.engine = engine
    if watch == nil {
      watch = NotificationCenter.default.addObserver(
        forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil
      ) { [weak self] _ in
        // 换了输出设备，引擎已自行停下；整个重建，按新设备的格式接线。
        self?.queue.async {
          self?.drop()
          self?.start()
        }
      }
    }
    if !engine.isRunning {
      // 没有输出设备时格式是空的，此时接线会抛出异常。
      let output = engine.outputNode.outputFormat(forBus: 0)
      guard output.channelCount > 0, output.sampleRate > 0 else {
        drop()
        queue.asyncAfter(deadline: .now() + 2) { [weak self] in self?.start() }
        return
      }
      if engine.attachedNodes.allSatisfy({ !($0 is AVAudioSourceNode) }) { Sound.connect(engine) }
      engine.prepare()
      do { try engine.start() } catch {
        print("FAUX_SOUND", error.localizedDescription)
        return
      }
    }
    faux_sound_open(true)
  }

  static func connect(_ engine: AVAudioEngine) {
    let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2)!
    let source = AVAudioSourceNode(format: format) { _, _, frames, list in
      let buffers = UnsafeMutableAudioBufferListPointer(list)
      guard buffers.count == 2,
        let left = buffers[0].mData?.assumingMemoryBound(to: Float.self),
        let right = buffers[1].mData?.assumingMemoryBound(to: Float.self)
      else { return noErr }
      faux_sound_render(left, right, frames)
      return noErr
    }
    engine.attach(source)
    // 采样率与设备不同时由混音节点换算。
    engine.connect(source, to: engine.mainMixerNode, format: format)
  }

  private func stop() {
    faux_sound_open(false)
    Thread.sleep(forTimeInterval: 0.09)
    engine?.pause()
  }

  private func drop() {
    if let watch { NotificationCenter.default.removeObserver(watch) }
    watch = nil
    engine?.stop()
    engine = nil
  }
}
