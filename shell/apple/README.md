# 在 macOS 与 iOS 上原生运行《潮庭》

构建机把本体的全速版和读表版编成 arm64 目标文件，连同静态地址表、本体核心形和剥离源码的候选清单链接进应用。模组各自是一份核心形 JSON。开局或切换模组时，设备组合制品、冻结数据表，按当前事实核对每个候选的前提；保留适用的原生入口，补丁和没有可用候选的函数交给共享世界的快速 VM。装载时优化字节码，按内容摘要缓存到应用缓存目录，命中仍要校验。设备不调用 clang、不动态装载生成代码、不需要 JIT。

表现域计算和叠加层请求使用管线已有的颜色、热图和面板操作。`WKWebView` 只负责界面、输入和 three.js 绘制。存档在提交帧后验票写入 `Documents/Faux/Saves`；现行磁盘格式保留定时器但不保存挂起栈。

## 构建与运行

需要 Apple Silicon Mac、Xcode、XcodeGen、Node.js、npm 和 Rust，最低部署目标为 iOS 16 与 macOS 13。在仓库根目录执行：

```sh
cd shell/apple
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim
./prepare.sh
open TideGarden.xcodeproj
```

在 Xcode 中选择 `TideMac` 配合本机，或选择 `TidePhone` 配合 iPhone 模拟器运行。

`prepare.sh` 先运行 `native/pack`，再构建三个目标的静态库、打包前端并运行 XcodeGen。修改本体、内置模组、Rust 或前端代码后重新运行。脚本只读复用已有的 `demo/view/node_modules`，不存在时按原锁文件在 `out/deps` 中安装。

额外模组不需要重新签包。用同版本的 `fauxc emit` 对本体和新模组发制品，只取新模组的 `<包名>.json`，通过文件共享放入应用的 `Documents/Faux/Mods`，重开应用后即可在清单勾选。内置同名包优先。只在启动时扫描文件，切换选择会重新装载。

## 界面手动核对

1. 开局后确认帧号持续推进；窄屏下点击左上「模组」展开清单，底部工具条支持横向滚动。
2. 取消勾选「深流」再重新勾选，每次都应回到第 0 帧重开，底部工具条中的「深滤礁」先消失再出现；点击「存档」，日志区应出现「第一格」的存档记录。
3. 仅勾选「风暴纪元」和「有缺陷的统计」，点击两次「快进十秒」，第二次应在第 1000 帧停下并提示 `buggy.count_up` 整数除以零；点击「原样重试」仍停在第 1000 帧，从故障卡片停用该模组并重开后帧号恢复推进。

## 无界面验证与帧耗时采样

在本目录执行：

```sh
./verify.sh
```

只允许未签名构建时运行 `FAUX_UNSIGNED=1 ./verify.sh`。该模式明确跳过 Mac 临时签名和相应的签名检查，仍执行两端的运行验证、逐帧对照和采样。

脚本按顺序完成以下检查：

- 以 Release 配置构建 `TideMac`（macOS）、`TidePhone`（iOS 模拟器）和未签名的 `TidePhone`（iOS 真机），日志分别写入 `out/{macosx,iphonesimulator,iphoneos}.log`。
- 检查真机 arm64 静态入口、包内容和装载接口。对 Mac 应用做不使用身份的临时签名并开启 Hardened Runtime。在 Mac 和 iOS 模拟器上分别运行 `--verify`。模拟器用 `simctl spawn --standalone`，不安装应用；可用 `FAUX_SIMULATOR` 指定已存在的模拟器 UDID。
- 经 Swift/C 入口核对切换、存档、故障及重试。无模组、每个内置模组单独启用、全开各与 `exec` 逐帧比较，含存盘、推进、读回后继续运行；另对照 1000 帧及除零回滚和重试。结果见 `out/verify{,-sim}.log` 的 `FAUX_VERIFY_OK`。
- 两端再运行 `--benchmark`，分别用空缓存，结果见 `out/frames{,-sim}.{log,json}`。Mac 和模拟器结果均非手机数据。

基准只测无模组和全部八个内置模组。每组先预热 60 帧，计时两局各 1000 帧（帧号 0 至 999）。全开在帧号 1000 故意报错，因此两组均重开一次，保留所有模组。每帧包含模拟和表现域，不含开局、快照转 JSON、WebKit 或绘制。输出中位数、p95、p99、最大值，单位毫秒。`load_ms` 包含装载、选版、字节码和开局，`load.cache_hit` 表示本次是否命中，`reload_ms` 是紧接着命中缓存再开局的时间。`load` 列出选版结果；`entered` 来自计时后同种子、同输入重放一局实际进入的原生和解释入口，不把内联体算作独立调用。

## 真机签名、安装与采样（由设备所有者执行）

在本目录，使用已配置的签名身份及匹配的描述文件。将下列三个变量换成自己的值；签名构建使用单独的输出目录。

```sh
./prepare.sh
DEVICE_ID='设备的 UDID'
TEAM_ID='团队 ID'
APP_ID='已配置的应用包标识符'
nice -n 10 xcodebuild -jobs 5 -project TideGarden.xcodeproj -scheme TidePhone \
  -sdk iphoneos -configuration Release -destination "platform=iOS,id=$DEVICE_ID" \
  -derivedDataPath "$PWD/out/signed" DEVELOPMENT_TEAM="$TEAM_ID" \
  PRODUCT_BUNDLE_IDENTIFIER="$APP_ID" CODE_SIGN_STYLE=Automatic CODE_SIGNING_ALLOWED=YES build
xcrun devicectl device install app --device "$DEVICE_ID" \
  "$PWD/out/signed/Build/Products/Release-iphoneos/TidePhone.app"
xcrun devicectl device process launch --device "$DEVICE_ID" --terminate-existing \
  --console "$APP_ID" -- --benchmark | tee out/phone-benchmark.log
```

保持屏幕解锁并让应用留在前台。控制台打印两行 `FAUX_BENCH ios` 和一行 `FAUX_BENCH_OK` 后退出。应用也会写入 `Documents/Faux/benchmark.json`。重复启动可能已命中缓存，以每组的 `cache_hit` 为准。

## 视图层接入方式

浏览器版继续使用 `demo/view/src/sim.js`；原生构建通过 `node build-view.cjs view/sim.js` 替换为原生适配器，复用同一份 `main.js` 和 HTML，不引入 Wasm，模组源码也不会进入 JavaScript 包。Swift 通过 `WKUIDelegate` 拦截本地页面的同步 `prompt` 调用来转发请求（不弹出对话框）。会话留在专用线程，界面同步等待回复，长快进期间需等该批帧完成后再刷新画面。

无 JIT 结论仅针对本体和模组的执行路径，不依赖也不控制系统 WebKit 的内部行为。iPhone 真机上的实际验证尚未完成。
