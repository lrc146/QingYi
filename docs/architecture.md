# 架构

当前版本 0.5.0，行号供定位，优先按函数名查找；改了代码请同步改这里的行号。
界面实现见 [ui.md](ui.md)，构建与打包见 [build-and-ship.md](build-and-ship.md)，踩坑见 [gotchas.md](gotchas.md)。

## 1. 进程与线程

- 单进程。主线程同时跑 Win32 消息循环和 GPUI 事件循环（入口 `src/app.rs:1325` `run()`）。
- 主窗口是一个 0×0 的隐藏 `WS_POPUP`，只用来收消息、挂托盘和热键；真正的界面都是 GPUI 窗口。
- GPUI 0.2 最后一个窗口销毁即退出，所以 `ui::translate::run` 先开一个 8×8 的隐藏 `Host` 弹出窗口保命（`src/ui/translate.rs:85`、`:97`），再在 `cx.spawn` 里循环 `rx.recv()` → `dispatch`（`:91`、`:144`）。
- 每个翻译服务一个线程（`src/app.rs:370` `start_job`）；划词探测有一个常驻工作线程（`on_timer@1112` 里的 `WORK@1128`）；UIA 每线程一个 COM 对象（`src/platform/uia.rs:354-356`）。
- 跨线程只通过 `post()`（`src/app.rs:178`）投递消息，界面状态只在 UI 线程改。

## 2. 模块地图

| 文件 | 行数 | 职责 | 关键入口 |
|---|---|---|---|
| `src/main.rs` | 21 | 声明模块（含按路径引入的 `tools/app-icon.rs`），`main()` 调 `app::run()` | `:19` |
| `src/app.rs` | 1514 | 入口、全局状态、任务、消息、热键、托盘、划词调度、数据目录切换 | `run@1329`、`start_job@374`、`job_done@526`、`schedule_probe@954`、`set_data_dir@322` |
| `src/config.rs` | 339 | 配置结构、默认值、DPAPI、原子写 | `path@301`、`load@305`、`save@322` |
| `src/engine.rs` | 463 | 四种服务实现、流式解析、术语替换 | `run_stream@357`、`openai@231`、`edge@50`、`google@101`、`mymemory@139` |
| `src/http.rs` | 327 | WinHTTP 封装、会话池、重定向 | `request@151`、`request_stream@163`、`send_once@212` |
| `src/history.rs` | 287 | 历史 JSONL、分页、revision | `insert@87`、`snapshot@139`、`rewrite@182` |
| `src/glossary.rs` | 185 | 术语表 JSON、CSV 导入导出 | `applicable@90`、`import_csv@102`、`export_csv@139` |
| `src/text.rs` | 291 | 预处理、换行合并、标识符拆分、术语替换、分块 | `preprocess@209`、`apply_glossary@147`、`chunk@177` |
| `src/lang.rs` | 109 | 20 种语言表、语种粗判 | `LANGS@8`、`guess@53` |
| `src/util.rs` | 207 | 宽串、日志、预览开关、数据目录、base64、原子写 | `app_dir@69`、`preview@64`、`log_enabled@51`、`apply_data_dir@99`、`data_dir@104`、`write_atomic@184` |
| `src/platform/win.rs` | 544 | 类注册、建窗、状态指针、位置、激活、焦点 | `register_class@102`、`create@125`、`place@432`、`activate@497` |
| `src/platform/hook.rs` | 240 | 鼠标钩子（划词触发、距离淡出）、键盘钩子（按键收起工具条） | `install@135`、`set_toolbar@176`、`fade_level@201` |
| `src/platform/uia.rs` | 376 | UI Automation 探测与读取选区 | `detect@369`、`selection@374` |
| `src/platform/input.rs` | 146 | 按键注入、粘贴到输入框 | `paste_to@126` |
| `src/platform/clipboard.rs` | 285 | 剪贴板读写、快照、复制选区 | `copy_selection@278`、`snapshot@178` |
| `src/platform/dpapi.rs` | 32 | DPAPI 加解密 | `protect@9`、`unprotect@20` |
| `src/platform/tray.rs` | 70 | 托盘图标与菜单 | `add@31`、`menu@45` |
| `src/platform/autostart.rs` | 48 | 开机自启动（HKCU Run） | `set@14` |
| `src/platform/icon.rs` | 78 | 按 DPI 换窗口图标 | `apply@34` |
| `src/platform/hotkey.rs` | 146 | 热键解析、格式化、注册、备选 | `parse@55`、`register@120`、`candidates@131` |
| `src/ui/translate.rs` | 1827 | 翻译窗口 | `run@92`、`dispatch@145` |
| `src/ui/settings.rs` + `settings/*` | 1031 + 4437 | 设置窗口（状态机、草稿校验、原生控件、衬底、视图） | `dispatch@180`、`commit@552` |
| `src/ui/toolbar.rs` | 617 | 划词工具条 | `show_at@440`、`hide@490`、`set_fade@505` |
| `src/ui/toast.rs` | 239 | 通知气泡 | `show@75`、`retheme@54` |
| `src/ui/theme.rs` | 1699 | 同色渐变、零透明度图标、文字对比度与固定卡片柔影 | `GlassLevels@30`、`tone@174`、`get@941`、`reload@926`、`panel_shadow@841` |
| `src/ui/common.rs` | 146 | 公共控件初始化、输入框配色、文件/文件夹对话框、确认框 | `field_color@29`、`pick_file@53`、`pick_folder@110` |
| `src/ui/history.rs` | 113 | 历史页的页面状态 | `Records@24` |
| `src/ui/service_dlg.rs` | 206 | 服务表单（凭据只进原生 EDIT） | `ServiceForm@23` |

