# 构建、运行、测试与打包

以 0.5.0 为准。命令按 PowerShell 5.1 写（没有 `&&`，脚本不能按路径直接执行）。

下文命令里的 `$root` 指项目根目录（`Cargo.toml` 所在目录），跑之前先执行一次 `$root = '<你的项目根目录>'`。文档里不写死任何本机路径。
界面实现见 [ui.md](ui.md)，架构见 [architecture.md](architecture.md)，踩坑见 [gotchas.md](gotchas.md)。

## 1. 工具链

| 项 | 值 |
|---|---|
| rustc / cargo | 1.100.1，PATH 中的 `cargo.exe`（不要写死本机安装路径） |
| host triple | `x86_64-pc-windows-gnu`（MinGW） |
| `CARGO_HOME` | 本机 cargo 缓存目录，按各自环境配置；构建不依赖某个固定路径 |
| 资源编译器 | `windres`（需在 PATH 中）；`build.rs:29-45` 按 `CARGO_CFG_TARGET_ENV` 选 `rc.exe` 或 `windres` |
| 着色器编译器 | 系统没有 `fxc.exe`，用 `target\shader.exe`（由 `tools/compile-shader.c` 编译） |
| 依赖 | `windows 0.58`、`windows-core 0.58`、`serde`、`serde_json`、`gpui =0.2.2`（`default-features = false`）、`raw-window-handle 0.6`、`async-channel 2` |

`[profile.release]`：`opt-level = "s"`、`lto = true`、`codegen-units = 1`、`strip = true`（`Cargo.toml`）。发布构建为减小体积改用该配置；依赖里大量使用 `catch_unwind`，所以不要加 `panic = "abort"`。

`build.rs` 做的事：`:16-21` 用 Cargo 版本替换 `tools/qingyi.rc` 里的 `@NUMERIC_VERSION@`（点换逗号并补 `,0`）和 `@VERSION@`；`:23-24` 生成 `qingyi.ico` 与 `brand.bmp`；`:25-26` 复制清单；`:48` 把资源目标文件作为 `rustc-link-arg` 链进去。（`brand.bmp` 仍会生成，但界面里的品牌图现在按强调色实时生成，不再读它。）

## 2. 私有 GPUI 补丁（必须）

GPUI 0.2.2 原版把交换链放在原生子窗口之上，并且 DirectComposition 的目标 alpha 是相加的。轻译要「原生分层 EDIT 在上、GPUI 画布在下」，所以用一份私有副本：

- 补丁位置：`target/glass-src/gpui-0.2.2/`，通过 `target/glass.toml` 的 `paths` 覆盖。`glass.toml` 里是**绝对路径**，项目搬走要改。
- 与原版相比**只有三个文件不同**：
  - `src/platform/windows/directx_renderer.rs`（3 行）：`CreateTargetForHwnd(hwnd, true)` → `false`（1 处，交换链放到分层 EDIT 之后）；`desc.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_ONE` → `D3D11_BLEND_INV_SRC_ALPHA`（2 处，预乘 alpha 必须和 RGB 一样衰减，否则半透明白面板第二次绘制会发灰）。
  - `src/platform/windows/events.rs`（1 行）：`handle_display_change_msg` 里的 `ShowWindow(handle, SW_SHOWNORMAL)` 加 `IsWindowVisible(handle)` 守卫——显示器变化时只恢复还可见的窗口，隐藏窗口不许冒出来。
  - `src/platform/windows/window.rs`（1 行）：`activate()` 里的 `set_window_placement()` 同样加 `IsWindowVisible(hwnd)` 守卫——从未显示过的窗口不再因为被激活而显示。
