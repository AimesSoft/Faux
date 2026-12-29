# 两种工作的换版边界

另见[一个会给自己加分的程序](self_edit.md)，使用原生发布物演示程序内变更、重启和再发布。

在仓库根目录执行以下命令。

```sh
cargo run --locked --offline --manifest-path pipeline/Cargo.toml --example frameworks
cargo test --locked --offline --manifest-path pipeline/Cargo.toml --test frameworks
```

两个示例使用同一个参考执行器。宿主将每一版编码成发布物，再从发布物装入下一份扩展。两个程序只引入核心库，没有系统、阶段或帧循环。

[服务](service.fx) 在本机的一条长连接上接收三行消息。已接纳的请求持有旧版回调，采用会报告阻塞。宿主处理完这条消息后重试成功。留在套接字里的消息分别由下一版处理。[第一份扩展](rule.fx) 增加解析规则，[第二份扩展](correction.fx) 只改这条规则里的一次调用。累计值依次为 1、3、8。

[面板](panel.fx) 使用带稳定标识的组件，点击携带显示代次和目标标识。[检查器](inspector.fx) 给现有状态增加默认宽度。组件在显式重建时出现。[紧凑布局](compact.fx) 移除正在拖动的组件，重建会取消拖动并保留仍存在的输入框和选中项。原位置上的新组件不接受旧点击。示例在内存中检查布局和事件，不需要窗口系统。