## 3. 启动与命令行

`run()`（`src/app.rs:1325`）的顺序：

1. 解析参数：`has()` 判开关，`value()` 取后面的值。
2. `--selftest`（`:1334`）直接走 `selftest`（`:1249`）并返回，不建窗口；默认把结果写到 `data_dir()/selftest.txt`（`:1297`）。
3. `--silent`（`:1340`）、`--debug`（`:1341-1344`，日志到 `data_dir()/qingyi.log`）。
4. 按是否预览选互斥体和主窗口类名：预览 `QingYiPreviewInstance` / `QingYiPreviewMain`，正式 `QingYiSingleInstance` / `QingYiMain`（`:1347-1351`）。
5. `startup(silent, already_running)`（`:1316`）返回 `Startup`（`:1310`）：`Ignore` 直接退出；`RaiseSettings` 找到已有主窗口并 `PostMessage(WM_SHOW)`；其余继续初始化。
6. `win::init()` → `ui::settings::prepare()` → `theme::set_appearance` + `theme::reload` → `common::init_controls()` → 注册主窗口类 → 建 0×0 隐藏窗口 → 挂托盘。
7. 数据目录在读完配置后定下来：`shared()`（`:155`）、`selftest`（`:1251`）和 `--debug`（`:1343`）都先 `util::apply_data_dir(cfg.general.data_dir)`；配置文件始终留在 `app_dir()`。
8. 主循环交给 `ui::translate::run(inbox)`。

`--preview` 由 `util::preview()`（`src/util.rs:64-67`）判断，只认**第一个参数**，所以必须写在最前面。

## 4. 全局状态与消息

- `Shared`（`src/app.rs:128`）放在 `OnceLock<Mutex<Shared>>` 里（`STATE@146`），用 `shared()`（`:151`）取。**锁只在读写字段的短时间内持有，不要跨越界面调用。**
- 其他全局：`TASKBAR_MSG`（`:147`，`TaskbarCreated` 消息 id）、`CLEANED`（`:148`）。
- `post`（`:178`）是唯一跨线程入口；`config_snapshot@187`、`effective_hotkeys@191`、`notify@196` 是界面层读状态/发气泡的入口。

