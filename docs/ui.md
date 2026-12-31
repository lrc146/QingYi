# 界面实现

0.5.0：发布构建及 88 项测试通过。已测滑杆范围、颜色通道、调色板隔离和卡片取色。未启动桌面预览，未实测帧率、内存、显存和闪屏。行号供定位，优先按函数名查找。
架构见 [architecture.md](architecture.md)，构建见 [build-and-ship.md](build-and-ship.md)，踩坑见 [gotchas.md](gotchas.md)。

## 1. 四个窗口与共用衬底

| 窗口 | 文件 | 承载方式 | 特点 |
|---|---|---|---|
| 翻译窗口 | `src/ui/translate.rs` | GPUI 画布 + 原生 EDIT | 分层合成，自适应高度 |
| 设置窗口 | `src/ui/settings.rs` + `src/ui/settings/*` | GPUI 画布 + 原生 EDIT | 非模态，草稿校验 |
| 划词工具条 | `src/ui/toolbar.rs` | 分层 Win32 窗口 | 自绘底色、墨迹和悬停反馈，实时模糊与投影由下层衬底提供 |
| 通知气泡 | `src/ui/toast.rs` | 非分层 GDI 窗口 | 不抢焦点，自动消失 |

前三个窗口的玻璃衬底共用 `src/ui/settings/backdrop.rs` 的合成器层（见第 6 节）。

## 2. 翻译窗口

### 2.1 宿主与事件循环

- `run(rx)`（`src/ui/translate.rs:91`）：按 `composed()` 设置 `GPUI_DISABLE_DIRECT_COMPOSITION`（`:93`），开一个 8×8 的隐藏 `Host` 弹出窗口（`:85`、`:97`）保住进程，再在 `cx.spawn` 里循环 `rx.recv()` → `dispatch`（`:144`）。图形初始化失败时 `common::alert` 后 `cx.quit()`。
- `Event`（`:34`）：`Preferences` / `Open` / `Progress` / `Key` / `Language` / `Theme` / `Backdrop`。对外入口 `send@54`、`show_with@59`、`show_input@62`、`update@71`、`retheme@74`、`native@77`。
- `views@122` 找出所有翻译窗口；`open_height@129` 决定新窗口初始高度；`place_window@294` 摆位。

### 2.2 分层合成

- `composed()`（`:375`）= 编译期 `option_env!("QINGYI_COMPOSE") == Some("layered")`（`:378`）**且**运行时命令行没有 `--compat`（`:379`）。
- composed 时原生 EDIT 带 `WS_EX_LAYERED`（`:408`）并 `SetLayeredWindowAttributes(..., 255, LWA_ALPHA)`（`:431`），于是 EDIT 浮在 GPUI 交换链之上；这依赖私有 GPUI 补丁把交换链放到分层子窗口之后（见 [build-and-ship.md](build-and-ship.md) 第 2 节）。
- 未 composed 时 `GPUI_DISABLE_DIRECT_COMPOSITION = "1"`，退回原版行为。

### 2.3 原生输入框

- 原文框控件 id `1005`（`:484`）；第 i 个译文框 `1006 + i`（`:607`、`:666`）。
- `make_editor@402` 负责建框；`Panel@392` 描述一个译文面板。

### 2.4 父窗口子类

- `WM_NCCALCSIZE`（非最大化时）返回 0，让客户区占满窗口（`:1015`）；最大化时保留内缩。
- `WM_NCHITTEST`：圆角外不拦点击（`:1017`）。
- 位置和尺寸变化同步衬底 `backdrop::sync`（`:1026`、`:1034`）；`WM_DESTROY` 销毁衬底（`:1036`）。
- `WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT` 走 `common::field_color`（`:1037`）。
- `WM_COMMAND`：原文框 `EN_CHANGE`（`:1038`）。多行 EDIT 的 `WM_SETTEXT` 不产生 `EN_CHANGE`，所以手动补发（`:1053-1061`）。
- `WM_SETTLE = WM_APP + 282`（`:928`）与 `settle@932`；`SETTLING`（`:929`）防重入。

