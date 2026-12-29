# Apple 静态库

`native/` 生成 `faux-apple` 静态库。启用 `gpu` 特性后，应用与桌面宿主共用 [wgpu 渲染器](../wgpu/README.md)。

打包器在构建机上生成 arm64 目标文件和静态地址表，随应用一起链接。设备装载扩展时会检查原生入口的适用条件。补丁和没有可用原生入口的函数由 VM 执行，设备无需 JIT。

构建环境、目标平台和打包参数见 [iOS 与 macOS 打包说明](../wgpu/apple/README.md)。