| 常量 | 值 | 位置 | 用途 |
|---|---|---|---|
| `WM_JOB` | `WM_APP + 10` | `src/app.rs:24` | 槽位有更新，界面重画 |
| `WM_JOB_DONE` | `WM_APP + 11` | `src/app.rs:25` | 全部服务完成 |
| `WM_SHOW` | `WM_APP + 13` | `src/app.rs:26` | 激活已有主窗口 |
| `WM_TOAST` | `WM_APP + 14` | `src/app.rs:27` | 通知气泡 |
| `WM_PROBED` | `WM_APP + 15` | `src/app.rs:930` | 探测到选区，显示工具条 |
| `WM_PANEL` | `WM_APP + 16` | `src/app.rs:786` | 打开设置/历史等面板 |
| `WM_TRAY` | 自定义 | `src/platform/tray.rs:9` | 托盘消息 |
| `WM_SELECTION_END` / `WM_TOOLBAR_HIDE` | 自定义 | `src/platform/hook.rs:12-13` | 选区结束 / 工具条隐藏 |
| `WM_TOOLBAR_FADE` | `WM_APP + 4` | `src/platform/hook.rs:14` | 鼠标离工具条的距离变了，重画不透明度 |
| `WM_SETTLE` | 自定义 | `src/ui/translate.rs:928` | 翻译窗口稳定后重排 |
| `WM_LANGUAGE` | 自定义 | `src/ui/translate.rs:924` | 语言菜单 |
| `WM_POPUP` | `WM_APP + 312` | `src/ui/settings/native.rs:24` | 设置窗口弹窗 |
| `WM_FIELD_FOCUS` / `WM_REVEAL` | 自定义 | `src/ui/settings/native.rs:25-26` | 字段聚焦 / 显示设置窗口 |

## 5. 翻译任务（Job）

- `JobKind`（`src/app.rs:41`）：`Show` / `Input` / `Replay` / `Copy` / `Replace` / `InputBox` / `Test`；前三种 `shows_window()`（`:52`）会开翻译窗口。
- `Slot`（`:70`）是单个服务的状态，`Job`（`:103`）是一次任务，`JobView`（`:117`）是给界面的快照。
- `start_job`（`:370`）：
  1. 文本预处理。
  2. 源语言等于目标语言时改用 `fallback_target`（`:389-390`）。
  3. 取术语、筛出启用的服务。
  4. 先 `post(WM_JOB)`，让界面把空框画出来。
  5. 每个服务一个线程跑 `engine::run_stream`；`on_text` 写槽位，最多每 60 ms 投递一次 `WM_JOB`（`:455`）。
  6. 全部完成投递 `WM_JOB_DONE`。
- `job_done`（`:522`）：非 `Test` 时写历史并通知 `settings::history_changed()`；`Show`/`Input`/`Replay` 走 `translate::update`；`Copy` 写剪贴板并弹气泡；`Replace`/`InputBox` 走 `input::paste_to` 并按结果弹气泡。
- 界面读取用 `view_of@490`、`current_view@504`、`should_auto_copy@509`、`first_error@514`、`capture_focus@590`。
- 没有取消令牌：任务一旦开始就跑完。

## 6. 划词链路