- 不要改共享 cargo registry。`tools/build-windows.ps1:12-13` 明确只改私有副本；`:21` 校验 `gpui-0.2.2.crate` 的 SHA-256；`:33-38` 用计数做守卫（原版里 `D3D11_BLEND_ONE` 必须恰好 2 处，打完补丁后 `D3D11_BLEND_INV_SRC_ALPHA` 必须恰好 3 处），对不上就抛 `GPUI renderer has changed`；`:40-59` 用同样的计数守卫打上面两处窗口补丁，对不上分别抛 `GPUI display-change handler has changed` / `GPUI activate handler has changed`。
- 核验办法：把 `target\gpui-0.2.2\`（原版副本）和 `target\glass-src\gpui-0.2.2\` 逐文件比哈希，应当只有上面那三个文件不同。

## 3. 环境变量与编译期开关

| 变量 | 时机 | 作用 |
|---|---|---|
| `QINGYI_COMPOSE=layered` | 编译期（`option_env!`，`src/ui/translate.rs:378`） | 打开分层合成：原生 EDIT 带 `WS_EX_LAYERED`（`translate.rs:408`）并 `SetLayeredWindowAttributes(..., 255, LWA_ALPHA)`（`:431`） |
| `GPUI_FXC_PATH` | 编译期（GPUI 构建脚本读取） | 指向 `target\shader.exe`，代替缺失的 `fxc.exe` |

运行时 `--compat`（`src/ui/translate.rs:379`）会关掉分层合成：`composed()`（`:375`）为 false 时，`GPUI_DISABLE_DIRECT_COMPOSITION` 设为 `"1"`，否则 `"0"`（`:91-95`）。

## 4. 构建

```powershell
$env:QINGYI_COMPOSE = 'layered'
$env:GPUI_FXC_PATH = "$root\target\shader.exe"
cargo --config "$root\target\glass.toml" build --manifest-path "$root\Cargo.toml" --locked --release --message-format short
```

- `--manifest-path` 必须放在子命令之后；放到前面会报 `unexpected argument '--manifest-path' found`。
- Cargo 包名仍为 `qingyi`，`[[bin]]` 直接生成 `target\release\轻译.exe`。`tools/qingyi.rc` 中 InternalName 为「轻译」，OriginalFilename 为「轻译.exe」。若旧程序占用该位置，不要停止正式实例或清理占用中的文件。本次从项目根目录先设置 `$env:CARGO_BUILD_BUILD_DIR = (Resolve-Path 'target').Path` 和 `$env:CARGO_TARGET_DIR = Join-Path $pwd 'target/out-050'`，再执行测试、构建；预览和校验均使用 `target\out-050\release\轻译.exe`。

`tools/build-windows.ps1` 是全流程脚本（造 shader、校验并打补丁、写 `glass.toml`、build、test），但本机执行策略是 Restricted，不能按路径直接跑：

```powershell
powershell -ExecutionPolicy Bypass -File "$root\tools\build-windows.ps1"
```

脚本自己 `Push-Location` 到项目根，不依赖调用目录（`build-windows.ps1:1-5`、`:47` 恢复环境与目录）。
`:6-11` 在既没有 `GPUI_FXC_PATH` 又没有 `fxc.exe` 时，用 `clang -municode -O2 tools/compile-shader.c -ld3dcompiler -o target/shader.exe` 造替代编译器。
`tools/compile-shader.c` 是 MinGW 无 SDK 时的 `fxc` 替身：`:8-9` 要求参数恰为 11 项且顺序为 `/T <profile> /E <entry> /Fh <out> /Vn <name> /O3 <file>`，`:14-15` 用 `D3DCompileFromFile` 编译 GPUI 原始 HLSL，`:19-23` 输出 `const BYTE <name>[] = {…}` 头文件。

## 5. 测试

```powershell
cargo --config "$root\target\glass.toml" test --manifest-path "$root\Cargo.toml" --locked --release --message-format short
```

源码里 `#[test]` 静态统计共 88 个：