### 2.5 编辑器子类

- 加载点：`GWLP_USERDATA` 当标志位（`:951`、`:954`），配合 `LOADING_TIMER`（`:931`）和 `hint_text`（`:964`）在空框里画提示；判定在 `:1091-1101`，原文框不显示加载点。
- 滚轮冒泡（`:1067`）。
- 键位表在 `:1109-1117`：Ctrl+Enter 翻译、Esc 关闭、Ctrl+Shift+C 复制、Ctrl+Shift+P 固定、Ctrl+A 全选。
- GPUI 派发原始消息时没有全局 `TranslateMessage`，所以子类手工补一次（`:1127`、`:1138`）。

### 2.6 GPUI 画布与原生框对齐

`field()`（`:1150`）在 GPUI canvas 预绘制时把逻辑 bounds 换成物理像素，按内容裁剪区 `SetWindowRgn`（`:1180`）并 `SetWindowPos` 对齐原生输入框，滚出裁剪区就隐藏（`:1184` 清区域）。

### 2.7 衬底三分支

`refresh_backdrop`（`:537`）三分支：

1. 纯色：衬底只画高光和投影，不模糊。
2. 实时毛玻璃：`backdrop::attach(self.h, CORNER, true)`（`:543`）。
3. 自绘壁纸底：`backdrop::refresh_image` 先准备同步可绘制的图像。若之前是实时玻璃，`handoff` 让 `render` 在壁纸首帧后通过 `on_next_frame` 关闭实时模糊；切回玻璃时跳过旧回调。无图时回退到不透明底。

设置与翻译窗口的 `refresh_backdrop` 共用两级缓存。`backdrop::material` 在切回壁纸时清掉桌面快照；同一材质下复用快照。每个窗口的 `WallpaperImage` 随深浅、壁纸渐变或亮度范围变化重新生成，移动、缩放不重读桌面。实时模糊生效或改用纯色时丢弃窗口图。衬底仍按位置、尺寸和 DPI 同步。

### 2.8 自适应高度

常量在 `:1415-1432`：

| 常量 | 值 | 含义 |
|---|---|---|
| `TITLE` | 42 | 标题栏 |
| `LANGUAGES` | 54 | 语言栏 |
| `GUTTER` | 12 | 上下留白 |
| `RESULTS_GAP` | 9 | 译文面板间距 |
| `FOLDED` | 40 | 折叠面板高度 |
| `LINE` | 21 | 12 号正文一行 + 输入框自带留白 |
| `FIELD_PAD` | 6 | 输入框内边距 |
| `PANEL_CHROME` | `FOLDED + 10 + 14` | 面板自身高度 |
| `PANEL_MIN` | 110 | 面板最小高度 |
| `SOURCE_CHROME` | `9 + 8 + 14 + 7 + 32` | 原文框自身高度 |
| `SOURCE_MIN` / `SOURCE_MAX` | 108 / 236 | 原文框高度范围 |
| `META` | 55 | 底部进度行 |
| `MIN_HEIGHT` | 354 | 窗口最小高度 |

- `field_width(window) = (window - 66).max(40)`（`:1435`）；`panel_height@1439`、`source_height@1443`、`idle_source_height@1448`、`wrapped_lines@1454`。
- `open_height`（`:129`）按「标题 + 原文框 + 语言栏 + 每个服务的空面板」给初始高度，并 `clamp(MIN_HEIGHT, 900)`（`:142`）；译文流式到达后窗口再往下长。
- `fit`（`:721`）识别出用户手动拖拽过就不再改尺寸。
- 底部那行只在有提示时出现：未启用翻译服务时显示「未启用翻译服务，请打开设置」（`:632`、`:678`）；发起翻译到第一个进度到达之间显示「正在翻译…」（`:1716`）。翻译过程中不再显示「还有 N 个服务正在翻译…」，`meta` 为空时 `meta_height()`（`:685`）返回 0，整行不画。
- `render`（`:1495`）发现视口与客户区相差超过 1 px 就 post `WM_SETTLE`。