1. `hook.rs` 装 `WH_MOUSE_LL`（`src/platform/hook.rs:141`）。拖选超过阈值（`is_drag@188`）或双击（`DBL_TIME@27`，安装时按系统双击时间夹到 200–1000 ms，`:137`）才 post `WM_SELECTION_END`；工具条显示时外部点击 post `WM_TOOLBAR_HIDE`（`set_toolbar@176` 告诉钩子工具条区域）。
2. `schedule_probe`（`src/app.rs:950`）：钩子关、前台窗口不存在、是自己的窗口、焦点是密码框、有 modal 时直接返回；否则记 `Probe`（`:932`）并 `SetTimer(..., 95 ms)`（`:993`）。
3. `on_timer`（`:1112`）把 `Probe` 交给常驻工作线程，由 `detect`（`:1062`）判断：焦点是 EDIT 类就用 `EM_GETSEL`（`send_timeout(..., 100)`，`:1065`），否则 `uia::detect`（`src/platform/uia.rs:369`）。**探测阶段绝不注入按键**，慢的 UIA 提供程序放到钩子线程之外跑。
4. `uia::detect` 依次看候选元素：焦点、鼠标位置的元素、目标窗口，各带 8 层祖先（`push_chain@177`）；都没结论再从鼠标位置的元素往下扫，最多 48 个节点（`scan@194`）。**只看焦点会漏掉选区**：PDF 阅读器、浏览器内嵌文档里，键盘焦点常常停在工具栏或容器上。
5. UIA 说「没有选区」不等于真的没有：`detect` 在鼠标下面是文本控件或光标是 I 形时隔 120 ms 再试，最多两次；最后仍没结论就按「光标是系统 I 形」（`ibeam@1009`）或「那一片是文档/文本控件且光标是自绘的」（`custom_cursor@1023`、`plausible@1056`）兜底，需开 `clipboard_fallback`。**第一遍就已经确定要弹（兜底成立）或确定是密码框时，重试改变不了结果，直接跳过两遍重试和中间两段等待**，PDF 阅读器里工具条才不会慢半拍；日志行带 `重试=` 和 `耗时=`。
6. `valid`（`:996`）/ `still_valid`（`:1004`）在探测前后校验：钩子仍开、目标仍是前台、焦点没变、左键已松开、epoch 没变。
7. `finish_probe`（`:1145`）记下目标、焦点和选区结束的位置（`toolbar_pt`）→ `ui::toolbar::show_at`。
8. 工具条弹出后，鼠标钩子每次移动都算鼠标到工具条矩形的距离（`distance@193`），按 `fade_level@201` 映射成不透明度：64 逻辑像素以内保持原样，之后线性淡出，到 232 完全透明（量化成 32 档，档位变了才 post `WM_TOOLBAR_FADE`）。主窗口转给 `ui::toolbar::set_fade`（`src/ui/toolbar.rs:489`）重画，衬底跟着设不透明度（`backdrop::fade@581`），淡到 0 就收起。**任意键盘输入**由低级键盘钩子（`key_proc@125`，只观察不拦截）立刻 post `WM_TOOLBAR_HIDE`。
9. 工具条命令 → `toolbar_action`（`:713`）/ `selection_job`（`:682`）→ `read_selection`（`:637`）：`InputBox` 用 `clipboard::copy_selection(true)`，其余先 `uia_read`（`:620`，独立线程里跑 `uia::selection`，最多等 700 ms），没有结论再回退剪贴板 → `start_selection`（`:598`）→ `start_job`。工具条用记下的位置，快捷键用当前鼠标位置（要求鼠标在目标窗口上，`win::point_in_root`）；焦点是密码框（`focus_is_password@630` 或 UIA 报 `Blocked`）时不读也不复制。
10. `Replace` / `InputBox` 在前台是轻译自己的窗口时只弹「无法替换」，不注入按键。

## 7. 热键与托盘

- 6 个热键，id 与名称见 `HOTKEY_IDS`（`src/app.rs:30`）和 `HOTKEY_NAMES`（`:31`）。默认绑定（`src/config.rs:138-143`）：`Alt+D` 划词翻译、`Alt+X` 输入翻译、`Alt+Shift+D` 划词翻译并复制、`Alt+Shift+R` 划词翻译并替换、`Alt+Shift+X` 输入框快捷转译、`Alt+Shift+A` 显示/隐藏划词助手。
- `assign_hotkeys`（`:221`）：显式绑定优先，冲突时用 `hotkey::candidates`（`src/platform/hotkey.rs:131`）给出的备选。注册用 `RegisterHotKey` 加 `MOD_NOREPEAT`（`hotkey.rs:121`）。
- 动作分发：`hotkey_action@918`、`open_input_translate@782`、`open_settings@787`、`open_history@791`、`load_into_translate@795`、`toggle_assistant@800`。
- 托盘：左键开设置，右键菜单（设置、输入翻译、历史记录、划词助手、退出）。`add_tray@865`、`on_tray@888`、`tray::menu@45`；资源管理器重启后按 `TaskbarCreated` 重建图标（`src/platform/tray.rs:68`）。

