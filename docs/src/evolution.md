# 版本兼容性

`fauxc compat` 检查按旧版本编译的扩展能否用于新版本。检查的对象是编译制品，检查过程不执行应用程序。

## 版本记录

`fauxc emit` 为主程序的声明和补丁目标记录标识符。`--base` 指定版本号，`--prior` 指定上一版的制品目录。生成新版制品时，编译器根据上一版的记录匹配声明、参数和锚点。

```sh
fauxc emit v1/app.fx --mod ext.fx --base 1 -o build/v1
fauxc emit v2/app.fx --base 2 --prior build/v1 -o build/v2
fauxc compat build/v1/app.json build/v2/app.json build/v1/ext.json
```

以上命令假定两版主程序的模块名均为 `app`，扩展模块名为 `ext`。最后一个参数使用按第一版编译的扩展制品。

`fauxc api` 可以单独为一个模块制品生成版本记录。命令参数见[编译器参考](reference/compiler.md)。

## 报告格式

`compat` 输出 JSON 数组，每个扩展对应一项。

| 字段 | 含义 |
| --- | --- |
| `module` | 扩展模块名。 |
| `shape` | 目标、签名和捕获变量等不兼容项。删除补丁所依赖的调用节点会在此处报告。 |
| `composition` | 扩展与新版主程序的加载和检查结果。`shape` 非空时跳过此项，值为 `null`。 |
| `behavior` | 可能改变行为的接口变更，例如被 `around` 包围的函数增加了参数。 |

命令成功退出表示报告已生成。判断单个扩展能否加载，需要检查 `shape` 为空且 `composition` 为 `Ok`。多个扩展分别通过检查，仍可能在同时加载时冲突。参见[顺序与冲突](mods/ordering-and-conflicts.md)。

兼容性检查不验证两版程序的行为等价性，也不迁移运行中的状态或任务。

## 与运行中换版的区别

`fauxc compat` 仅针对 `fauxc emit` 导出的静态核心形制品做离线检查，不执行程序，也不维护实例状态。若需要在运行中预检变更、迁移活实例状态、采用新版本或导出再发布，使用开发版的 [`faux-live`](reference/faux-live.md)。参见[实例与程序版本](live/versions-and-instances.md)和[运行中采用新版本](live/adoption.md)。