### 2.9 动作与配色

- `Action`（`:339`）与 `action@767` 分发；`implAction` 的 `key@1262` 给出快捷键标签。
- `button`（`:1270`）与设置窗口一样用低饱和度底，避免整块按钮使用高饱和强调色。
- `Session@359`：`replaced_by_next@367`、`accepts@370`、`material@384`。

### 2.10 语言菜单

`From` / `To` 用 `PostMessage(WM_LANGUAGE)`（`WM_APP + 281`，`:924`）触发 `TrackPopupMenu`；必须等 GPUI 释放借用后再进菜单，因为 `TrackPopupMenu` 会跑嵌套消息循环（`:875` 注释）。

### 2.11 测试

`src/ui/translate.rs:1755` 起 6 个：多服务固定与取消固定、自然高度、面板随文本增长、服务命令独立。

## 3. 设置窗口

### 3.1 生命周期与尺寸

- 非模态 GPUI 窗口；隐藏的 Win32 宿主管托盘和钩子，翻译工作区有独立生命周期（`src/ui/settings.rs:1-2`）。
- `dispatch`（`:180`）：已有窗口就 `receive`；没有且是 `Show` 时按光标所在屏工作区和 `main_size`（`:170`）居中建窗。`main_size` 把窗口夹在 688–900 × 438–672（`:173`），最小 688×438（`:194`），透明标题栏。建好后按需 `navigate`，再投递 `native::reveal(v.h, true)`（`:219`）。
- `prepare`（`:149`）只在 composed 时建合成器队列；`material`（`:227`）只设 DWM 深色和去边框。
- `Signal` 经 `emit` 转为 `translate::send(Event::Preferences)`。正式更新由 `Event::Theme` 转发 `settings::Signal::Theme`。`Event::Preview` 仅让翻译窗口重绘并使原生输入框无效，不重新挂接衬底、不回发设置窗口。

### 3.2 状态与草稿

- `Settings`（`:237`）持有窗口句柄与原生字段、衬底状态、当前页、草稿/已保存/原始配置、6 个有效快捷键、提示与校验错误、历史记录与服务表单、滚动句柄、键盘焦点顺序。
- 草稿在 `src/ui/settings/draft.rs`：`Draft`（`:229`）把数字、代理、快捷键等易出错的输入放进 `text` 数组，配置本身只在 `validate`（`:257`）通过后才交给 `app::save_config`。
- `sync_assistant`（`:416`）只在草稿里的助手开关仍等于已保存值时才接受外部切换，避免覆盖其他未保存编辑。
- 校验范围（`:257`）：历史条数 10–100000、超时 3–120、偏移 −2000–2000、最大字符 50–100000；代理地址仅在 custom 模式校验（`http(s)://`、非空、不以 `/` 开头、无空白）；快捷键逐个解析、查重并规范化。`page_of`（`:91`）把非法字段映射回页面。

### 3.3 提交与撤销

- `commit`（`:552`）：先回收原生文本并同步助手开关；`draft == saved` 直接返回；逐项 `validate`，聚焦框非法时保留输入、给提示，显式保存会跳到该页并在下一帧聚焦；其余非法框回退到已保存值后继续；全部通过才 `app::save_config`，然后用新快照重置 `saved`/`draft`、重新绑定字段、刷新历史与有效快捷键并给提示。
- **不变量：校验失败绝不写配置，不完整的输入不污染运行配置。**
- `apply_data_dir`（`:623`）不走草稿校验：切换数据目录立即生效并写配置，成功后把三份草稿的 `data_dir` 同步成新值，并刷新历史与术语。
- `Revert`（`:705`）：关闭服务表单、`draft = origin`、重新绑定、清校验、提交、重绘外观。`dirty`（`:312`）为 `draft != origin`，只有 dirty 时页脚才显示「撤销本次」。