## 8. 翻译引擎

- `Outcome`（`src/engine.rs:12`）带 `service_id / name / ok / text / detected / ms / error`。任何失败都转成 `Outcome`（`fail@23`），不向外抛错。
- 四种服务类型（`src/config.rs:6-9`）：

| kind | 实现 | 请求 | 分块 |
|---|---|---|---|
| `edge` | `engine.rs:50` | POST `edge.microsoft.com/translate/translatetext` | 4000 字符（`:59`） |
| `google` | `engine.rs:101` | GET `translate_a/single` | 4000 字符（`:110`） |
| `mymemory` | `engine.rs:139` | GET `api.mymemory.translated.net/get`，`contact` 作 `de=` | 450 字节（`:148`） |
| `openai` | `engine.rs:231` | POST `{base}/chat/completions` | 不分块 |

- OpenAI 兼容接口：system 提示词里最多带 50 条术语（`:266`），`temperature 0.2`（`:285`），`stream`（`:286`）。地址以 `/chat/completions` 结尾就不再追加。
- 流式解析：`on_chunk` 累积字节，凑齐整行 `\n` 才交给 `sse_delta`（`:196`），多字节字符跨块不会被切坏；`on_text` 拿到的是累计全文（`strip_think` 之后，`:302`）。
- 兼容回退：流式结果为空且状态是 400/422 时，用 `stream:false` 重发（`:312`）；仍为空就按整段 JSON 取 `choices[0].message.content` 或 `text`；再空报「模型返回了空译文」。
- 成功后 `run_stream` 用 `detected.or(from)` 做一次术语替换（`:380`）。
- `run`（`:404`）是不需要进度的一次性调用（自检用）。

## 9. HTTP 层

- WinHTTP 封装。会话池 `POOL`（`src/http.rs:50`）按代理键 `proxy_key`（`:52`）复用，`acquire_session@76` / `release_session@90`。
- 重定向最多 4 次（`:185`）；拒绝从 HTTPS 降级到 HTTP（`:193`）；跨 origin 时去掉 `Authorization` 和 `Cookie`（`:198`）；超次数报「重定向次数过多」（`:209`）。
- 超时 `WinHttpSetTimeouts(10_000, 10_000, 30_000, timeout_secs * 1000)`（`:245`），`timeout_secs` 下限 3。
- 请求头按切片长度传给 `WinHttpAddRequestHeaders`，不能把结尾 NUL 算进去，否则 WinHTTP 报参数错误（`send_once` 内注释）。

## 10. 配置

- 所有结构都带 `#[serde(default)]`（`src/config.rs:22`、`:72`、`:111`、`:125`、`:173`、`:197`、`:237`、`:250`），加字段不会让旧配置失效。
- `api_key` 标 `#[serde(skip_serializing)]`（`:30`），落盘的是 DPAPI + base64 的 `api_key_enc`（`:32`）；读时解密（`:300-303`），写时只在 `api_key` 非空时重新加密，否则保留旧密文（`:316`）。
- 路径 `app_dir()/config.json`（`:290-291`），保存走 `util::write_atomic`（`src/util.rs:184`）。
- 默认值：
  - 外观：`theme = auto`、`background = glass`、`accent = ""`、`transparency = 85`、`intensity = 20`。旧配置仅补缺失字段，已保存的比例不变；「重置两项」取 `Appearance::default()`；`sanitized` 接受预设和严格六位 `#rrggbb`、归一化大小写并限制两项比例不超过 100。仅改外观时 `save_config` 跳过快捷键重注册和划词重新初始化，只提交一次主题刷新。 `GlassLevels` 从现有透明度推导两层覆盖率，不另存面板参数。设置与翻译窗口将实际 `painted` 状态传给 `frosted_panel`，使实时玻璃回退时也应用壁纸上限。 RGB 滑杆写入原 `accent` 六位颜色字段，不新增配置项。
  - 划词：`enabled`、`double_click`、`clipboard_fallback = true`、`offset 12/12`、`max_chars 5000`（`:186-191`）。
  - 翻译：源 `auto`、目标 `zh-Hans`、备用 `en`、`history = true`、`history_limit = 500`、`timeout_secs = 20`（`:218-230`），其余开关默认关。
  - 代理：`system`（`:245`）。
  - 内置服务：edge 开、mymemory 关、google 关（`:281-283`）。
