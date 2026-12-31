# 实现要点与踩坑

每条都是「为什么这么做 / 哪些做法会失败 / 怎么验证」。0.5.0 的行号供定位，优先按函数名查找。
架构见 [architecture.md](architecture.md)，界面见 [ui.md](ui.md)，构建见 [build-and-ship.md](build-and-ship.md)。

## 1. GPUI 与合成

| 现象 | 原因 | 做法 |
|---|---|---|
| 原生输入框被 GPUI 画面盖住 | 原版 GPUI 0.2.2 把交换链放在原生子窗口之上 | 私有补丁把 `CreateTargetForHwnd(hwnd, true)` 改成 `false`（`tools/build-windows.ps1:28-29`），原生 EDIT 再加 `WS_EX_LAYERED` + alpha 255（`src/ui/translate.rs:408`、`:431`） |
| 悬停时文字不变色 | 文字颜色在排版阶段就烘进 `TextRun`，而排版阶段还没有命中框、不套用 `hover` / `active` 样式 | 用 `on_hover` 记状态，在基础样式里设 `text_color`（关闭按钮图标：`src/ui/settings/view.rs:635`、`src/ui/translate.rs:1376`）；`hover` 里只改 `bg` 这类绘制期属性 |
| 半透明白面板第二次绘制发灰 | DirectComposition 的目标 alpha 是相加的，预乘 alpha 必须和 RGB 一样衰减 | 补丁把 `DestBlendAlpha` 从 `D3D11_BLEND_ONE` 改成 `D3D11_BLEND_INV_SRC_ALPHA`（2 处） |
| 进程意外退出 | GPUI 0.2 最后一个窗口销毁即退出 | `translate::run` 先开一个 8×8 隐藏 `Host` 窗口保命（`src/ui/translate.rs:97`），并用 `seal` 钉死（见下一行） |
| 桌面多出一块透明、点不动的区域 | GPUI 在显示器变化（接拔显示器、虚拟显示器、切换主显示器）时会把「从未显示过」的窗口 `ShowWindow(SW_SHOWNORMAL)` 出来；保活窗口带 `WS_EX_NOREDIRECTIONBITMAP`，于是变成几乎铺满全屏的透明矩形并吃掉点击 | 私有补丁给 `handle_display_change_msg` 与 `activate()` 加 `IsWindowVisible` 守卫（`tools/build-windows.ps1:40-59`）；应用侧再把保活窗口压成 8×8、加 `WS_EX_TRANSPARENT｜WS_EX_NOACTIVATE`，并子类化拦下 `WM_SHOWWINDOW` / `WM_DISPLAYCHANGE`（`src/ui/translate.rs` 文件末尾的 `seal` / `keep_hidden`） |
| 构建出的程序界面不对 | 少了环境变量或补丁 | 必须同时给 `QINGYI_COMPOSE=layered`、`GPUI_FXC_PATH`、`--config target/glass.toml` |
| `GPUI renderer has changed` | 上游 GPUI 变了，补丁字符串或计数对不上 | 先看 `directx_renderer.rs` 现状，再改 `build-windows.ps1:25-38` 的字符串与计数守卫 |

**不要改共享 cargo registry**：补丁只放在 `target/glass-src/`，通过 `target/glass.toml` 覆盖（`build-windows.ps1:12-13`）。

## 2. 原生回调与重入

- **原生回调只入队命令，不在 GPUI 持有借用时重入。** 显示/隐藏设置窗口必须 `PostMessage`（`src/ui/settings/native.rs:31`、`:36`）；系统弹窗经 `post`（`:272`）投递 `WM_POPUP`，单槽 pending，已有请求直接丢弃，modal 标志防重入。
- **`TrackPopupMenu` 会跑嵌套消息循环**，必须在 GPUI 释放借用之后进入，所以语言菜单用 `PostMessage(WM_LANGUAGE)` 触发（`src/ui/translate.rs:875`、`:924`）。
- **文件夹对话框同理**：`Popup::Folder` 经 `native::post`（`src/ui/settings/native.rs:272`）投递，`popup`（`:281`）里才调 `common::pick_folder`（`src/ui/common.rs:110`），`SHBrowseForFolderW` 同样会跑嵌套消息循环。`pick_folder` 里的 `CoInitializeEx` 只把计数加一，**不 `CoUninitialize`**（和 `backdrop.rs` 的 `com` 一样）。
- **同步显示窗口会触发激活、布局和重绘**，此时仍持有 GPUI 的 App/Window 借用，会崩或死锁。