### 3.4 原生控件 `src/ui/settings/native.rs`

- `Controls::new`（`:111`）：父窗加 `WS_CLIPCHILDREN`（`:116`）；按字段表建 `EDIT`，子控件 id 从 `3100` 起（`FIRST@23`）；composed 时同样带 `WS_EX_LAYERED`；`EM_SETLIMITTEXT` 限长（`:154`）；用 `SetWindowSubclass` 挂编辑器和父窗口两个子类。
- DPI 变化时 `refresh`（`:182`）重算字体；`Drop`（`:247`）恢复原字体并释放 HFONT。
- `reveal`（`:29`）和 `hide`（`:34`）必须 `PostMessage`，不能在 GPUI 还持有 App/Window 借用时同步显示或隐藏。
- 弹窗：`Popup`（`:262`）经 `post`（`:272`）投递 `WM_POPUP`（`WM_APP + 312`，`:24`），单槽 pending，已有请求就丢弃；`popup`（`:281`）里选择器用 `tray::menu`，删除/退出用 `common::confirm`，术语导入导出用 `common::pick_file`，数据目录用 `common::pick_folder`（`:317`）。`WM_POPUP` 处理时先置 `shared.modal` 防止重入（`:404`）。
- 父窗口子类（`:371`）：非最大化 `WM_NCCALCSIZE` 去掉客户区外灰带；圆角外 `WM_NCHITTEST` 返回 −1；`WM_CLOSE` 只隐藏、modal 中忽略；`WM_CTLCOLOR*` 走 `common::field_color`；`WM_COMMAND` 里 `EN_CHANGE` 只对部分字段发 `Changed`（源/译文框不发），`EN_KILLFOCUS` 在非源/译文字段上发 `Commit`。
- 编辑器子类（`:533`）：空框画 hint；**多行 EDIT 的 `WM_SETTEXT` 不产生 `EN_CHANGE`，提示词字段手动补发**（`:551-555`）；滚轮到边界才转发父窗，提示词可内部滚动；Ctrl+A 全选；**只有非 modal 时才 `TranslateMessage`**，modal 时 Win32 泵已经翻译过，绝不二次翻译（`:581-590`）。
- 键盘 `keypress`（`:347`）：Ctrl+F 搜索、Ctrl+S 保存、Ctrl+Tab 翻页、Tab 移动焦点、Esc 逐级返回、Enter 视字段而定（源/译文加术语、搜索吞掉、提示词不吞、服务表单提交、其余保存）。

### 3.5 服务编辑浮层 `src/ui/settings/editor.rs`

- `probe_message`（`:8`）只回显状态码映射（401/403、404、429、400–599），**不回显服务端原始响应**，防止敏感头被回显。
- `add_service`（`:26`）生成不重复的 id；`open_editor`（`:41`）/ `close_editor`（`:85`）管理原生字段的显示与清空。
- `editor_action`（`:98`）：切换 provider 且类型变化时，除了 `form.changed()` 还要显式隐藏 URL..EMAIL 的子 HWND（`:112-122`）——GPUI canvas 被移除后不再有 prepaint，不隐藏会留下悬空的原生框。

### 3.6 视图层 `src/ui/settings/view.rs`

