# Faux 语言支持（VS Code 扩展）

本目录是 Faux（`.fox`）的零外部 npm 依赖 VS Code 扩展，内置轻量实时语言服务，提供：

- **语法高亮与代码片段**：完整覆盖 `interface`、`impl`、`type`、`was`、`as`、`linear around`、`escaping`、`self`/`Self`、结构选择器与 `@line:col` 位置选择器、`::`/`@` 运算符、模块级 `var`、`form` 声明形式、`query2::<A, &B>()` 的类型实参、`id[Health]` 类型下标、内建值与词法别名，并提供常用代码片段。`system`、`phase` 这样的形式名由库定义，高亮按“行首两个相邻的名字”识别，别的库定义的形式同样着色。
- **未保存实时诊断 + 保存即时检查**：基于 `fauxc` 的全项目诊断；输入时按防抖延迟将未保存的脏缓冲区写入临时隔离目录校验，并将诊断精准映射回真实源文件与 UTF-16 列号（兼容 Unix 与 Windows 路径），自动取消过期进程且不改动磁盘文件；保存时立即触发检查。
- **文档符号大纲（Outline / Breadcrumbs）**：容错解析全部顶层声明（`struct`/`unique struct`/`enum`/`interface`/`impl`/`registry`/`form`/`stage`/`var`/`define`/`generate`/`const`/`fn`/`task`/`action`/`extend`/`patch`，以及用库的声明形式写的条目）及字段、枚举变体、关联类型、关联位置、方法与 `#anchor` 锚点；实现了 `Component` 或 `Event` 的结构标明是组件还是事件。
- **跳转定义（Go to Definition）**：支持同模块符号、`use` 导入符号（含 `use a.b.Sym`、`use a.b.{X, Y}`、`use a.b.*`）、限定路径 `a.b.Sym`、`Type.method` / `Enum.Variant`、结构体字段、模块状态及其字段、`patch ... on target` 目标以及 `#anchor` 锚点。
- **悬停文档（Hover）** 展示 `fx` 代码签名块、所属模块和域、`was` 旧名与 `///` 文档注释，并为 `i32`、`fix`、`Array` 和 `Map` 等内建类型提供中文说明。
- **上下文感知补全（Completion）**：`.` 后补全结构体字段、类型方法、枚举变体与模块导出；`#` 后补全锚点；`at ` / `>` 后补全结构选择器步骤；普通位置补全关键字、内建类型/值及同模块与已导入符号。

引入 `std.game` 时，`Entity`、`spawn` 和查询等声明按引入范围参与补全。工作区没有协议源码时提供标准库签名提示。有源码时使用实际声明，组件和事件的标记也随接口、外部操作和引入关系更新。索引器容忍编辑中的不完整代码，最终绑定由编译器确认。

例如，在 `patch premium on rule.double at call weight` 中，跳转与补全按 `rule.double` 所在模块查找 `weight`。通知体中的同名函数按 `premium` 所在模块查找。选择器中的 `#锚点` 只在目标声明内查找，包含该声明的条件和通知体。

已有发布物可通过 [faux-pipeline 的 LSP 服务](../../pipeline/README.md#编辑器查询与预检) 查询版本、定义、内联帧和字段写入者，或预检变更。此扩展只负责源文件，不自动启动发布物服务。

## 安装与打包

在 VS Code 的「扩展」视图中选择「从 VSIX 安装」，指向本目录生成的 `faux-language-0.2.1.vsix`，打开 `.fox` 文件即可生效。

重新打包 VSIX 不需要 npm，在本目录运行：

```sh
python3 package.py
```

也可指定输出路径：`python3 package.py -o /path/to/out.vsix`。

常用代码片段前缀：

- 声明类：`struct`、`component`、`event`、`var`、`enum`、`interface`、`impl`、`form`、`fn`、`lambda`、`phase`、`system`、`task`、`extend`、`extend-case`、`define`、`generate`
- 补丁类：`patch-around`、`patch-linear`、`patch-before`、`patch-after`、`patch-map`、`patch-replace`、`patch-case`、`patch-init`、`patch-anchor`、`patch-add`、`patch-scale`、`patch-at_least`、`patch-at_most`

## 实时与保存项目诊断

在打开的工作区文件夹根目录创建 `faux.json`（多根工作区下每个文件夹各自生效）：

```json
{
  "base": ["examples/evolving/service.fox"],
  "mods": ["examples/evolving/rule.fox", "examples/evolving/correction.fox"]
}
```

清单规则：

- `base` 和 `mods` 两个数组都必须填写，没有模组时写 `[]`。
- 需逐个列出项目自身的 `.fox` 文件以及外壳接口文件。`fauxc` 按 `use` 自动补齐内嵌的标准库模块，显式列出的文件优先。使用关闭默认特性的编译器时，请将用到的运行器和展示库文件放在 `base` 中。不展开通配符，路径相对清单所在目录解析，不能重复。
- 编辑 `.fox` 或 `faux.json` 时，如开启 `faux.checkOnType`，扩展会在防抖延迟后将未保存的脏文件写入系统临时目录副本（未修改文件仍直接引用原路径）调用 `fauxc` 检查，并将报错位置映射回真实文件；保存时立即运行检查。
- 工作区没有 `faux.json` 时，扩展静默跳过外部编译器检查（不产生报错诊断），文档大纲、跳转定义、悬停文档、补全、语法高亮与片段仍完整可用。

## 配置项

| 配置项 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `faux.compilerPath` | `string` | `"fauxc"` | 检查器命令名或路径；相对路径从工作区根目录解析，不经过 shell。 |
| `faux.checkOnType` | `boolean` | `true` | 是否在编辑未保存缓冲区时自动防抖运行项目级实时诊断。 |
| `faux.checkDebounceMs` | `integer` | `350` | 输入触发实时诊断的防抖延迟（毫秒，范围 `50`–`5000`）。 |

扩展仅在受信任的工作区激活。

## 开发测试

构建 `fauxc` 后，在本目录运行语言服务和端到端诊断测试。测试会优先在 `CARGO_TARGET_DIR` 中查找编译器，然后检查 `compiler/target`。工具依赖 Node.js 内置模块与 Python 标准库。

```sh
cargo build --locked --offline --manifest-path ../../compiler/Cargo.toml --no-default-features
node test_lsp.cjs
```

TextMate 语法高亮引擎测试脚本 `test.cjs` 需要本地开发环境中的 `vscode-textmate` 与 `vscode-oniguruma`（未写入扩展运行依赖，可通过 `FAUX_TEST_MODULES` 指定 `node_modules` 目录）：

```sh
node test.cjs
```
