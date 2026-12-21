# Scrcpy GPUI Manager

Rust + GPUI + scrcpy/adb 的 Windows 10/11 x64 单文件 exe：多设备管理、
已安装 App 获取与启动、多个 `new-display` 虚拟屏、无边框弹出、
窗口位置记忆、手机端媒体音量控制、设备端 helper 虚拟屏锁定。无黑框（`windows_subsystem = "windows"`），
scrcpy/adb/DLL 内嵌 exe。**文件约束（第十二轮放宽）**：配置存
exe 同目录 `config.json`（不可写时回退
`%APPDATA%\ScrcpyGpuiManager\config.json` 并日志明示；首次启动
自动迁移旧注册表配置，旧值保留未删）；图标只存内存、日志只
复制到剪贴板。除 config.json 外仍不创建其他文件——例外是内嵌
scrcpy/adb/DLL 运行时（Windows 无法从内存加载 exe/DLL，scrcpy
也要从磁盘读 `scrcpy-server` 推送），运行时临时解压到
`%TEMP%\ScrcpyGpuiManager-<pid>\`，退出时自动删除，崩溃残留
下次启动清理。
手机侧例外（用户已放行）：统一 helper dex 推到手机
`/data/local/tmp/scrcpy-gpui-helper.dex`（图标/虚拟屏锁定/主屏
守护共用一个文件，锁定与守护常驻，stdin 流关闭即退出）。

> UI 规格说明：任务描述的 `ui-prototype.html` 不在上传包中，包内是
> React 版原型 `App.tsx`（1259 行）+ `index.css`（100 行），已原样存档在
> `docs/ui-prototype/`，仅作规格，不嵌入 exe、不在运行时打开。正式 UI
> 全部用 GPUI 原生绘制还原，不用 WebView/Tauri/egui。

## 1. 布局还原对照表

完整对照（配色 hex、尺寸密度、交互）见 [docs/LAYOUT.md](docs/LAYOUT.md)。摘要：

| App.tsx 区域 | GPUI 组件 / 文件 |
|---|---|
| 顶栏：logo、标题、版本号（Cargo.toml version）、全局音量+锁定（可拖动滑杆）、启动/关闭主屏幕（状态同步切换）、修改默认参数（模态弹窗） | `src/app/render.rs::render_header`，分段式滑杆 `slider()` |
| 左栏 232px：USB/WiFi 页签、设备卡、刷新、WiFi 连接/无线调试、设备信息（总内存/存储/size/density） | `render_left` / `render_usb_tab` / `render_wifi_tab` |
| 中间：已安装的App（搜索、状态图例、放大条目卡片） | `render_apps` / `render_app_cell`，单击选中（边框指示，无打勾图标）、双击新虚拟屏启动；运行中条目右上角 📌 左侧有仅图标的 ■ 终止按钮（停投屏释放编码器+force-stop，点击不触发选中/启动），状态徽标+内存数值（如 256 MB，无「内存」文字），右上角 📌 置顶按钮（置顶优先于运行中/最近使用，存 config.json），条目响应式网格拉伸填满容器宽度、四周等距 |
| 右栏 300px：当前启动App任务列表 | `render_right_tasks`，运行/排队窗口 + 外部启动的任务，单击选中/窗口置前、双击终止并从列表移除 |
| 底部：日志/adb shell 两标签，向上折叠展开高度=窗口 1/3 + 状态栏（投屏窗口/编码器/音量统计）；adb shell 窗口可向指定设备发送命令并显示输出 | `render_footer`，日志行点击复制；日志区「复制日志」复制纯文本到剪贴板，不建文件 |
| 无边框弹出窗口（原型模拟层） | 真实 scrcpy `--window-borderless` 原生窗口；位置/置顶由 `src/window_state.rs` Win32 跟踪 |
| 配色/字体/圆角 | index.css 变量 → app.rs 顶部常量（bg #14161a、panel #1e2127、accent #4f9cf9 等） |

GPUI 无原生 range/text input：滑杆用 20 段定位 + 按住拖动跨段更新（滑块按值定位）、文本框自绘并处理键盘输入，尺寸配色按原型。

## 2. 方案简述与完整项目

- **GPUI 还原布局**：单个 `AppView` Entity，`div` flex 两栏（232 / flex-1），各栏独立滚动；AppView 由分组子状态组合
  （设备连接 / App 列表 / 虚拟屏固定 / UI，见 `src/app/state.rs`），
  行为在 `src/app/logic.rs`、绘制在 `src/app/render.rs`/`controls.rs`、
  纯数据视图模型在 `src/app/view_model.rs`（可单测）。后台线程
  （adb/scrcpy 命令、图标提取）经 mpsc 回报，500ms tick 刷新进程状态、
  窗口矩形与锁定音量。GPUI 已从 zed monorepo 拆到独立仓库
  `zed-industries/gpui`，锁定 rev
  `ae352876787d0f3ec39592b7ba8fc6186eb4700e`（zed workspace 锁定的版本），
  入口用 `gpui_platform::application()`。**编译验证现状**：GitHub
  Actions（windows-latest，MSVC）持续构建验证，每轮推送自动
  `cargo build --release --target x86_64-pc-windows-msvc` 并上传
  artifact，已多轮构建成功且 exe 经实机迭代验证（投屏/虚拟屏/
  跳转守护/音量/图标等按实测反馈逐轮修复）；本地开发另有
  `cargo check --target x86_64-pc-windows-msvc --tests` 交叉检查
  与宿主机单元测试。
- **单文件内嵌**：`build.rs` 把 `assets/` 全部文件以 `include_bytes!`
  生成静态表，运行时临时解压到 `%TEMP%\ScrcpyGpuiManager-<pid>\`
  并在退出时删除（见上单文件约束）。assets 为空时构建仍成功且不创建
  任何文件，
  启动日志明确报错并回退到 exe 同目录/PATH 的 scrcpy/adb，不伪造二进制。
- **App 图标**：包名 `pm list packages -3`；应用名
  `scrcpy --list-apps`（≥3.0，真实本地化名称）。图标主路线是
  内嵌统一 helper dex（`tools/helper/`，自写 Java 源码+可复现构建脚本，
  预编译 dex 以 base64 文本提交、内嵌 exe，CI 无需 Android SDK）：经
  `adb exec-out` 原始通道 stdin 流式推到手机
  `/data/local/tmp/scrcpy-gpui-helper.dex`（PC 不建文件；旧版走
  `adb shell cat` 二进制 stdin 会被 shell 通道损坏/截断导致 dex
  加载失败且无日志，现已改 exec-out 并校验手机端文件大小），
  `app_process` 调 PackageManager 导出全部非系统 App 的系统渲染
  图标（自适应/主题图标原样，192×192 PNG 经 stdout 二进制协议
  回传内存），dex 留在手机供锁定/守护共用。推送结果/退出码/stdout
  字节数/图标数/stderr 尾行都写日志，失败原因可见。dex/APK 双路径
  保留、确保图标出来：dex 漏掉的走强回退：`pm path` →
  `adb exec-out cat` 把 APK（base+split）流式读入内存解 zip 提取，
  优先级 round > launcher > 自适应前景/背景合成（72/108 裁剪）>
  其他 launcher 位图，同层按密度目录序（xxxhdpi 最高）选，
  统一规范化 192×192；再漏的保留首字母占位。图标只做会话内
  内存 HashMap 缓存。
- **无边框**：虚拟屏与主屏幕镜像都带 `--window-borderless`（去掉
  Windows 标题栏，`params.borderless` 在顶栏「修改默认参数」弹窗可改）。无标题栏
  操作：移动 Alt+左键拖动（scrcpy 原生）、缩放拖边缘、全屏 Alt+f、
  关闭 Alt+Shift+q、右侧任务列表双击终止。
- **音量**：手机端媒体音量（`adb shell media volume --stream 3
  --set <index>`，最大值先 `--get` 查询并缓存，查不到回退 15）。
  scrcpy 转发的就是媒体流，设备级一处设置、该设备全部投屏窗口
  同步生效，取代旧 WASAPI 按 PID 会话枚举（会话晚出现/端点
  差异/过期会话中断整批的问题一并消失）。滑杆拖动经工作线程
  60ms 合并后异步下发，不卡 UI；结果写日志。
- **单实例**：Named Mutex `Local\ScrcpyGpuiManager.SingleInstance`，
  重复启动按标题找已有窗口恢复并置前，然后退出。
- **配置**：存 exe 同目录 `config.json`（原子写：临时文件+
  rename；exe 目录不可写时回退
  `%APPDATA%\ScrcpyGpuiManager\config.json`，启动/保存日志写明
  实际路径；首次启动把旧注册表
  `HKCU\Software\ScrcpyGpuiManager\ConfigJson` 迁移进文件，
  注册表旧值保留未删，之后以 config.json 为准；文件损坏时
  不覆盖原文件、尝试回退路径/旧注册表并日志说明）；保存指定
  设备、全局默认参数
  （顶栏「修改默认参数」弹窗编辑保存，后续启动统一使用）、窗口卡片
  与位置、主窗口 bounds、音量与锁定、最近启动记录。
- **子进程**：`CREATE_NO_WINDOW` 隐藏启动，stdout/stderr 逐行进日志，
  tick 回收已退出进程并同步卡片状态；退出杀全部 scrcpy 并
  `adb kill-server`。错误中文提示 + 原始日志（点击日志行复制）。

### 文件清单

```
Cargo.toml                  依赖与 release profile（opt3/lto/codegen1/strip/abort）
build.rs                    assets/ 内嵌生成
src/main.rs                 入口：单实例、运行时解压、GPUI 窗口、退出清理
src/app.rs                  AppView 根（子状态组合）+ 配色常量
src/app/state.rs            分组子状态（设备/App列表/固定守护/UI）+ 事件类型
src/app/logic.rs            行为：设备/App 动作、编码器锁、守护、tick/事件
src/app/render.rs           绘制：顶栏/左栏/App 网格/任务列表/参数弹窗/底部
src/app/controls.rs         小控件：按钮/徽标/滑杆/文本输入
src/app/view_model.rs       纯数据视图模型（任务条目/参数行，含单元测试）
src/config.rs               配置类型与 config.json 存取/注册表迁移
src/device.rs               adb 设备/WiFi/无线调试、中文错误解释
src/apps.rs                 用户 App 列表、名称、dex 图标+APK 回退、最近使用排序
tools/helper/               统一 helper dex 源码（图标/锁定/主屏守护）/预编译 dex/构建脚本
src/helper.rs               helper dex 内嵌、推送、常驻进程管理、display id 解析
src/scrcpy.rs               运行时解压、参数拼装、子进程管理、版本判断
src/window_state.rs         Win32 窗口跟踪/置前/SetWinEventHook 移动事件（无全局鼠标钩子）
src/volume.rs               手机端媒体音量（media volume --stream 3）
src/display_pin.rs          PC 端 dumpsys 守护兜底（helper 不可用时）+ 运行中 App 检测
src/single_instance.rs      Named Mutex 单实例
docs/LAYOUT.md              布局还原对照表（配色/尺寸/交互）
docs/ui-prototype/App.tsx   原型存档（规格，不进 exe）
docs/ui-prototype/index.css 原型存档（规格，不进 exe）
assets/                     官方 scrcpy/adb 二进制（见 assets/README.md）
scripts/fetch-assets.ps1    官方下载 + SHA256 校验 + 放入 assets/
.github/workflows/rust.yml  GitHub Actions 构建并上传单文件 exe
```

### GitHub Actions

`.github/workflows/rust.yml`：windows-latest → 安装 stable Rust MSVC →
rust-cache 缓存 → `scripts/fetch-assets.ps1` 下载官方 scrcpy 并校验
SHA256（二进制不提交 git，`.gitignore` 已排除）→
`cargo build --release --target x86_64-pc-windows-msvc` →
上传 `scrcpy-gpui.exe` artifact。本地构建同理：先跑
`pwsh scripts/fetch-assets.ps1`（或直接用仓库里已放好的 assets/），
再 `cargo build --release`。`Cargo.lock` 已提交，依赖版本固定。

### 内嵌二进制来源

官方 Genymobile/scrcpy **v5.1** win64 包，2026-12-20 下载，
zip SHA256 `c605b06a5875f54dcceecc499dcee0eca0e3102ecfacf738660c12dbcbdc78d4`，
与官方 `SHA256SUMS.txt` 一致。详见 [assets/README.md](assets/README.md)。

## 3. 使用说明

### USB

1. 手机开启开发者选项与 USB 调试，USB 连接电脑，手机上点「允许」。
2. 左栏 USB 页签点「刷新设备列表」，单击设备设为**指定设备**
   （未授权设备会显示琥珀提示）。后续所有命令都带 `-s <serial>`。
3. 双击 App 条目在新虚拟屏启动（见下）；右侧任务列表双击条目
   终止该 App 并从列表移除。

### WiFi

- 已知 IP：WiFi 页签填 `IP:5555` 点「连接」；「断开」执行
  `adb disconnect`。
- 一键无线调试：先 USB 连接已授权设备，点「一键开启无线调试」，
  程序执行 `adb -s <serial> tcpip 5555`，自动读取手机 wlan0 IP 并
  `adb connect`，之后可拔线。连接成功自动设为指定设备。

### 获取 App 并在虚拟屏启动

1. 指定设备后点中间「获取已安装的App」（`pm list packages -3` +
   名称/图标，图标内存缓存）。左栏底部显示设备总内存/存储/
   屏幕 size（`wm size`）/density（`wm density`）。
2. 搜索过滤，单击选中、双击在新虚拟屏启动；运行中条目有仅图标的 ■ 终止按钮。
   每条目显示状态徽标（未运行/主屏运行中/虚拟屏运行中·display N/
   排队等待编码器/运行中·后台），运行中的显示内存数值徽标
   （如「256 MB」，RSS 约 3 秒刷新，无「内存」文字）。
   条目右上角 📌 小图标点击切换置顶/取消（已置顶高亮，点击不
   触发选中/双击启动），置顶的排最前面（优先于运行中/最近使用），
   置顶列表存 config.json `pinned_apps` 持久化；其余运行中
   优先、再按最近使用排序（本程序启动记录优先，其次设备
   usagestats/recents，读不到时按名称）。条目响应式网格排列：
   列数按中间栏宽度自适应（最小条目约 300px），网格列
   `minmax(0, 1fr)` 拉伸填满容器宽度（不固定卡片宽度、无大片
   空白），四周 12px 等距，名称/包名/状态徽标截断不穿透容器。
3. 双击条目：新建虚拟屏幕启动 App，以默认参数（默认竖屏
   `--new-display=1080x1920/320`，弹出窗口高度 = Windows 屏幕高度、
   宽度按竖屏比例 + `--window-borderless`
   + `--start-app=+<package>`）弹出无边框窗口。可同时多个虚拟屏，
   每屏独立进程。右侧「当前启动App」任务列表列出运行/排队窗口与
   外部启动的任务（含状态/所在屏与编码器占用）：单击选中并把
   scrcpy 窗口置前，双击终止（停投屏窗口释放编码器 +
   `am force-stop`）并从列表移除；排队条目双击只移除排队、
   不误杀在别处运行的 App。
4. 顶栏「⚙ 修改默认参数」弹窗编辑全局参数（分辨率/DPI/帧率/
   码率/视频与音频编码/音频/无边框等开关/编码器上限），点保存
   写入 config.json，后续启动虚拟屏与主屏幕统一使用；已运行窗口
   参数锁定不变。默认竖屏 1080x1920/320、窗口高=屏幕高。
5. 顶部全局音量（可拖动）+ 锁定控制全部窗口；「▶ 启动主屏幕」
   启动无边框主屏幕镜像（已运行时置前，不重复占编码器）；
   底部仅日志，向上展开为窗口高度 1/3，点击任意日志行复制，
   日志区「📋 复制日志」把日志纯文本复制到剪贴板，不建文件。

### 编码器占用锁定（保底两路视频播放）

手机硬件 MediaCodec 编码器并发路数有限，多块 new-display 虚拟屏同时放
视频 App 会互相抢占，导致播放卡死/黑屏。本程序按设备维护编码器占用锁：

- **保底策略（默认）**：每台设备编码器并发上限 `encoder_limit = 2`，
  即两路虚拟屏各放一个视频 App 为保底配置，两路以内保证各自正常播放。
- **第 3 路起切软件编码**：超过硬件上限的新窗口用
  `--list-encoders` 找到的 (sw) 软件编码器（优先 c2.*）以
  `--video-encoder=<name>` 直接启动，不排队、不抢占已运行
  窗口，画质参数不变；设备无对应软件编码器时才退回排队，
  空位释放后按先来后到自动启动。
- **运行实例参数锁定**：已运行窗口的 codec / 码率 / 帧率 / 分辨率锁定不变；
  新窗口启动、指定已有虚拟屏启动 App，都不会重启或改参已运行实例
  （指定已有屏若目标正在运行会明确拒绝并提示改用新建虚拟屏）。
- **两路保底参数组合**：第二路在同一设备启动时，只对新卡自动降参——
  帧面积上限 `1920 × encoder_max_height`（默认 1080，即竖屏
  1080x1920 与横屏 1920x1080 都不降，超面积才等比缩放）、
  码率上限 `encoder_bitrate_cap_mbps = 8`、帧率上限 60——
  避免两路合计撞手机编解码上限；已运行的第一路不受影响，日志会写明降了什么。
- **卡片显示占用状态**：每张窗口卡片显示「编码器占用：占用中 x/2 · 参数已锁定 /
  排队等待 x/2 / 未占用 x/2」。
- 上述三个数值都可在 config.json 里改（`encoder_limit`、
  `encoder_bitrate_cap_mbps`、`encoder_max_height`）；把上限调高前请确认
  手机编码器并发能力，否则视频 App 可能互相抢占。

## 4. 已知限制与最低 scrcpy 版本

- **最低 scrcpy 3.0**：`--new-display` 与 `--start-app` 都是
  **scrcpy 3.0** 引入（2.0 引入的是音频转发）。内嵌官方 v5.1 满足。
  若运行时 scrcpy < 3.0：虚拟屏启动会被明确拒绝并中文提示；
  主镜像启动 App 降级为 `adb shell monkey -p <package> -c
  android.intent.category.LAUNCHER 1`（指定 display 的 monkey 在
  部分 ROM 上不生效，故虚拟屏不做此降级）。
- **GPUI 版本漂移**：GPUI pre-1.0 且 API 变动频繁；本项目锁定上述
  git rev，GitHub Actions 每轮推送在 windows-latest 上实际
  编译验证并产出 exe，实机已多轮迭代（见上「编译验证现状」）。
  升级 rev 时 gpui 与 gpui_platform 必须同 rev，并先核对
  `src/app/`、`src/main.rs` 与新 rev 的 API/examples，CI 构建
  通过后再发布。
- **图标**：dex 路线拿系统渲染图标（`PackageManager`
  系统合成结果，192×192 PNG），覆盖自适应/主题图标；
  dex 失败时回退逐个流式拉 APK 提取（较慢，后台进行），
  两条路线都拿不到的显示首字母占位。**dex 风险**：往手机
  `/data/local/tmp` 推自定义 dex 再用 `app_process` 执行，
  部分设备的安全软件/企业 MDM 策略可能把这种行为当可疑动作
  拦截或报毒（锁定/守护常驻期间 dex 留在手机）。因此 APK 提取兜底路径保证
  可用、不依赖 dex 成功；dex 被拦截时日志会写明推送/执行
  失败原因并自动走兜底，只是图标获取变慢。
- **音量**：手机媒体音量为设备级，该设备全部投屏窗口同步；
  无单窗口独立音量。`media volume` 命令在个别 ROM 上可能
  不可用，失败写日志。
- **鼠标**：已去掉 WH_MOUSE_LL 全局低级钩子（系统超时静默
  摘除风险+全系统鼠标税）。点击/拖动控制不受任何拦截；
  代价是非前台 scrcpy 窗口上的 hover/滚轮不再过滤，可能
  串到背景屏——想滚动某块屏先点击它。窗口移动/尺寸变化
  改用 SetWinEventHook 观察（位置采样更及时），不拦截输入。
- **窗口跟踪 / 记住最后关闭的位置**：运行中每 500ms 按 PID 采样
  scrcpy 窗口矩形（同 PID 多窗口取最大者），写入独立于卡片的
  last-closed 位置表（主镜像按设备、虚拟屏按设备+App，
  config.json 的 `last_window_positions`）；终止删卡、新建虚拟屏
  卡片都不会丢。关闭路径（双击终止、关闭主屏幕、用户直接关
  投屏窗口、程序退出）都会在窗口消失前抓最终矩形并立即保存，
  下次启动同一 App/虚拟屏/主镜像恢复到最后关闭位置。最小化
  矩形（-32000）不覆盖最后一次正常矩形；已停止卡片不再按标题
  采样，避免串到别的窗口。
- **悬浮工具条**：参数开关保留，但未实现 Win32 叠加工具条窗口；
  无边框窗口的置顶/最小化/关闭用任务列表与 scrcpy 快捷键完成。
- **文本输入**：自绘输入框支持基本输入/退格，不支持 IME 组词与
  文本选择；中文窗口标题建议在 config.json 中预置或用英文。

### 虚拟屏固定：禁止 App 跳回主屏幕

App 在 new-display 里跳回主屏，常见原因是复用了主屏上已有的任务、
App 自行以无 launch-display 方式重拉起、输入法/权限弹窗默认落到
display 0。Android 没有给 shell「把任务锁死在某块屏」的 API。第十三轮起
主路线改为**设备端 helper**（`tools/helper/Helper.java`，自写）：
shell 身份 app_process 常驻手机，反射隐藏 API
`IActivityTaskManager.getAllRootTaskInfos/moveRootTaskToDisplay`
结构化读任务、一次 Binder 调用挪回，`registerTaskStackListener`
事件驱动唤醒（无事件时 150ms 轮询兜底）；display id 直接从
scrcpy stdout 的 `New display: … (id=N)` 解析，无识别阶段。
另有主屏守护（guard 模式）：主屏冒出非投屏 App 时，按
launchedFromPackage 判断是否投屏 App 拉起的界面，是则整任务
挪进对应虚拟屏叠在上面，否则关任务（第三方包再 force-stop；
通话/权限/安装器等白名单永不关闭，通话类永不挪动）。
helper 推送/启动失败时自动降级到下面的 PC 端 dumpsys 守护
（`src/display_pin.rs`，保留为兜底）：

1. **出生即固定**：虚拟屏启动 App 用 `--start-app=+<package>`
   （先 force-stop 再启动），杜绝复用主屏旧任务；加
   `--display-ime-policy=local` 让输入法留在虚拟屏；不加
   `--no-vd-destroy-content`，关闭虚拟屏时其 App 被销毁而不是
   被系统搬回主屏。
2. **识别虚拟屏 id**：启动前快照 `dumpsys activity displays`，
   启动后约 150ms 轮询差分，优先绑定 App 任务实际所在的那个
   新建 display（并发启动时旧版取最大 id 会绑错屏），单候选直接
   绑定，识别不到再用 App 任务所在的非零 display 兜底（display
   id 复用/部分 ROM 的 dumpsys 格式解析不到时旧版守护根本不启动）。
   绑定后立即校验 App 是否在该屏，不在就马上拉回。日志会报
   「已固定 … 到虚拟屏 display N」。
3. **守护拉回**：每约 0.5 秒后台轮询 `dumpsys activity activities`，
   检查该包名的**全部**任务：只要有前台任务（`visible=true` /
   `state=RESUMED`）落在虚拟屏之外就算跳转——包括 App 在主屏
   新开第二个任务、旧任务还留在虚拟屏的情况（旧版只看「有任务
   在虚拟屏」就判定正常，这是实测仍跳转的主因之一）。拉回按强
   到弱：`cmd activity display move-stack <rootTaskId> <displayId>`
   （AOSP 真实存在的无损换屏，root 由 `cmd activity stack list`
   解析；全部跳走的 root 先一起移动、只校验一次）→
   `cmd activity stack move-task` 塞回虚拟屏已有 root →
   `am start --display` → `+CLEAR_TOP` 变体（可能清上层栈，日志
   明示）。旧版用的 `move-task-to-display`/`monkey --display`
   拼写在 AOSP 不存在、必然 unknown command，已删除（那是黑屏
   久、拉回靠 am start 碰运气的主因）。被 ROM 拒绝的手段本会话
   不再重试（per-serial 负缓存），上次校验成功的手段优先；
   launcher 组件延后到 am start 兜底才解析并缓存，不占黑屏期。**「重启到虚拟屏」
   （force-stop 重拉）不是常规拉回手段**：默认禁用，只有用户在
   「修改默认参数」里显式开启强制重启最后手段、无损手段全部
   校验无效时才执行，日志明示。**每种手段都回读任务列表校验**
   是否真的落回虚拟屏才算成功：不少 ROM 接受 `am start --display`
   却把已有任务在主屏重新置前，旧版不校验、日志误报「已拉回」
   而 App 还在主屏（另一主因）。每次跳转与拉回结果都写日志；
   校验失败冷却指数退避重试（5→10→20→40→60 秒封顶），不刷屏；日志记耗时与逐手段尝试/拒绝原因。虚拟屏 id 消失（scrcpy 重建）
   且 App 在其他虚拟屏时守护自动重新绑定。若连续 5 次守护
   轮询都未能在 dumpsys 中识别到该 App 的任务（ROM 格式
   漂移/adb 失败/App 已在虚拟屏内退出），日志明确提示并
   建议关闭该虚拟屏后手动重启，不静默重试；恢复识别时
   日志报恢复。
4. **局限（实话）**：这是应用层守护，不是系统硬锁。App 若显式以
   NEW_TASK 且不带 launch display 拉起新 Activity，或 ROM 在焦点
   变化时搬任务，可能在主屏闪现一个守护周期（约 0.5 秒 + dumpsys
   耗时）后被拉回；真正硬锁需要系统/Root 级常驻组件，shell
   权限做不到。

其他改进：App 条目放大（56px 图标/15px 名称），状态由
`ps -A` + `dumpsys activity activities` 后台约 3 秒刷新判定所在屏；
App 区域无内部滚动、高度随内容完整展开全部 App（中间列整体滚动）；默认参数
竖屏 1080x1920 / DPI 320、弹出窗口高度 = 屏幕高度（旧横屏默认
1920x1080/240 的存量配置会自动迁移，自定义参数不动）；全局音量改手机端媒体音量（见上）；图标
Cover 裁剪居中、按钮/徽标不收缩不换行、长文本省略号截断不穿透
容器；旧布局残留的死代码（启动方式/折叠字段、单窗口音量函数等）已删除，
`cargo check` 零警告。

第四轮（用户 v3 HTML）：底部只保留日志（删「投屏窗口」「会话」标签，
统计并入状态栏、恢复会话移顶栏）；删除全部默认参数设置 UI 与对应
死代码（参数改注册表配置）；App 条目等间距网格、运行中的排前面；
「虚拟屏」=新建虚拟屏启动、「主屏幕」=先启动无边框主镜像再打开
App；音量滑杆小圆点按值定位且可拖动；新增纯文本保存窗口（第五轮已改为复制日志到剪贴板）。
`cargo check --target x86_64-pc-windows-msvc --tests` 零警告。

第五轮（单文件约束）：除 exe 外不创建任何文件。配置改存注册表
`HKCU\Software\ScrcpyGpuiManager\ConfigJson`；图标改内存缓存，
APK 经 `adb exec-out cat` 流式入内存提取，自适应图标前景/背景
内存合成；纯文本保存窗口删除，改为「复制日志」到剪贴板；内嵌
scrcpy/adb/DLL 因 Windows 无法内存加载，临时解压到
`%TEMP%\ScrcpyGpuiManager-<pid>\`、退出删除、崩溃残留启动清理。
注：adb 本身可能在用户目录生成 adbkey、scrcpy 会把 server 推到
手机 /data/local/tmp，属 adb/scrcpy 自身行为，非本程序创建。
`cargo check --target x86_64-pc-windows-msvc --tests` 零警告。

第六轮（实测跳转仍发生 + 任务列表）：虚拟屏守护根因修复——
多任务跳转判定（前台任务在屏外即算跳转）、拉回逐手段校验、
250ms 快速绑定且优先 App 实际所在屏、display 消失自动重绑、
轮询缩短到约 1 秒、失败 5 秒冷却重试、每次跳转/拉回写日志，
最后手段 force-stop 在虚拟屏重拉（日志明示）。App 条目删除
虚拟屏/主屏幕/重启/终止四个按钮及对应死代码，单击选中、
双击默认新虚拟屏启动。右侧新增「当前启动App」任务列表
（300px）：运行/排队窗口 + 外部启动任务，状态/所在屏/编码器
占用，单击选中并窗口置前，双击终止运行并从列表移除。
`cargo check --target x86_64-pc-windows-msvc --tests` 零警告。

第七轮（dex 图标 + 顶栏/左栏/排序/内存 + 极致锁定）：用户放行
手机临时 dex，图标改设备端 dex 方案（自编极小 dex 5944 字节，
源码/可复现构建在 `tools/icon-helper/`，预编译内嵌 exe，CI 不改
workflow、无需 Android SDK；运行时 stdin 流式推手机
`/data/local/tmp`，`app_process` 调 PackageManager 导出系统渲染
图标，用完删除；失败回退拉 APK 提取）。顶栏「恢复会话」改
「▶ 启动主屏幕」（无边框主镜像，已运行置前）；「复制日志」改
「⚙ 修改默认参数」弹窗（全局参数可编辑，保存到注册表，后续
启动统一使用）。删除左栏「当前指定设备」区块及死代码，左栏
新增设备信息（总内存/可用、存储/可用、剪切板内容，读不到如实
显示系统限制）。已安装 App 按最近使用排序（本程序启动记录存
config.json 启动记录优先，其次 usagestats/recents），条目 328px、四周 12px
等距；运行中条目显示占用内存（RSS 约 3 秒刷新）。虚拟屏跳转
锁定更极致：守护轮询约 0.5 秒、绑定轮询 150ms、逐个任务无损
移动、校验等待缩短；force-stop「重启到虚拟屏」默认禁用、仅
用户在参数弹窗显式开启才作最后手段。
`cargo check --target x86_64-pc-windows-msvc --tests` 零警告。

第九轮（响应式排列修复 + 内存标注 + 删全部停止 + 置顶）：排列
不对的根因是旧版按估算窗口宽度给条目固定像素宽，但状态徽标+
内存徽标（nowrap/不收缩）的 min-content 比固定宽更宽，flex_wrap
提前换行留大片空白、徽标穿透卡片。改真网格
`grid_cols(n)` = `repeat(n, minmax(0, 1fr))`：估算宽度只决定列数，
条目由网格拉伸填满容器，卡片 min_w_0 + overflow_hidden、状态
徽标可截断、内存徽标只显示数值+单位（如「256 MB」）。删除顶栏
「全部停止」按钮及 `stop_all` 死代码（退出清理仍杀全部子进程）。
条目右上角加 📌 置顶小图标：点击切换置顶/取消（stop_propagation
不触发选中/双击启动，双击不重复切换），已置顶高亮，置顶优先于
运行中/最近使用排序，存注册表 `pinned_apps` 持久化。

第十轮（优等生评审落地）：README 更新编译验证现状（Actions
持续构建+实机迭代，删除「未在 Windows 编译」过时说法）与
dex 安全软件/MDM 拦截风险、APK 兜底保证；AppView 30+ 字段
拆分组子状态（设备/App 列表/固定守护/UI），app.rs 拆为
`src/app/{state,logic,controls,render,view_model}.rs`；
`render_right_tasks`/`render_params_popup` 先算纯数据
`Vec<Entry>` 视图模型再绘制，状态计算补单元测试（全仓
17 个测试）；dumpsys 连续 5 次识别失败日志明确提示+
建议手动重启虚拟屏；鼠标隔离语义修正为屏蔽 hover/滚动
穿透（点击/拖动控制保留不吞，hover/滚轮只给前台页面），
并评估 WM_MOUSEACTIVATE/WM_NCHITTEST 后保留 WH_MOUSE_LL
（跨进程窗口过程无法拦截、吃点击语义相反，理由见
`src/window_state.rs`）。
`cargo check --target x86_64-pc-windows-msvc --tests` 零警告。

第十一轮（记住最后关闭位置 + 标题版本号 + 终止图标 + 三子系统
补齐）：位置表独立于卡片、关闭前抓最终矩形立即保存；顶栏标题
旁状态徽标改版本号；条目取消选中打勾、加仅图标终止按钮；
图标 dex/APK 双路径、虚拟屏锁定删伪 move 命令改 move-stack、
音量会话重试约 2.5 秒。

第十二轮（配置改回 config.json + 钩子补强 + 验证标准改进）：
用户放宽单文件规矩，配置从注册表整坨 JSON 改回 exe 同目录
`config.json`（不可写回退 %APPDATA% 并日志明示，首次启动迁移
旧注册表值且保留未删，原子写防截断）；WH_MOUSE_LL 回调改
try_read 非阻塞、钩子每 60 秒主动重装防系统超时静默摘除、
重装/失败写日志，README 写明残余风险；黑盒测试补 dumpsys
多版本样本（旧 mDisplayId/TaskRecord、visibleRequested 误判、
CRLF、截断、RESUMED 前台）、图标协议噪声/截断/错版本、位置
表 upsert、配置迁移/损坏回退/不可写回退（全仓 34 个测试）。

第十三轮（学参考实现思路重写）：锁定改设备端 helper
（事件监听+反射 moveRootTaskToDisplay，display id 从 scrcpy
stdout 拿）+主屏守护，dumpsys 降兜底；编码器超 2 路切软件
编码不排队；音量改手机端 media volume，删 WASAPI；去全局
鼠标钩子改 SetWinEventHook。

第十四轮（虚拟屏启动后主程序无响应修复）：根因是启动路径在
UI 线程同步跑 adb——启动前 dumpsys 快照、tick 内 helper dex
推送+allow 推送、超限时同步 --list-encoders、monkey 同步
启动、stop 同步 wait。全部改后台线程+事件回 UI；tick 日志
排水限流 200 条/拍；加看门狗（tick >100ms 写日志，10 秒
去重）；位置采样改一 tick 一次桌面快照；删识别死分支。
未验证：真机是否还无响应，看门狗日志会给出 tick 耗时证据。

## 验证标准（诚实版）

`cargo check` 零警告只证明类型检查通过，不证明程序能在
Windows 上启动、渲染、投屏——它不做完整代码生成/链接，更不
跑真实窗口。前十一轮把零警告当质量门槛是选错了标准。当前
验证分三层：① 宿主机单元/黑盒测试（解析逻辑、协议、位置表、
配置迁移）；② GitHub Actions windows-latest 真实
`cargo build --release` 编译链接出 exe；③ 用户真机实测反馈
（投屏、跳转、图标、音量、鼠标隔离）。第③层未覆盖的都算
未验证：本轮 config.json 迁移/回退、钩子重装、hover 隔离在
真机上的实际效果，均待实测确认，不以零警告冒充已验证。