- 右侧 `panel`、左侧 `sidebar_card`（输入翻译、选中导航项）与翻译窗口 `sheet` 统一用 `Theme::card(glass, painted)`、`panel_edge` 和 `has_panel_shadow` 判定。左侧玻璃不额外覆盖侧栏色，保留分隔线、选中指示条和键盘焦点框；高对比选中项使用系统高亮色。
- `level` 按下时记录滑杆几何，`slider_events` 在窗口捕获阶段跟踪移动和松开，越界取端点。`preview_drag` 通过 `on_next_frame` 每帧只处理最后一个位置，预览不修改草稿。松手时 `set_level` 用最终坐标提交一次；Esc、切页、失活、关闭或捕获被抢走时取消。两侧 − / + 可用 Tab 和键盘激活，百分比步长 1%，RGB 步长 1。
- `button`（`:232`）：Primary 高 34 半粗，其余 32；Primary / Neutral / Disabled 用 `surface` + 细边 + hover `lifted(surface)`，Danger / Quiet 透明；中性底规则见 `:280`。
- 「主题色」单行显示 10 个 26 像素色点，选中显示勾与外圈，不显示名称。自定义颜色区域显示原始色样、十六进制值及三个 0–255 渐变滑杆，改变一个通道时保留其余两个。`Popup::Color` 保留 `ChooseColorW`，确认才发送 `Signal::Color`。
- `sidebar`（`:522`）宽 210，窗口小于 805 时用紧凑 172；`header`（`:636`）60 高拖拽区加最小化/最大化/关闭；`footer`（`:696`）状态、提示与撤销按钮。
- `render`（`:779`）：背景按 `painted` / 玻璃 / 纯色三分支选渐变；实时玻璃另铺一层 `under()` 底色；内容最大宽 `CONTENT_MAX = 828`（`:749`）；服务表单打开时清空焦点顺序，使背景不可键盘操作。
- 侧栏与「关于」共用 `prepare_mark` 生成的 96×96 品牌图。`mark_pixels` 输出自上而下的 BGRA，颜色变化时先 `drop_image` 回收旧纹理，高对比使用纯色块与「译」字。
- 局部 `hair()`（`:34`）和翻译窗口的同名函数共用 `Theme::hairline`。开关底轨用 `switch_track`，原生输入提示用 `secondary`。

### 3.7 页面

- `view/pages.rs`：`general@20`、`look@94`、`keys@146`、`selection@168`、`translation@207`、`services@239`、`terms@361`、`network@480`、`about@509`。常规页第三个面板是「数据目录」（`:55-92`）：当前路径 + 「更改…」（`Act::PickDataDir`）/「恢复默认」（`Act::ResetDataDir`）。关于页依次是简介、翻译窗口快捷键、数据与隐私，最下方是项目地址（GitHub 图标加地址，点击 `Act::OpenRepo` 经 `win::open_url` 用系统默认浏览器打开，打不开时给出提示）；图标由 `prepare_repo_icon` 按 `icons.normal` 生成内嵌 SVG 并缓存。
- `view/history.rs`：`history_tools@26`（搜索、计数、清空、分页，待确认的删除/清空在原位显示确认条）、`history_footer@122`、`history@154`（空态、按日期分组）、`history_row@210`（单击展开、双击重译、复制原文/译文、删除）。
- `view/service.rs`：`service_sheet` 全窗遮罩加浮层，宽度按类型不同（AI 526、MyMemory 342、公共 294），高度不超过视口减 36。浮层从 `chrome` / `surface` 取色，高对比时遮罩不透明。

### 3.8 测试

`settings.rs:988`（4 个）、`draft.rs:310`（10 个）、`editor.rs:177`（1 个）、`view.rs:757`（2 个）。

## 4. 划词工具条

- 分层窗口：`WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED`（`src/ui/toolbar.rs:66`）。
- `show_at` 只把实时模糊成功记作 `glass`。绘制时实时玻璃使用 `under` + `veil`；选择壁纸或实时模糊失败时用 `backdrop::painted` + `painted` 渐变；无图或纯色使用 `chrome`。仅有投影的衬底不等于实时玻璃。
- 命令常量：`CMD_SHOW = 1`、`CMD_COPY = 2`、`CMD_REPLACE = 3`、`CMD_RAW_COPY = 4`、`CMD_RAW_PASTE = 5`、`CMD_MORE = 6`、`CMD_CLOSE = 9`（`:20-26`）。
- 8 秒自动隐藏（`SetTimer(..., 8000)`，`:453`、`:533`）；显示时 `hook::set_toolbar(true, rc)`（`:455`），隐藏时清掉（`:468`）。
- `paint` 使用 10 磅粗体标签、12 磅符号。白色字形蒙版的三个颜色通道合为灰度覆盖率；悬停和常态都用 `toolbar_ink` 的中性深色或纯白，高对比时按系统色反转。`toolbar_scrim` 增加局部保护色。释放字体前要从 DC 换出。