- `enabled_services`（`:325`）按顺序给出启用的服务。
- 数据目录：`General.data_dir`（`:115`）为空表示默认目录；历史记录、术语库、日志和 selftest 输出跟着它走，`config.json` 始终留在 `app_dir()`。

## 11. 历史与术语

- 历史是 JSONL，每行一个 `Entry`（`src/history.rs:9`）。`id` 不落盘，运行时用自增的 `revision` 分配（`:87-89`）。
- 分页 `PAGE_SIZE = 12`（`:34`）；`snapshot`（`:139`）返回带 `revision` 的 `Snapshot`（`:36`）。
- 行数超过 `limit * 2` 时全量重写（`:82`、`:133`、`:182`）。
- 删除和清空要带 `revision`，对不上直接报错（`:193`），避免陈旧操作删掉别的记录。
- 术语表是 `glossary.json`：`Term`（`src/glossary.rs:6`）带方向（`DIRECTIONS@16`），`applicable(from, to)`（`:90`）筛出适用项；CSV 导入去 BOM（`:102`），导出带 BOM（`:139`）。
- 两个文件都放在 `util::data_dir()` 下（`src/history.rs:65`、`src/glossary.rs:45`），路径在 `load()` 时存进结构体，切换目录后要重新 `load()`。

## 12. 文本处理与语言

- `preprocess`（`src/text.rs:209`）按配置做换行合并（`smart_unwrap@43`）和标识符拆分（`split_identifiers@107`，支持 snake / camel / pascal / kebab）。
- `apply_glossary`（`:147`）做术语替换，替换后跳过目标长度，防止同一位置反复替换。
- `chunk`（`:177`）分块，拼接结果与原文一致。
- 语言表 `LANGS`（`src/lang.rs:8`）共 20 种，每种带 Google 和 MyMemory 的代码。`guess`（`:53`）只按字母字符占比粗判：假名 > 15% → `ja`，谚文 > 15% → `ko`，西里尔 > 30% → `ru`，汉字 > 30% → `zh-Hans`，否则 `None`。

## 13. 平台层