## 3. 线程与锁

- `Shared` 的锁只在读写字段时短暂持有，**不要跨越界面调用**（`src/app.rs:128`、`:149`）。
- 流式输出最多每 60 ms 投递一次 `WM_JOB`（`src/app.rs:455`），否则消息队列会被刷爆。
- UIA 可能很慢，探测放到常驻工作线程，不在钩子线程里跑（`src/app.rs:1127` 注释、`:1128` 的 `WORK`）。

## 4. 探测与输入

- **探测选区绝不注入按键**（`src/app.rs:1060`）。注入会污染用户正在用的应用。
- 探测用 95 ms 定时器（`:993`），并在探测前后都用 `valid()` / `still_valid()`（`:996`、`:1004`）校验：钩子仍开、目标仍是前台、焦点没变、左键已松开、epoch 没变。
- 密码框不探测（`src/app.rs:977`；`src/platform/uia.rs:104` `focused_password`），快捷键和工具条也不读、不复制密码框里的内容（`focus_is_password@630`、UIA 报 `Read::Blocked`）。
- **只看焦点元素会漏掉选区**（PDF 阅读器、浏览器内嵌文档的焦点常停在工具栏或容器上）：`uia` 按「焦点 → 鼠标位置的元素 → 目标窗口 → 各自的祖先 → 鼠标位置元素下的子树」收集候选（`src/platform/uia.rs:177`、`:194`、`:232`）。探测时把选区结束的位置传进去（`detect@996`），点工具条按钮时用记下的位置（`toolbar_pt`）。
- **UIA 说「没有选区」不等于真的没有**：`detect`（`src/app.rs:1062`）在鼠标下面是文本控件或光标是 I 形时隔 120 ms 最多重试两次（提供程序提交选区慢）；仍没结论时按「光标是系统 I 形」（`ibeam@1009`）或「那一片是文档/文本控件且光标是自绘的」（`custom_cursor@1023`）兜底（`plausible@1056`，需开 `clipboard_fallback`）。**只认系统 I 形会漏掉 PDF 阅读器**——它们基本都用自绘光标。代价是偶尔会在没选区的地方弹工具条，点翻译会提示「没有选中文字」。**第一遍就确定要弹（兜底已成立）或确定是密码框时，重试改变不了结果，直接跳过两遍重试和两段 120 ms 等待**——PDF 阅读器里工具条慢半拍就慢在这两遍上；日志行带 `重试=` 和 `耗时=`，可以据此确认。
- `--debug` 的日志按「探测取消：…」「UIA 焦点元素/鼠标元素/窗口元素：…」「UIA 候选 N 个…」「UIA 探测耗时：收集/链上读取/子树/文本区」「探测选区：…（带重试次数和耗时）」「工具条操作取消：…」「读取选区：…」「剪贴板快照：…」「复制选区：…」记，不含任何选中文本；复现问题时按这几行定位。元素描述要跨进程多问几趟，**只在开了日志时才计算**（`util::log_enabled`），关日志时探测不再为诊断付钱。
- 读取选区放在独立线程里等，最多 700 ms（`uia_read@620`）：UIA 提供程序卡住时不会把主线程一起拖死，超时按「没读到」处理，再走剪贴板回退。
- `paste_to`（`src/platform/input.rs:126`）依次校验窗口存在、剪贴板写入（`:131`）、修饰键已松开（`:135`）、前台、焦点未变，再注入 Ctrl+V。**不恢复原剪贴板**，这是有意的取舍。
- 剪贴板快照按格式分别复制（`src/platform/clipboard.rs:144`）：可移动内存块（含私有格式）直接拷字节，位图用 `CopyImage`，图元文件用 `CopyEnhMetaFileW` / `CopyMetaFileW`；锁不出来时先当位图试、再当图元文件试（有些应用把 GDI 对象挂在私有格式上）。**调色板和都试不出来的句柄复制不了，整体放弃快照**，不碰用户的剪贴板。`copy_selection`（`:278`）靠剪贴板序列号变化判断是否复制成功，序列号变了但文本还没到就继续等，最多 600 ms。
- **格式号别记错**：CF_ENHMETAFILE 是 14，15 是 CF_HDROP；CF_DSPBITMAP / CF_DSPMETAFILEPICT / CF_DSPENHMETAFILE 是 130 / 131 / 142（`src/platform/clipboard.rs:20-27`）。早先按 15 当成增强型图元文件，剪贴板里有文件拖放时快照直接失败。
- **工具条按距离淡出**（`src/platform/hook.rs:193`、`:201`）：鼠标到工具条矩形的距离在 64 逻辑像素以内保持原样，之后线性淡出，到 232 完全透明并收起；量化成 32 档，只有档位变了才 post `WM_TOOLBAR_FADE`，避免每次鼠标移动都重画。`set_fade`（`src/ui/toolbar.rs:492`）重画时**衬底要一起淡**（`backdrop::fade@609`），否则玻璃、高光和投影会留在原地。
- **键盘输入立刻收起工具条**用低级键盘钩子（`key_proc@125`）：只观察、不拦截，工具条没显示时什么都不做。钩子里绝不阻塞；自己注入的 Ctrl+C / Ctrl+V 也会被它看到，那时工具条早已收起，不受影响。
- `SetForegroundWindow` 常被前台锁挡住：`activate` 会借前台线程的输入队列再试（`src/platform/win.rs:497`）。仍然失败时，可行做法是先 `SetWindowPos(HWND_TOPMOST, SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE)`，再用 `WindowFromPoint` + `GetAncestor(..., 2)` 校验目标后才点击、输入。