## 5. 通知气泡

- 非分层 GDI 窗口（`win::create`，`src/ui/toast.rs:38`），不抢焦点。
- `WM_MOUSE_LEAVE` 在 windows 0.58 里没有导出，用本地常量 `0x02A3`（`:14`）。
- 普通提示 1.8 秒、错误 3.2 秒（`:94`）。
- 鼠标停在上面时底色压一档，但不取消定时器；点一下就关掉。`show@75`、`hide@105`。`retheme@54` 只使可见通知重绘。

## 6. 衬底合成器 `src/ui/settings/backdrop.rs`

设置窗口、翻译窗口、工具条共用。每个宿主一个 `Layer`，不重定向位图，内容交给 Windows 合成器：背景模糊加饱和、圆角几何裁剪、外圈高光与投影。

- 常量（`:57-74`）：`STEP = 8`、`RADIUS = 9`、`VIVID = 1.4`、`SIGMA = 24`、`REACH = 40`、`SHADOW_RADIUS = 32`、`SHADOW_STEPS = 32`、`DROP = 8`；`USE_HOST_BACKDROP = 17`（即 `DWMWA_USE_HOSTBACKDROPBRUSH`）、`EXCLUDED_FROM_PEEK = 11`。
- `Layer::create`（`:200`）：先建合成器队列，再建 `WS_EX_NOREDIRECTIONBITMAP | TOOLWINDOW | NOACTIVATE | TRANSPARENT | LAYERED` 的弹出窗，挂 `DesktopWindowTarget`，建阴影圈、裁剪玻璃、HostBackdropBrush 和 rim。任何一步失败就拆窗返回 `None`，调用方退回壁纸。
- `follow`（`:302`）：宿主隐藏时跟着隐藏；按 DPI 缩放 reach / radius / sigma；`SetWindowPos` 贴到宿主之后并四周外扩；最大化时关掉圆角、阴影和 rim；阴影随深浅色、rim 随主题色、玻璃画刷随深浅色与 sigma 重建。
- 效果：`Effect`（`:100`）只向合成器暴露 D2D GaussianBlur（硬边）和 Saturation；`brush_for`（`:499`）暗色 1.55、亮色 1.35；`rim_brush`（`:484`）画外圈高光。
- 投影：32 圈从贴边开始按半径比例下移，最大下移 8，底部总范围不超过 40 逻辑像素。`falloff`（`:422`）叠加 9 像素接触影和末端平滑归零的环境影；`shadow_alphas`（`:431`）从外向内根据已量化的累计透明度反算每一圈，减少色阶误差。
- `under_proc`（`:547`）不擦除不绘制，`WM_NCHITTEST` 返回 −1 让圆角外的点击穿透。
- 生命周期：`prepare@563`、`queue@516`、`com@538`、`attach@569`、`sync@593`、`detach@621`、`destroy@630`。
  - 合成器必须在已初始化 WinRT 且有 STA `DispatcherQueue` 的线程创建，控制器进程期常驻。
  - `com`（`:538`）发现线程已有单元模型就返回 false，调用方**不得**再 `CoUninitialize`，否则毛玻璃合成器失效。
  - `attach` 失败即 `destroy`；`sync` 失败也拆层并返回 false。
