# Scrcpy GPUI Manager

Rust + GPUI + scrcpy/adb 的 Windows 10/11 x64 单文件 exe：多设备管理、
已安装 App 获取与启动、多个 `new-display` 虚拟屏、无边框弹出、
窗口位置记忆、WASAPI 全局音量锁定。无黑框（`windows_subsystem = "windows"`），
scrcpy/adb/DLL 内嵌 exe，首次运行静默解压到
`%LOCALAPPDATA%\ScrcpyGpuiManager\runtime\`。

> UI 规格说明：任务描述的 `ui-prototype.html` 不在上传包中，包内是
> React 版原型 `App.tsx`（1259 行）+ `index.css`（100 行），已原样存档在
> `docs/ui-prototype/`，仅作规格，不嵌入 exe、不在运行时打开。正式 UI
> 全部用 GPUI 原生绘制还原，不用 WebView/Tauri/egui。

## 1. 布局还原对照表

完整对照（配色 hex、尺寸密度、交互）见 [docs/LAYOUT.md](docs/LAYOUT.md)。摘要：

| App.tsx 区域 | GPUI 组件 / 文件 |
|---|---|
| 顶栏：logo、标题、N个App运行中徽标、全局音量+锁定（可拖动滑杆）、恢复会话、纯文本、全部停止 | `src/app.rs::render_header`，分段式滑杆 `slider()` |
| 左栏 232px：USB/WiFi 页签、设备卡、刷新、WiFi 连接/无线调试、指定设备盒 | `render_left` / `render_usb_tab` / `render_wifi_tab` |
| 中间：已安装的App（搜索、状态图例、放大条目卡片） | `render_apps` / `render_app_cell`，单击选中/双击新虚拟屏启动，每条目带状态徽标与动作行 |
| 底部：仅日志，向上折叠展开高度=窗口 1/3 + 状态栏（投屏窗口/编码器/音量统计） | `render_footer`，日志行点击复制；纯文本保存窗口 `TextSaveView` |
| 无边框弹出窗口（原型模拟层） | 真实 scrcpy `--window-borderless` 原生窗口；位置/置顶由 `src/window_state.rs` Win32 跟踪 |
| 配色/字体/圆角 | index.css 变量 → app.rs 顶部常量（bg #14161a、panel #1e2127、accent #4f9cf9 等） |

GPUI 无原生 range/text input：滑杆用 20 段定位 + 按住拖动跨段更新（滑块按值定位）、文本框自绘并处理键盘输入，尺寸配色按原型。

## 2. 方案简述与完整项目

- **GPUI 还原布局**：单个 `AppView` Entity，`div` flex 两栏（232 / flex-1），各栏独立滚动；状态集中在 AppView，后台线程
  （adb/scrcpy 命令、图标提取）经 mpsc 回报，500ms tick 刷新进程状态、
  窗口矩形与锁定音量。GPUI 锁定 Zed 仓库 git rev
  `ea378e1a69fad0984c8507b5dfa1f3e126348d6c`（2026-12-20 以
  `git ls-remote` 核实为当时 HEAD），入口用新版
  `gpui_platform::application()`（旧 `Application::new()` 已被上游移除）。
- **单文件内嵌**：`build.rs` 把 `assets/` 全部文件以 `include_bytes!`
  生成静态表，首次运行解压到 `%LOCALAPPDATA%\ScrcpyGpuiManager\runtime\`
  （文件大小变化时重新解压，覆盖升级）。assets 为空时构建仍成功，
  启动日志明确报错并回退到 exe 同目录/PATH 的 scrcpy/adb，不伪造二进制。
- **App 图标**：包名 `pm list packages -3`；应用名
  `scrcpy --list-apps`（≥3.0，真实本地化名称）；图标 `pm path` →
  `adb pull` APK → 解 zip 提取最大 `ic_launcher` 位图，缓存到
  `%LOCALAPPDATA%\ScrcpyGpuiManager\icons\<serial>\`，命中缓存不重拉；
  自适应图标（纯 XML）无位图时保留原型首字母彩色占位。
- **无边框**：虚拟屏与主屏幕镜像都带 `--window-borderless`（去掉
  Windows 标题栏，`params.borderless` 在 config.json 可改）。无标题栏
  操作：移动 Alt+左键拖动（scrcpy 原生）、缩放拖边缘、全屏 Alt+f、
  关闭 Alt+Shift+q 或条目「终止」/顶栏「全部停止」。
- **音量锁定**：WASAPI 按 PID 匹配音频会话
  （`IAudioSessionManager2` → `IAudioSessionControl2::GetProcessId` →
  `ISimpleAudioVolume::SetMasterVolume`，与系统音量合成器同一机制）。
  锁定开：全部已运行/新启动/重启窗口强制同步全局音量，tick 周期
  重试（会话在出声后才出现）；滑杆小圆点可按住拖动，拖动实时
  更新并异步应用。
- **单实例**：Named Mutex `Local\ScrcpyGpuiManager.SingleInstance`，
  重复启动按标题找已有窗口恢复并置前，然后退出。
- **配置**：`config.json` 优先 exe 同目录，无写权限回退
  `%APPDATA%\ScrcpyGpuiManager\`；保存指定设备、参数、窗口卡片与位置、
  主窗口 bounds、音量与锁定。一键恢复只重建卡片与参数，不自动投屏。
- **子进程**：`CREATE_NO_WINDOW` 隐藏启动，stdout/stderr 逐行进日志，
  tick 回收已退出进程并同步卡片状态；退出杀全部 scrcpy 并
  `adb kill-server`。错误中文提示 + 原始日志（点击日志行复制）。

### 文件清单

```
Cargo.toml                  依赖与 release profile（opt3/lto/codegen1/strip/abort）
build.rs                    assets/ 内嵌生成
src/main.rs                 入口：单实例、运行时解压、GPUI 窗口、退出清理
src/app.rs                  全部 GPUI UI 与状态机（对照原型布局）
src/config.rs               config.json 类型与路径策略
src/device.rs               adb 设备/WiFi/无线调试、中文错误解释
src/apps.rs                 用户 App 列表、名称、图标提取与缓存
src/scrcpy.rs               运行时解压、参数拼装、子进程管理、版本判断
src/window_state.rs         Win32 EnumWindows/GetWindowRect/置顶/置前
src/volume.rs               WASAPI 按 PID 会话音量（批量枚举，工作线程合并）
src/display_pin.rs          虚拟屏固定守护（禁止 App 跳回主屏）+ 运行中 App 检测
src/single_instance.rs      Named Mutex 单实例
docs/LAYOUT.md              布局还原对照表（配色/尺寸/交互）
docs/ui-prototype/App.tsx   原型存档（规格，不进 exe）
docs/ui-prototype/index.css 原型存档（规格，不进 exe）
assets/                     官方 scrcpy/adb 二进制（见 assets/README.md）
scripts/fetch-assets.ps1    官方下载 + SHA256 校验 + 放入 assets/
.github/workflows/build.yml GitHub Actions 构建并上传单文件 exe
```

### GitHub Actions

`.github/workflows/build.yml`：windows-latest → 安装 stable Rust MSVC →
rust-cache 缓存 → `scripts/fetch-assets.ps1` 下载官方 scrcpy 并校验
SHA256（二进制不提交 git，`.gitignore` 已排除）→
`cargo build --release --target x86_64-pc-windows-msvc` →
上传 `scrcpy-gpui.exe` artifact。本地构建同理：先跑
`pwsh scripts/fetch-assets.ps1`（或直接用仓库里已放好的 assets/），
再 `cargo build --release`。首次构建成功后建议提交 `Cargo.lock`
并在 workflow 加 `--locked`。

### 内嵌二进制来源

官方 Genymobile/scrcpy **v5.1** win64 包，2026-12-20 下载，
zip SHA256 `c605b06a5875f54dcceecc499dcee0eca0e3102ecfacf738660c12dbcbdc78d4`，
与官方 `SHA256SUMS.txt` 一致。详见 [assets/README.md](assets/README.md)。

## 3. 使用说明

### USB

1. 手机开启开发者选项与 USB 调试，USB 连接电脑，手机上点「允许」。
2. 左栏 USB 页签点「刷新设备列表」，单击设备设为**指定设备**
   （未授权设备会显示琥珀提示）。后续所有命令都带 `-s <serial>`。
3. App 条目点「主屏幕」：先启动主屏幕镜像窗口（无边框），再把
   App 打开到手机主屏（`am start --display 0`）。

### WiFi

- 已知 IP：WiFi 页签填 `IP:5555` 点「连接」；「断开」执行
  `adb disconnect`。
- 一键无线调试：先 USB 连接已授权设备，点「一键开启无线调试」，
  程序执行 `adb -s <serial> tcpip 5555`，自动读取手机 wlan0 IP 并
  `adb connect`，之后可拔线。连接成功自动设为指定设备。

### 获取 App 并在虚拟屏启动

1. 指定设备后点「获取该设备用户 App」（`pm list packages -3` +
   名称/图标，图标本地缓存）。
2. 搜索过滤，单击选中（双击新虚拟屏启动）。每条目显示状态徽标
   （未运行/主屏运行中/虚拟屏运行中·display N/排队等待编码器/运行中·后台）
   与动作行：虚拟屏、主屏幕、重启、终止（终止=`am force-stop`
   并停止其投屏窗口释放编码器；重启复用原窗口锁定参数或原屏重拉）。
3. 点「▶ 虚拟屏」：新建虚拟屏幕启动 App，以默认参数（默认竖屏
   `--new-display=1080x1920/320`，弹出窗口高度 = Windows 屏幕高度、
   宽度按竖屏比例 + `--window-borderless`
   + `--start-app=+<package>`）弹出无边框窗口。可同时多个虚拟屏，
   每屏独立进程；条目「终止」停止其投屏窗口并释放编码器。
4. 默认参数没有设置 UI：改 `config.json` 的 `params`（分辨率/DPI/
   帧率/码率/编码/音频/无边框等），重启生效；代码内固定默认竖屏
   1080x1920/320、窗口高=屏幕高。
5. 顶部全局音量（可拖动）+ 锁定控制全部窗口；「恢复会话」在顶栏；
   底部仅日志，向上展开为窗口高度 1/3，点击任意日志行复制。
   「📝 纯文本」（顶栏）或日志区「纯文本保存」弹出纯文本窗口：
   预填当前日志、可编辑，「保存」写
   `scrcpy-gpui-text-<HHMMSS>.txt` 到 config.json 同目录。

### 编码器占用锁定（保底两路视频播放）

手机硬件 MediaCodec 编码器并发路数有限，多块 new-display 虚拟屏同时放
视频 App 会互相抢占，导致播放卡死/黑屏。本程序按设备维护编码器占用锁：

- **保底策略（默认）**：每台设备编码器并发上限 `encoder_limit = 2`，
  即两路虚拟屏各放一个视频 App 为保底配置，两路以内保证各自正常播放。
- **第 3 路起排队**：超过上限的新窗口不直接启动、也不抢占已运行窗口，
  而是进入排队状态（卡片显示「排队等待 x/2」，日志有中文提示）；
  任一窗口停止/退出释放空位后，排队窗口按先来后到自动启动。
- **运行实例参数锁定**：已运行窗口的 codec / 码率 / 帧率 / 分辨率锁定不变；
  新窗口启动、指定已有虚拟屏启动 App，都不会重启或改参已运行实例
  （指定已有屏若目标正在运行会明确拒绝并提示改用新建虚拟屏）。
  卡片自带「重启」只复用自己原编码器槽位和原参数。
- **两路保底参数组合**：第二路在同一设备启动时，只对新卡自动降参——
  帧面积上限 `1920 × encoder_max_height`（默认 1080，即竖屏
  1080x1920 与横屏 1920x1080 都不降，超面积才等比缩放）、
  码率上限 `encoder_bitrate_cap_mbps = 8`、帧率上限 60——
  避免两路合计撞手机编解码上限；已运行的第一路不受影响，日志会写明降了什么。
- **卡片显示占用状态**：每张窗口卡片显示「编码器占用：占用中 x/2 · 参数已锁定 /
  排队等待 x/2 / 未占用 x/2」。
- 上述三个数值都可在 `config.json` 里改（`encoder_limit`、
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
  git rev，但**未在 Windows 上实际编译验证**（开发环境为 Linux，
  无 Windows 工具链）。首次在 Windows/CI 构建若报 GPUI API 错误，
  优先核对 `src/app.rs`/`src/main.rs` 与该 rev 的 examples，
  或把 rev 换成你验证过的提交（gpui 与 gpui_platform 必须同 rev）。
- **图标**：自适应图标（XML 前景/背景）、split APK 资源、加固包可能
  提取不到位图，显示首字母占位；首次获取图标需逐个 pull APK，
  App 多时较慢（后台进行，不阻塞 UI，之后走缓存）。
- **音量**：WASAPI 会话在 scrcpy 实际出声后才出现，锁定同步靠
  tick 重试，刚启动的几秒内可能短暂不同步；`--no-audio` 的窗口
  无会话可调。
- **窗口跟踪**：按 PID 匹配 scrcpy 窗口（同 PID 多窗口取最大者），
  标题仅作回退；最小化窗口的矩形可能不准，恢复位置以最后一次
  正常矩形为准。
- **悬浮工具条**：参数开关保留，但未实现 Win32 叠加工具条窗口；
  无边框窗口的置顶/最小化/关闭用卡片按钮与 scrcpy 快捷键完成。
- **文本输入**：自绘输入框支持基本输入/退格，不支持 IME 组词与
  文本选择；中文窗口标题建议在 config.json 中预置或用英文。
- **恢复会话**：按规格不自动投屏，只恢复卡片/参数/位置。

### 虚拟屏固定：禁止 App 跳回主屏幕

App 在 new-display 里跳回主屏，常见原因是复用了主屏上已有的任务、
App 自行以无 launch-display 方式重拉起、输入法/权限弹窗默认落到
display 0。Android 没有给 shell「把任务锁死在某块屏」的 API，本程序
把 shell 权限下能用的手段叠满（`src/display_pin.rs`）：

1. **出生即固定**：虚拟屏启动 App 用 `--start-app=+<package>`
   （先 force-stop 再启动），杜绝复用主屏旧任务；加
   `--display-ime-policy=local` 让输入法留在虚拟屏；不加
   `--no-vd-destroy-content`，关闭虚拟屏时其 App 被销毁而不是
   被系统搬回主屏。
2. **识别虚拟屏 id**：启动前快照 `dumpsys activity displays`，
   启动后差分出新建的 display id 并绑定到该窗口卡片，日志会报
   「已固定 … 到虚拟屏 display N」。
3. **守护拉回**：每约 2 秒后台轮询 `dumpsys activity activities`
   解析该 App 任务实际所在 display；一旦发现跳到主屏（display 0）
   或其他屏，立即按强到弱拉回：`cmd activity move-task-to-display`
   / `am task move-to-display`（ROM 支持时）→
   `am start --display <id> -n <launcher 组件>`（组件由
   `cmd package resolve-activity` 解析，shell 下始终可用）→
   `monkey --display`。拉回动作与结果都写日志。
4. **局限（实话）**：这是应用层守护，不是系统硬锁。App 若显式以
   NEW_TASK 且不带 launch display 拉起新 Activity，或 ROM 在焦点
   变化时搬任务，可能在主屏闪现一个守护周期（约 2 秒）后被拉回；
   真正的硬锁需要系统/Root 级常驻组件，shell 权限做不到。

其他改进：App 条目放大（56px 图标/15px 名称/动作行），状态由
`ps -A` + `dumpsys activity activities` 后台约 3 秒刷新判定所在屏；
App 区域无内部滚动、高度随内容完整展开全部 App（中间列整体滚动）；默认参数
竖屏 1080x1920 / DPI 320、弹出窗口高度 = 屏幕高度（旧横屏默认
1920x1080/240 的存量配置会自动迁移，自定义参数不动）；全局音量
改走后台工作线程合并 + 单次 WASAPI 枚举，滑杆不再卡 UI；图标
Cover 裁剪居中、按钮/徽标不收缩不换行、长文本省略号截断不穿透
容器；旧布局残留的死代码（启动方式/折叠字段、单窗口音量函数等）已删除，
`cargo check` 零警告。

第四轮（用户 v3 HTML）：底部只保留日志（删「投屏窗口」「会话」标签，
统计并入状态栏、恢复会话移顶栏）；删除全部默认参数设置 UI 与对应
死代码（参数改 config.json）；App 条目等间距网格、运行中的排前面；
「虚拟屏」=新建虚拟屏启动、「主屏幕」=先启动无边框主镜像再打开
App；音量滑杆小圆点按值定位且可拖动；新增纯文本保存窗口。
`cargo check --target x86_64-pc-windows-msvc --tests` 零警告。