## 5. 自动化验证（本项目实际踩过）

- **不校验前台就点击或输入会误伤用户应用**：早先一次把点击和一段英文加 Ctrl+Enter 发到了前台的用户应用。之后一律先确认前台窗口是目标窗口，再点击、输入。
- 早先还有一次误触，已截图核对输入框为空、没有发出消息。
- 通知气泡的触发方式：翻译完成不弹气泡；`Alt+Shift+R`（替换）在一次验证里没有弹「无法替换」气泡，**原因未查明**；`Alt+Shift+A`（切换划词助手）能可靠弹气泡，但会改写预览配置，测完必须还原。
- 划词工具条的悬停效果**没有做可视核对**。

## 6. 配置与凭据

- **不要打印配置内容。** 一次工具报错把预览配置整份（含 `api_key_enc` 密文块，非明文）打进了工具日志。
- API Key 以 DPAPI 密文保存：`api_key` 标 `#[serde(skip_serializing)]`，落盘是 `api_key_enc`（`src/config.rs:30-32`、`:300-303`、`:316`）。
- 凭据只出现在原生 EDIT 里，不进 GPUI 元素 id、异步通知和日志（`src/ui/service_dlg.rs`）。测试连接失败时 `probe_message` 只回显状态码映射，**不回显服务端原始响应**（`src/ui/settings/editor.rs:8`）。
- 用 PowerShell 改配置的两个坑：`Set-Content -Encoding UTF8` 会带 BOM；`Get-Content -Raw | ConvertFrom-Json` 读无 BOM UTF-8 会乱码，并把配置整份打进输出。
- 配置结构全部 `#[serde(default)]`，加字段不会让旧配置失效。
- **配置文件永远留在默认目录**（`app_dir()/config.json`，`src/config.rs:290-291`）：自定义数据目录只带走历史记录、术语库、日志和 selftest 输出，否则「读配置要先知道目录、知道目录要先读配置」。
- **切换数据目录必须重载内存里的 History/Glossary**（`src/app.rs:346-350`）：两个结构在 `load()` 时就把路径存进了自己，不重载的话之后每次写入都还落在旧目录。切换前先写 `.qingyi-write-test` 确认目标可写（`:337-340`）；目标已有同名文件时保留目标文件，旧目录的文件留着当备份。

## 7. 界面细节

