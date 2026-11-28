# Faux 语言支持（VS Code 扩展）

本目录是 Faux（`.fx`）的 VS Code 扩展，提供 TextMate 语法高亮、括号与换行缩进、行注释、常用代码片段以及保存时调用 `fauxc` 的全项目诊断。

## 安装与打包

在 VS Code 的「扩展」视图中选择「从 VSIX 安装」，指向本目录生成的 `faux-language-0.1.0.vsix`，打开 `.fx` 文件即可生效。

重新打包 VSIX 不需要 npm，在本目录运行：

```sh
python3 package.py
```

代码片段前缀包括 `system`、`task`、`extend`、`extend-case`、`define`、`generate` 以及 `patch-` 系列（`patch-around`、`patch-before`、`patch-after`、`patch-map`、`patch-replace`、`patch-case`、`patch-init`、`patch-anchor`、`patch-add`、`patch-scale`、`patch-at_least`、`patch-at_most`）。

## 保存时检查整个项目

在打开的工作区文件夹根目录创建 `faux.json`（多根工作区下每个文件夹各自生效）：

```json
{
  "base": ["std/core.fx", "game/model.fx", "game/weather.fx"],
  "mods": ["mods/stormage.fx"]
}
```

清单规则：

- `base` 和 `mods` 两个数组都必须填写，没有模组时写 `[]`。
- 需逐个列出所有参与编译的 `.fx` 文件（包括用到的标准库 `std/core.fx`、`std/shell.fx` 以及外壳接口文件）；不展开通配符，路径相对清单所在目录解析，不能重复。
- 保存工作区内任意 `.fx` 文件或 `faux.json` 时，扩展按顺序传入 `base` 里的文件路径，再为 `mods` 里的每个路径附加 `--mod <路径>`，调用 `fauxc` 做只检查不运行的校验。检查读取磁盘文件，不包含未保存的缓冲区修改。
- 没有 `faux.json` 时，扩展只启用语法高亮、缩进与代码片段。

默认从 `PATH` 查找 `fauxc`，也可在工作区设置中配置 `"faux.compilerPath": "./bin/fauxc"` 或绝对路径（相对路径相对工作区根目录解析；该项是单个可执行文件路径，不经过 shell）。编译诊断标在编译器报告的文件和字符位置；清单格式错误、进程启动失败或文件读取错误标在 `faux.json` 上。扩展仅在受信任的工作区激活。

## 开发测试

语法高亮测试脚本 `test.cjs` 依赖 `vscode-textmate` 与 `vscode-oniguruma`。这两个包未写入扩展运行依赖，需在开发环境中手动安装后再运行：

```sh
node test.cjs
```

也可以设置环境变量 `FAUX_TEST_MODULES` 指向已安装这两个包的 `node_modules` 目录。测试会用真实的 TextMate 引擎扫描仓库中的 `std/` 与 `demo/src/` 并核对代表性记号的作用域。使用扩展本身不需要安装这些 npm 包。
