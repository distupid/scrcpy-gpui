# UI 布局还原对照表

规格来源：上传包内 `App.tsx`（1259 行）+ `index.css`（100 行），已存档为
`docs/ui-prototype/App.tsx` / `docs/ui-prototype/index.css`，仅作规格，不嵌入 exe、不在运行时打开。
正式 UI 全部用 GPUI 原生 `div` flex 布局绘制（`src/app.rs`），无 WebView/Tauri/egui。

## 配色（index.css CSS 变量 → app.rs 常量）

| 原型变量 | Hex | 用途 |
|---|---|---|
| --bg | #14161a | 主背景 |
| --titlebar | #1b1e24 | 顶栏/底栏 |
| --panel | #1e2127 | 左右栏、卡片 |
| --panel-2 | #23272f | 按钮、hover |
| --panel-3 | #191c21 | 内嵌块、未选中项 |
| --inset | #15181d | 输入框、命令预览、页签底 |
| --border | #30363f | 主边框 |
| --border-soft | #282d36 | 次边框 |
| --text | #e6e9ee | 主文字 |
| --muted | #9aa3b0 | 次文字 |
| --faint | #6e7785 | 弱文字/mono 注释 |
| --accent | #4f9cf9 | 强调/选中边框 |
| --accent-dim | #1d3552 | 选中底色 |
| --green | #3fb97c | 运行/已连接点 |
| --amber | #e0a63c | 未授权/警告 |
| --red | #e05d5d | 错误/停止 |
| primary 按钮 | #2563b8 / 边框 #2f74d1 | 主操作 |
| danger 按钮 | #3a2326 / 边框 #5c3138 / 字 #f0a3a3 | 停止/断开 |
| 无边框紫 | #c4b5fd / 底 #1d1a2b / 边 #3a3358 | 无边框徽标与参数块 |
| 日志区底 | #101216；cmd #a9c6ea / ok #8fd6ae / warn #e8c98a / err #f0a3a3 | 底部日志 |

字体：Segoe UI / Microsoft YaHei UI，正文 13px；mono 用 Consolas。
圆角：按钮/输入 4px，卡片 6px，徽标全圆，App 图标圆角 ≈ 边长×0.24。

## 区域对照

| 原型区域 | 尺寸/密度 | GPUI 实现（app.rs） |
|---|---|---|
| 顶栏 header | px-3 py-2，28px 蓝色 logo 块，13.5px 粗标题 + 10px mono 副标题，单实例绿点徽标 | `render_header`：flex row，logo 块、标题、单实例徽标、分隔线 |
| 全局音量组 | 边框盒 px-2.5 py-1，滑杆 96–128px，数字 mono 13px，锁定按钮；锁定态 accent 边框+辉光 | 分段式滑杆（20 段点击定位，视觉同轨+填充），锁定按钮切换 |
| 顶栏右侧 | 一键恢复上次会话 / 全部停止(danger) / 窗口按钮占位 | 同名按钮；窗口按钮由系统标题栏提供，不再自绘 |
| 三栏主体 | grid 232px / 1fr / 284px | flex row：左栏 w=232，中间 flex_1，右栏 w=284，各自 overflow_y_scroll |
| 左栏：设备与连接 | SectionTitle 12px muted；USB/WiFi 页签 inset 底 p-3px | `render_left`：页签、设备卡（绿/琥珀点、指定设备徽标、mono 序列号、状态行）、刷新按钮、mono 命令注释 |
| 左栏 WiFi | IP:端口输入、连接/断开+填入上次、 一键无线调试、状态盒、命令注释 | 同布局，输入为自绘文本框 |
| 左栏指定设备盒 | accent 边框/底，设备名、serial·USB/WiFi、获取用户 App 主按钮、mono 命令 | 同 |
| 左栏当前会话盒 | 运行窗口/弹出窗口/音量 mono 统计 + 无预览说明 | 同（弹出窗口数=运行中虚拟屏数） |
| 中间上：用户 App | 14px 标题+设备名·个数+获取/折叠按钮；搜索框 max 280px；启动方式三段单选+指定虚拟屏下拉；网格 2/3/4 列 gap 6px max-h 216 滚动；条目 34px 图标+名 12.5px+包名 mono 10px，选中 accent 边框+勾；底部已选信息+主启动按钮 | `render_apps`：搜索自绘输入、启动方式分段、指定虚拟屏用循环选择按钮（GPUI 无原生 select）、网格 flex_wrap 每项约 1/4 宽、单击选中/双击启动（click_count==2） |
| 中间下：窗口管理 | 14px 标题+计数+新建虚拟屏(默认/自定义)；卡片 panel 底圆角 6：44px 图标、13.5px 标题、运行/无边框/置顶徽标、PID mono 右对齐、包名·设备·--new-display 行、4 列 mono 参数格、inset 命令行、窗口音量滑杆+锁定徽标、底部操作行（弹出/置顶/停止或启动/重启/复制参数新建/删除右对齐） | `render_cards` 逐项还原；无实时预览，只图标+状态 |
| 右栏参数 | SectionTitle+预设 1080p/720p/2K 小按钮；紫色弹出窗口块（无边框/悬浮工具条/记住位置三个 Toggle 34×18）；分辨率宽×高数字输入；DPI/帧率/码率三列下拉；视频编码三段；音频开关+编码下拉；窗口标题输入；五项 Toggle 块（保持唤醒/息屏/全屏/置顶/只看不控，带 mono 参数名）；命令预览 inset mono 10.5px；整宽主按钮“用此参数启动” | `render_params`：下拉用循环切换按钮（点击轮换选项，值与原型一致），Toggle 自绘 34×18，命令预览实时拼装 |
| 底部日志 | 矮日志区 max-h 96，#101216 底，mono 11.5px，[时间]+等级图标+彩色文本；状态栏 12px：连接点+状态文字、运行数、全局音量、版本 mono、清空/日志折叠按钮 | `render_footer`：日志滚动区+状态栏；日志可复制（点击日志行复制到剪贴板） |
| 无边框弹出窗口（原型模拟层） | 悬浮工具条：图标+标题+包名+置顶/最小化/关闭，hover 显示 | 真实程序中这是 scrcpy 的 `--window-borderless` 原生窗口，不由 GPUI 绘制；拖动 Alt+左键拖动（scrcpy 原生）、缩放拖边缘、置顶/关闭走卡片按钮与 Win32，见 README |

## 交互对照

- 单击 App 选中高亮、双击按当前启动方式启动；底部主按钮同启动。
- 音量锁定：全局滑杆同步全部卡片，卡片滑杆禁用并显示“已锁定·跟随全局”。
- 全部停止保存会话快照；一键恢复按快照/配置重建卡片（正式版不自动投屏，见 README 差异说明）。
- 日志保留最近 121 条，等级配色与原型一致。
- 差异（平台限制）：GPUI 无原生 select/range/text input，分别用循环按钮/分段滑杆/自绘文本框实现，尺寸配色按原型；窗口控制按钮用系统标题栏。