| 文件 | 数量 | 覆盖 |
|---|---|---|
| `src/ui/theme.rs` | 28 | 图标与文字独立配色、默认渐变和卡片边缘、全档基础柔影一致性、临时调色板、同材质卡片、深浅、材质、强调色、101 档透明度、两层有效透出率、显色浓度和满档 360 色相、跟随系统、工具条对比度、高对比及非法值回退 |
| `src/text.rs` | 9 | 换行合并、分块、术语替换不死循环 |
| `src/ui/settings/draft.rs` | 10 | 默认往返、旧版兼容、RGB 格式、滑杆范围、快捷键冲突、代理条件校验、外部助手不覆盖草稿 |
| `src/ui/translate.rs` | 6 | 多服务固定、自然高度、面板随文本增长、服务命令独立 |
| `src/engine.rs` | 4 | SSE 顺序、注释与空 delta、流内报错、旧式 `text` 块 |
| `src/app.rs` | 6 | 备用快捷键不抢、已完成槽位保留终稿、启动模式、数据目录兼容 |
| `src/history.rs` | 3 | 搜索分页、陈旧操作被拒、JSONL 格式不变 |
| `src/ui/service_dlg.rs` | 3 | 凭据不被读取、字段校验、过期探测结果 |
| `src/lang.rs` | 2 | 语种粗判、标签 |
| `src/platform/hook.rs` | 2 | 拖动阈值、工具条距离淡出 |
| `src/ui/settings/backdrop.rs` | 3 | 外沿阴影、BGRA 像素与引用、128 轮模拟换图交接 |
| `src/ui/toolbar.rs`、`src/ui/settings/view.rs` | 各 2 | 工具条宽度与中性墨色、设置页最窄布局与单排色点 |
| `src/ui/settings.rs` | 4 | 窗口边界、滑杆指针、RGB 通道与拖动不改原值 |
| 各 1 个 | 4 个文件 | `ui/history.rs`、`ui/settings/editor.rs`、`util.rs`、`platform/icon.rs` |

0.5.0 的 `cargo test --release --locked --offline` 实跑 88 项全过（修完「显示器变化时冒出透明窗口」后又重跑一次，仍是 88 项全过）。为避免影响运行中的正式实例，未执行 clean，复用中间缓存并将新程序输出到独立目录。验证透明窗口修复时在后台桌面启动过一个预览实例，测完已关闭。

## 6. 强制重编

`cargo` 显示 `fresh` 只比较时间戳，不能证明产物包含最后一次改动。打包前先清掉本包再编：

```powershell
cargo --config "$root\target\glass.toml" clean --manifest-path "$root\Cargo.toml" -p qingyi --release
```

## 7. 运行模式

| 参数 | 作用 | 位置 |
|---|---|---|
| （无） | 正常启动，打开设置窗口 | `src/app.rs:1093` |
| `--silent` | 静默启动，不弹窗口（开机自启用） | `src/app.rs:1108` |
| `--debug` | 日志写到 `app_dir()/qingyi.log` | `src/app.rs:1109-1110` |
| `--selftest [--text <s>] [--to <lang>] [--out <file>]` | 跑一次翻译自检，默认输出 `app_dir()/selftest.txt` | `src/app.rs:1018`、`:1065`、`:1102` |
| `--preview` | 预览实例，**必须是第一个参数** | `src/util.rs:59-62` |
| `--compat` | 关掉分层合成 | `src/ui/translate.rs:379` |

单实例互斥体与主窗口类名：正式 `QingYiSingleInstance` / `QingYiMain`，预览 `QingYiPreviewInstance` / `QingYiPreviewMain`（`src/app.rs:1114-1116`）。重复启动由 `startup(silent, already_running)`（`:1084`）返回 `Startup`（`:1078`）：普通重复启动只激活已有主窗口，静默重复启动直接退出。

## 8. 预览实例

数据目录由 `app_dir()` 决定：预览是 exe 同级的 `preview-data/`，正式是 `%APPDATA%\QingYi`（`src/util.rs:64-72`）。

```powershell
Start-Process -FilePath "$root\target\out-050\release\轻译.exe" -ArgumentList '--preview','--silent'

# 只停预览实例（命令行带 --preview），不碰正式实例
Get-CimInstance Win32_Process -Filter "Name='轻译.exe'" | Where-Object { $_.CommandLine -like '*--preview*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
```

测完要还原 `target\out-050\release\preview-data\config.json`（先留一份 `config.json.bak` 再改）。

## 9. 打包

