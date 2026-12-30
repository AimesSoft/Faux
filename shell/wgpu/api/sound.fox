// 外壳的声音接口（表现域）。支持合成与采样。
module wgpu.sound : view

/// 奏一个音。pitch 是赫兹，loud 0..1，seconds 是按住的时长（之后自然衰减），pan -1 左 1 右，delay 秒后才响。
/// voice：0 钟、1 玻璃（摩擦杯沿）、2 八音盒、3 气声笛、4 弦垫、5 拨弦、6 人声“啊”、7 风与海的噪声（pitch 是滤波中心）。
extern fn note(pitch: f32, loud: f32, seconds: f32, voice: i32, pan: f32 = 0.0, delay: f32 = 0.0)
/// 持续音，slot 0..15。每帧给出目标值，音高、响度、明暗都平滑滑过去；某一帧没给就淡出。bright 0..1。
extern fn drone(slot: i32, pitch: f32, loud: f32, voice: i32, bright: f32 = 0.5)
/// 空间：size 0..1 混响大小，echo 0..1 回声量，damp 0..1 发闷程度（潜到水下时用）。
extern fn room(size: f32, echo: f32 = 0.0, damp: f32 = 0.0)
/// 总音量，平滑变化。
extern fn master(loud: f32)

/// 加载相对资源根目录的 Ogg Vorbis 短音效，失败时返回 false。相同路径复用已解码样本。
extern fn load_sample(path: Text) -> bool
extern fn sample_cached(path: Text) -> bool
/// slot 0..63。每次播放一次，同槽的新播放替换旧播放。pan 从 -1（左）到 1（右）。
extern fn play_sample(path: Text, slot: i32, loud: f32 = 1.0, rate: f32 = 1.0, pan: f32 = 0.0)
extern fn stop_sample(slot: i32)