- **多行 EDIT 的 `WM_SETTEXT` 不产生 `EN_CHANGE`**，必须手动补发，否则界面以为文本没变（`src/ui/translate.rs:1055-1065`、`src/ui/settings/native.rs:551-555`）。
- **modal 时不要二次 `TranslateMessage`**：Win32 泵已经翻译过（`src/ui/settings/native.rs:581-590`）。
- **`SHGetPathFromIDListW` 在 windows 0.58 里固定要 `&mut [u16; 260]`**（`src/ui/common.rs:124-126`）：传更长的缓冲区直接报 E0308（`expected an array with a size of 260`）；超过 MAX_PATH 的路径它自己返回失败。
- **GPUI canvas 被移除后不再有 prepaint**：切换服务类型时必须显式隐藏对应的子 HWND，否则原生框会悬空（`src/ui/settings/editor.rs:112-122`）。
- 壁纸源在首次使用和切回壁纸时读取。不要先撤下实时模糊再等图片异步解码：`refresh_image` 直接创建 `RenderImage`，`handoff` 将交接推迟到壁纸首帧之后。回调要判断是否已切回毛玻璃。只清空窗口的 `Arc` 不等于释放图集引用；换图时要调用 `Window::drop_image`，品牌图同理。
- 合成器必须在已初始化 WinRT 且有 STA `DispatcherQueue` 的线程创建；`com`（`backdrop.rs:538`）发现线程已有单元模型就返回 false，调用方**不得**再 `CoUninitialize`，否则毛玻璃合成器失效。
- `WM_MOUSELEAVE` 在 windows 0.58 里没有导出，用本地常量 `0x02A3`（`src/ui/toast.rs:14`）。
- 在安全函数里直接调 unsafe Win32 函数会报 E0133，需要包 `unsafe {}`。
- 加载点用 `GWLP_USERDATA` 当标志位（`src/ui/translate.rs:951`、`:954`），不额外分配状态。
- **输入框的焦点提示色由「焦点或悬停」驱动**：GPUI 画的框和原生 EDIT 读同一份状态（`src/ui/settings/native.rs` 的 `HOVER@72` / `hovered@74` / `set_hover@83`，加上 `GetFocus()`），所以任何状态下框和文字框都是同一个颜色；`hover` / `active` 只改边框颜色，不再改底色（`src/ui/settings/view.rs:401`）。离开时只有当前悬停仍是它才清掉，先后顺序无关。
- **不要整块下移投影**：所有填充矩形一起下移会让底边连续几像素处在最深阴影中。按半径逐圈下移，外扩量加下移量不得超过衬底预留范围。改曲线后检查合成后的 8 位透明度，不只看浮点曲线。
- **开关行的提示要顶到玻璃两端**：开关行用 `mx(-PANEL_PAD)` 把悬停灰底和键盘焦点外圈拉到玻璃内沿，再补 `px(PANEL_PAD - 1.)` 让内容位置不变，圆角取玻璃的 `PANEL_RADIUS`（`src/ui/settings/view.rs:47-48`、`switch@394`）。改玻璃的内边距或圆角时，这两个常量要一起改。

## 8. 主题

- **`Theme` 没有 `glass` 字段**：`frost` / `panel` / `rail` 的 `glass: bool` 入参表示「下方有可用的玻璃层」，`solid || !glass` 时返回不透明色（`src/ui/theme.rs:677-692`、`:761-767`）。写新控件时别假设下面一定是玻璃。
- **二级透出率不能直接用面板透明度代替**：分别量化各层 alpha，再将所有透过率相乘。满档以 0.4.7 主层为目标反算面板覆盖率。壁纸回退按实际 `painted` 选面板；壁纸系数相对校正后的图。工具条另测彩色壁纸与悬停叠色，勿用整窗透明度代替背景调节。
- 滑杆使用 `preview_drag` 按帧合并。不要在鼠标移动时保存配置或调用完整 `retheme`。预览色和正式色分离，退出预览必须清除临时调色板；保存时仅触发一次正式刷新。原生选色器仍通过 `WM_POPUP` 打开。
- 主题色点单排，不在卡片上显示预设名称。左侧选中项及输入翻译与右侧分组必须共用 `Theme::card`，不能在左侧再叠加一层导航底色，否则同样的半透明色会显得不同。
- 字形与文字不能共用选中色：图标用 `t.icons`（当前方案 0% 透明度基准），标签使用 `t.text`、`t.secondary` 或 `t.error`。系统高对比保留高亮和高亮文字的原生配对。`tone` 控制同色渐变，黑白灰不借用紫色；关闭按钮使用 `close_colors()`。
- 85/20 是新默认值，50/50 只用作旧曲线中点回归。浅色玻璃卡片的基础柔影固定为 0x1A，不能随背景透明度增强、淡出或跳过绘制。`edge_highlight` 仅控制边线，不要用它计算投影，也不要误改窗口合成器外沿投影。调整文字保护时需覆盖实时玻璃、壁纸回退和工具条悬停。

