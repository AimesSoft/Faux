# 在 macOS 与 iOS 上原生运行《潮庭》

本目录将示范游戏《潮庭》的逻辑与模组打包为原生 macOS / iOS 应用。游戏本体与模组以 `.fx` 源码随应用分发；开局时由 Swift 从应用包读入勾选的源码，交给静态链接的 Rust 编译器 `fauxc` 织入并生成指令，再由 Rust 参考解释器逐帧执行。整个过程不生成设备机器码，不需要 JIT 权限。`WKWebView` 只负责界面、输入和 three.js 绘制，不装载浏览器版的 WebAssembly 模块。

创建会话时，外壳登记 `tidegarden.render` 中有返回值的外部函数（如颜色构造与混合）；没有返回值的绘制函数由解释器记为请求，交给视图层处理。

## 构建与运行

需要 Apple Silicon Mac、Xcode、XcodeGen、Node.js、npm 和 Rust，最低部署目标为 iOS 16 与 macOS 13。在仓库根目录执行：

```sh
cd shell/apple
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim
export CARGO_TARGET_DIR=/tmp/faux-apple-shell-target
./prepare.sh
open TideGarden.xcodeproj
```

在 Xcode 中选择 `TideMac` 配合本机，或选择 `TidePhone` 配合 iPhone 模拟器运行。部署到 iPhone 真机时，在 `TidePhone` 的「Signing & Capabilities」中选定开发团队并按需修改 Bundle Identifier，选择已开启开发者模式的设备即可，不要添加 JIT 相关 entitlement。

`prepare.sh` 会编译三个目标（`aarch64-apple-darwin`、`aarch64-apple-ios`、`aarch64-apple-ios-sim`）的静态库、复制 `.fx` 源码、打包前端视图并运行 `xcodegen generate`。修改 `.fx`、Rust 或前端代码后，需重新运行一次 `./prepare.sh` 刷新应用包内资源。脚本只读复用已有的 `demo/view/node_modules`，不存在时按原锁文件在 `out/deps` 中安装。

## 界面手动核对

1. 开局后确认帧号持续推进；窄屏下点击左上「模组」展开清单，底部工具条支持横向滚动。
2. 取消勾选「深流」再重新勾选，每次都应回到第 0 帧重开，底部工具条中的「深滤礁」先消失再出现；点击「存档」，日志区应出现「第一格」的存档记录。
3. 仅勾选「风暴纪元」和「有缺陷的统计」，点击两次「快进十秒」，第二次应在第 1000 帧停下并提示 `buggy.count_up` 整数除以零；点击「原样重试」仍停在第 1000 帧，从故障卡片停用该模组并重开后帧号恢复推进。

## 无界面验证与帧耗时采样

在本目录执行：

```sh
./verify.sh
```

脚本按顺序完成以下检查：

- 以 Release 配置构建 `TideMac`（macOS）、`TidePhone`（iOS 模拟器）和未签名的 `TidePhone`（iOS 真机），日志分别写入 `out/{macosx,iphonesimulator,iphoneos}.log`。
- 对 `TideMac.app` 执行临时签名并启用 Hardened Runtime（不授予任何 entitlement），随后直接运行 `TideMac --verify`，经由与界面相同的 Swift/C 入口校验开局、切换模组、存档输入以及第 1000 帧故障与重试，输出记入 `out/verify.log`。该模式不启动网页，不能代替界面绘制与触屏验收。
- 运行 `native/examples/frames.rs` 并将结果记入 `out/frames.log`。每组模组新开一局、预热 60 帧，再逐帧计时 600 次无输入的 `Session::step`（包含帧首检查点与每帧表现域执行，不含开局编译、JSON 快照、WebKit 通信或 three.js / GPU 绘制）。该采样对象是第一档参考解释器，且属于 Mac 本机模拟耗时，不代表 iPhone 帧率。

## 视图层接入方式

浏览器版继续使用 `demo/view/src/sim.js`；原生构建通过 `node build-view.cjs view/sim.js` 替换为原生适配器，复用同一份 `main.js` 和 HTML，不引入 Wasm，模组源码也不会进入 JavaScript 包。Swift 通过 `WKUIDelegate` 拦截本地页面的同步 `prompt` 调用来转发请求（不弹出对话框），保持工具条、模组列表和故障卡片的同步交互逻辑。单个窗口对应一个会话，推进与重试在主线程执行，长快进期间需等该批帧完成后再刷新画面。

无 JIT 结论仅针对本体和模组的执行路径，不依赖也不控制系统 WebKit 的内部行为。iPhone 真机上的实际验证尚未完成。