约定：`release-<版本>\` 下放两个文件。

- `轻译.exe`：与对应构建输出目录哈希一致（瘦身版是 `target\out-050-slim\release\轻译.exe`）；FileVersion 来自 `build.rs:16-21` 替换后的 `tools/qingyi.rc`。
- `qingyi-<版本>-source.zip`：根目录平铺、路径用正斜杠，条目为 `build.rs`、`Cargo.lock`、`Cargo.toml`、`src/**`、`tools/**`（0.5.0 共 46 个，不含 `docs/`）。

0.5.0 实际产物（体积优化构建，输出目录 `target\out-050-slim\release\`，含透明窗口修复）：`release-0.5.0-slim\轻译.exe` 6,296,576 字节（SHA256 `01F67EE8DEDA6F121EFAF9150F7B0142B6CE2EDB1417E5677DFFB28940C8823F`）；`qingyi-0.5.0-source.zip` 227,409 字节、46 个条目（SHA256 `D659F662E92001FAECE5B12D6B4BCE75A0FAEC4DA17C4773BA16015F031AF4D7`），与工作区逐条 SHA256 一致。

体积优化前的构建（`opt-level = 2`、`lto = false`、`codegen-units = 16`）仍在 `release-0.5.0\轻译.exe`，24,558,080 字节，SHA256 `69b5da6e4e029a6603a49bef16b4fbebba22a1da4e5890a8e3e2f46e097826f8`。瘦身版没有覆盖它，而是单独放在 `release-0.5.0-slim\`。注意：正在运行的实例如果是 `release-0.5.0-slim\轻译.exe`，该文件被占用，不能覆盖或替换；要换新版得等实例退出，或把新版放到新目录。

发布二进制里会残留本机路径：依赖的 panic 位置带着 `CARGO_HOME` 的注册表路径（形如 `<CARGO_HOME>\registry\src\index.crates.io-<hash>\…`），本 crate 自己的路径是相对的（`src\…`）。要抹掉注册表路径，构建时加 `RUSTFLAGS=--remap-path-prefix=<CARGO_HOME>\registry\=registry\`；这会改变 exe 哈希，需要重新走一遍第 11 节的核对清单。

`tools/qingyi.manifest:3` 的 `assemblyIdentity version` 写死 `0.4.2.0`，不跟 Cargo 版本走；它只影响程序集标识，不影响 exe 的 FileVersion。清单里还声明了 Common-Controls 6.0（`:4-6`，GPUI 按名导入 `TaskDialogIndirect` 需要）、`PerMonitorV2`（`:8`）和 Win10 兼容 GUID（`:10-12`）。

## 10. 清理

- 临时脚本和截图放临时目录，测完用顶层 `rm '<路径>'` 移入回收站。`Remove-Item` 会被安全策略拦，裸 `mavis-trash <路径>` 也会被拦。
- 源码里不留测试探针。
- 源码、文档和测试夹具里不写本机绝对路径、工具链安装路径和 Windows 用户名；测试夹具一律用中性示例路径（如 `C:\ProgramData\QingYi`），文档里的命令用 `$root` 指项目根。
- `target/` 里除了构建输出，还有历次开发留下的检查脚本和旧产物，可以忽略。

## 11. 发布前核对清单

1. 重新 build 和 test。正式实例占用文件时不清理其产物，使用独立输出目录。
2. exe 的 FileVersion、ProductVersion 等于 Cargo 版本，OriginalFilename 等于 `轻译.exe`。
3. `release-<版本>\轻译.exe` 与对应构建输出目录（`target\out-050*\release\轻译.exe`）哈希一致。
4. 源码 zip 的条目数与逐条哈希一致。
5. 不遗留本次测试的预览实例；不要终止用户的正式实例。
6. 预览配置已还原。
7. 事件日志里最近没有 qingyi 崩溃记录。

## 12. 常见构建错误

| 现象 | 原因与处理 |
|---|---|
| `unexpected argument '--manifest-path' found` | `--manifest-path` 放到了子命令前面，移到 `build` / `test` / `clean` 之后 |
| 脚本无法执行 | 执行策略 Restricted：用 `powershell -ExecutionPolicy Bypass -File '<路径>'`；或 `Invoke-Expression (Get-Content -LiteralPath '<路径>' -Raw)`，脚本含中文时加 `-Encoding UTF8` |
| 找不到 `fxc.exe` | 设 `GPUI_FXC_PATH` 指向 `target\shader.exe`，或让 `build-windows.ps1:6-11` 用 clang 现造 |
| `GPUI renderer has changed` | 上游 GPUI 变了，补丁字符串或计数对不上；先看 `directx_renderer.rs` 现状，再改 `build-windows.ps1:25-38` |
| `Windows resource compiler required` | PATH 里没有 `windres`（GNU）或 `rc.exe`（MSVC） |