- `win.rs`：类名用 `Box::leak` 转成 `'static`（`src/platform/win.rs:104`）；窗口状态在窗口过程里用 `state_ptr` 裸指针取（`:313`）；`work_area@374`、`clamp_to_work@391`、`place@432`、`activate@489`（被前台锁挡住时借前台线程的输入队列再试，`:507-509`）、`focus_of@581`（`GetGUIThreadInfo`，`:591`）、`own_window@555`、`class_name@567`、`is_edit_class@576`、`send_timeout@600`、`round_corners@612`。
- `uia.rs`：每线程一个 COM 对象（`thread_local` `:354-356`、`with@358`）。`gather@232` 收集候选元素：焦点、鼠标位置的元素、目标窗口，各带 `ANCESTORS@18` 层祖先（`push_chain@177`）；链上没有结论再从鼠标位置或目标窗口往下扫子树（`scan@194`，探测最多 `SCAN_PROBE@20` 个元素、读取最多 `SCAN_READ@21` 个、深度 `SCAN_DEPTH@22`）。`first_text@261` 依次读候选（`read@137` 逐个选区区间取文本），`detect@369` 只判断有没有选区并返回 `Report`（`found` + `texty`），`selection@374` 读出文本。焦点是密码框时一律不探测也不读（`password@100`、`focused_password@104`）。诊断用的 `describe@109`（控件类型、类名、有没有文本模式、选区区间数，不含文本）要跨进程多问几趟，只在开了日志时才算。
- `input.rs`：`paste_to`（`:126`）依次校验窗口存在、剪贴板写入（`:131`）、修饰键已松开（`:135`）、前台、焦点未变，再注入 Ctrl+V；不恢复原剪贴板。
- `clipboard.rs`：快照和恢复只支持白名单格式（`is_hglobal_format@79`、`:93`）；`copy_selection`（`:154`）靠剪贴板序列号变化判断复制是否成功（`:155`、`:173`）。
- `dpapi.rs`：`CryptProtectData`（`:13`）/ `CryptUnprotectData`（`:24`），带 `CRYPTPROTECT_UI_FORBIDDEN`。
- `autostart.rs`：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`（`:6`）下写 `QingYi`（`:7`），值是 `"<exe>" --silent`（`:11`）。
- `icon.rs`：图标资源 id 为 1（`tools/qingyi.rc:3`），`:21` 用 `LoadImageW` 加载，`:36` 按 DPI 选尺寸。
- `hotkey.rs`：`parse@55`、`format@76`、`register@120`、`candidates@131`。
- `tray.rs`：`TRAY_ID@8`、`WM_TRAY@9`、`add@31`、`remove@37`、`menu@45`、`taskbar_created@68`。

## 14. 界面层的入口约定

- 翻译窗口：原生回调只入队命令，不在 GPUI 持有借用时重入（`src/ui/translate.rs` 文件头约定）。事件 `Event`（`:34`）经 `async_channel` 送到 `dispatch`（`:144`）。
- 设置窗口：`Signal`（`src/ui/settings.rs:72`）经 `emit`（`:92`）变成 `translate::send(Event::Preferences)` 回到主循环；`dispatch`（`:130`）负责建窗或转给已有窗口。
- 系统弹窗（文件、文件夹、确认框）一律经 `native::post(Popup::…)`（`src/ui/settings/native.rs:272`）在原生窗口过程里打开；文件夹选择是 `Popup::Folder` → `common::pick_folder`（`:281`、`:317`）。
- 主题：`CURRENT` / `LOOK`（`src/ui/theme.rs:917-918`），`set_appearance@920`、`reload@926`、`get@941`。外观保存或系统主题、颜色变化（含 `WM_DWMCOLORIZATIONCOLORCHANGED`）经 `app::retheme`（`src/app.rs:366`）更新调色板、隐藏工具条、重绘可见通知。`translate::Event::Theme`（`src/ui/translate.rs:265`）同时转发 `settings::Signal::Theme`，无需额外通知设置窗口。两窗通过 `backdrop::refresh_image` 按校正参数复用壁纸。
- 临时配色：`settings::Settings::preview_drag` 每帧合并鼠标移动；`theme::PREVIEW` 只在 GPUI 线程覆盖 `get()`，`committed()` 保持不变。`Event::Preview` 通知翻译窗口刷新颜色，`WallpaperImage::display` 对缓存快照做小图校正，只保留一张临时纹理，结束后释放。松手时走原 `save_config` 通道；取消不写配置。

## 15. 全局不变量

1. 界面状态只在 UI 线程改；工作线程只 `post` 消息。
2. `Shared` 的锁只在读写字段时短暂持有，不跨界面调用。
3. 原生回调（窗口过程、子类、钩子）只入队命令，不在 GPUI 持有借用时重入或开系统弹窗。
4. 探测选区不注入按键。
5. 凭据只出现在原生 EDIT 和内存里，不进 GPUI 元素 id、异步通知和日志；配置内容不打印到日志。
6. 落盘一律走 `write_atomic`；历史删除必须带 `revision`。
7. `config.json` 永远留在默认目录；切换数据目录后必须重载内存里的 History/Glossary。