- 壁纸：复用桌面快照。`wallpaper`（`:843`）按窗口矩形从快照里裁；快照由 `snapshot`（`:871`）在第一次有窗口要画壁纸时解码（窗口所在显示器，铺满后按 1/8 取样）。`material`（`:832`）记下每次刷新时的材质：上一次不是壁纸而这次是，就丢掉快照重读一次，所以从毛玻璃或纯色切回壁纸会读到新壁纸；换壁纸、换显示器、窗口怎么动都不会重读。`source`（`:900`）/ `desktop`（`:911`）依次尝试 `IDesktopWallpaper`、`TranscodedWallpaper`、注册表、纯色；`decode`（`:993`）用 WIC 放大铺满后居中裁剪成 32bppPBGRA。
- `Frame`：`blur` 三次盒式模糊，`vivid` 提饱和度，`settle` 校正亮度，`scale_to` 双线性放大，`render` 将 BGRA 缓冲移交给 `gpui::RenderImage`。不再经过 BMP 编码、异步解码或全局图片资产缓存。
- `window_image` 保留 1:1 边缘以防采到图集邻块。`update_wallpaper` 每窗只保留一张图，校正参数相同时复用，替换或退出时通过 `Window::drop_image` 释放旧图集引用。`painted` 同时供工具条使用。

## 7. 主题 `src/ui/theme.rs`

- 内部使用 sRGB `RRGGBB`，在 GDI 边界用 `bgr@886` 转为 COLORREF。带透明度的绘制色为 `RRGGBBAA`。
- `Theme@206`：`dark`、`strong`、`solid`、`material`、各层颜色和可用亮度区间 `span`。`Material@187` 分 `Glass` / `Wallpaper` / `Solid`。`glass` 不是主题字段，它由各窗口按实时模糊或壁纸图是否可用决定。
- `system@576` 优先读 Windows 高对比度，直接使用 `GetSysColor` 返回的窗口、文字和高亮色，不强加染色。`--contrast` 预设以 7:1 为目标。系统关闭透明效果、`--opaque` 或选择纯色时，主背景和分组均不透明。
- `resolve_dark@569` 优先使用明确的深浅选项；跟随系统才读取 `--dark` / `--light` 和 `AppsUseLightTheme`。
- `palette@378` 解析默认紫色、Windows 主题色和自定义 RGB。低饱和度（<0.08）逐渐减淡背景，黑白灰使用中性渐变。`tone@174` 先量化通道差再平移，减少低浓度下的色相偏移。`IconInks@198` 固定取当前配色在 0% 透明度的普通、辅助、错误及主题图标色。
- `base@248` 生成主背景、卡片和侧栏。两项均为 50% 时，实时玻璃先叠浅色 80% 或深色 75% 的底色，再加 24% 渐变。壁纸使用 55% 渐变。浅色面板在实时玻璃 / 壁纸上为 72% / 64%，深色为 70% / 62%；侧栏玻璃区不再叠加额外底色。纯色也保留同色系层次。
- `base@248` 按实时玻璃最不利的灰度端点校正正文、辅助和错误文字，不读取选定色相；`glass_backdrops@450` 逐端模拟实际合成，`settle@480` 限制壁纸亮度。`recolor@511` 拟合装饰色；`gradient@750` 从 0% 时的控件底色生成同色渐变，系统高对比保留原生配对。
- 公共绘制入口：`painted@698`、`veil@701`、`under_gradient@711`、`frosted_panel@717`、`card@721`、`hairline@793`、`has_panel_shadow@809`、`panel_edge@812`、`close_colors@823`、`panel_shadow@841`。无衬底时用 `frost(false)` / `panel(false)` / `rail(false)`。默认 85% 透明度、20% 显色浓度；旧配置保留已存值，重置只改这两项。
- `Appearance::transparency` 和 `intensity` 都为 0–100。前者使用受文字对比度约束的相对通透度，分别控制实时底色与壁纸覆盖率；后者缩放 `tone` 的通道差，不直接把强调色铺到整窗。纯色禁用透明度，高对比禁用两项。只有保存成功才经 `app::retheme` 分发主题变化。
- `GlassLevels@30` 保留 0–50% 的覆盖率，50–100% 线性降低主层和面板各自的覆盖率。实时主层有效透出率为 `(1−under) × (1−veil)`，二级再乘 `(1−panel)`。按量化后的 alpha 计算，满档浅色主层 / 二级约 40.28% / 23.53%，深色约 37.89% / 29.57%；0.4.7 主层分别为 23.57%、29.54%。壁纸主层 / 二级约 96.08% / 89.67%，指相对模糊且经过 `settle` 的图，不是原始桌面。`frosted_panel(painted)` 按实际衬底选层。超过 50% 后工具条中性保护色逐渐增强，浅色玻璃卡片始终保留基础柔影（alpha 0x1A，下移 3 px，模糊 10 px，扩散 −1 px），投影颜色使用固定的图标主题色与中性灰混合。50%–75% 的过渡只控制边线。深色、无玻璃衬底、纯色和高对比不新增卡片投影，窗口外沿投影不变。
- 28 项主题测试（`:982` 起）：50/50 中点沿用分组与主背景至少 1.10:1 的检查。85/20 新默认检查实际合成两端有渐变、卡片或边线对主背景至少 1.10:1，并逐档比对投影颜色、偏移、模糊和扩散与 0% 时完全一致。浅深色、三种材质、10 个预设与 6 个额外 RGB 样本，逐档检查图标和文字分离；101 档透明度与 0/20/50/100 四档浓度检查普通文字至少 4.5:1，最高浓度下工具条普通和悬停文字至少 7:1。另测满档 360 色相、透出率上限、壁纸回退和预览隔离。