## 9. 工具链与脚本

| 现象 | 原因 | 做法 |
|---|---|---|
| `unexpected argument '--manifest-path' found` | 参数顺序 | `--manifest-path` 放在 `build` / `test` / `clean` 之后 |
| `.ps1` 无法执行 | 执行策略 Restricted | `powershell -ExecutionPolicy Bypass -File '<路径>'`；或 `Invoke-Expression (Get-Content -LiteralPath '<路径>' -Raw)`，脚本含中文时加 `-Encoding UTF8` |
| 找不到 `fxc.exe` | 系统没装 SDK | 设 `GPUI_FXC_PATH` 指向 `target\shader.exe`，或让 `build-windows.ps1:6-11` 用 clang 现造 |
| 数组运算结果奇怪 | PowerShell 逗号优先级高于算术运算符 | `@($a / $n, $b / $n)` 会变成数组除法，每个除法要加括号 |
| GDI+ 报「路径中具有非法字符」 | 在 JS 模板字符串里写了 `'target\tt2'`，`\t` 变成制表符 | 反斜杠写成 `\\` |
| 删除被拦 | 安全策略 | 只能用顶层 `rm '<路径>'`（运行时转到回收站）；`Remove-Item` 和裸 `mavis-trash <路径>` 都会被拦 |
| 产物没包含最新改动 | `cargo` 显示 `fresh` 只比较时间戳 | 打包前 `cargo clean -p qingyi --release` 再编 |

## 10. 打包与发布

- 约定：`release-<版本>\` 放 `轻译.exe` + `qingyi-<版本>-source.zip`；zip 根目录平铺、路径用正斜杠，条目为 `build.rs`、`Cargo.lock`、`Cargo.toml`、`src/**`、`tools/**`。
- `tools/qingyi.manifest:3` 的程序集版本写死 `0.4.2.0`，不跟 Cargo 版本走；它不影响 exe 的 FileVersion。
- 独立发布到新版本目录，不覆盖运行中的正式程序。打包前检查进程及近期的应用崩溃事件。
- 测试脚本和截图放临时目录，测完移入回收站；源码里不留测试探针。

## 11. 已知空白（未核实）

- 划词探测与读取改成了多候选元素 + 重试 + 光标兜底 + 更稳的剪贴板回退（`src/platform/uia.rs`、`src/platform/clipboard.rs`、`src/app.rs`），已通过编译和 `cargo test --release`（64 项），但**还没有在具体的 PDF 阅读器里实测通过**（实测中 UIA 报 `No`、光标是自绘的，已据此放宽兜底并加了诊断日志，待复现验证）；本轮又加了「第一遍确定要弹就跳过重试」，同样只在编译和测试里验证过。

- 工具条普通及悬停字色已测极端背景对比度，尚未实机目测。模拟 128 轮交接检查了换图和回收逻辑，不代表已实测进程工作集、显存或闪屏。
- `Alt+Shift+R` 替换路径在一次验证里没有弹「无法替换」气泡，原因未查明。
- `src/ui/settings/backdrop.rs`、`src/ui/settings/native.rs`、`src/ui/settings/view.rs` 的规则来自只读代码审查，没有逐条运行验证。
- 本轮（自定义数据目录）已通过编译和 `cargo test --release`（64 项通过，实际运行），但**没有运行程序做可视核对**：文件夹对话框、数据目录面板和切换后的历史/术语刷新都只在代码和测试里验证过。
- 「Yi」图标 6 版已生成待选，**尚未接入**：现有图标仍由 `tools/app-icon.rs` 程序化绘制「译」字，`build.rs` 生成 `qingyi.ico` 与 `brand.bmp`。
- 开关行提示加宽到玻璃两端、圆角对齐（`src/ui/settings/view.rs` 的 `switch`）没有做可视核对；工具条在 Acrobat 里的弹出提速同样待实测。