## 8. 视觉约定

1. **玻璃不套玻璃**：第 3 层半透明背景要么是铺满整行的通栏，要么落在不透明画布色上，不叠在玻璃上。前提是非 `strong`、非纯色（glass 生效）模式。
2. **普通按钮保持低饱和度**。主背景可轻微着色，分组更接近中性色。开关、指示条和百分比滑杆用同色渐变。标签、选中文字、历史服务名和成功信息不取主题色。
3. **悬停反馈要看得见**：普通控件用 `overlay` 或 `lifted`。左侧输入翻译和选中项悬停只改边框，不用不透明色覆盖共用玻璃；选中项保留图标、加粗文字和竖条。
4. **圆角外不拦点击**：圆角窗口的 `WM_NCHITTEST` 在圆角外返回 −1（翻译窗口 `:1017`，设置窗口 `native.rs`，衬底 `backdrop.rs:519`）。
5. **关闭按钮悬停**：`close_colors()` 在浅色用错误色配白 X，深色用深红配白 X，高对比用 `accent` / `on_accent`。文字颜色在排版时写入 `TextRun`，所以用 `on_hover` 记状态、在基础样式里上色（`src/ui/settings/view.rs:635`、`src/ui/translate.rs:1376`），背景仍用 `hover`。
6. **衬底必须跟着窗口走**：位置、尺寸、DPI、最大化变化都要 `sync`。壁纸缓存按 `same_wallpaper_as` 判断能否复用，不要仅凭图片存在就跳过刷新。

## 9. 界面相关测试清单

| 文件 | 数量 | 位置 |
|---|---|---|
| `src/ui/theme.rs` | 28 | `:982` |
| `src/ui/settings/backdrop.rs` | 3 | `:450` |
| `src/ui/settings/draft.rs` | 10 | `:310` |
| `src/ui/translate.rs` | 6 | `:1755` |
| `src/ui/service_dlg.rs` | 3 | `:131` |
| `src/ui/history.rs` | 1 | `:104` |
| `src/ui/toolbar.rs` | 2 | `:413` |
| `src/ui/settings.rs` | 4 | `:988` |
| `src/ui/settings/editor.rs` | 1 | `:177` |
| `src/ui/settings/view.rs` | 2 | `:757` |


