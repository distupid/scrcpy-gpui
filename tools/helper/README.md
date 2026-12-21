# helper dex（图标 / 虚拟屏锁定 / 主屏守护）

自写 Java helper，一个 dex 三个模式，经 `adb exec-out` 原始通道
推到手机 `/data/local/tmp/scrcpy-gpui-helper.dex`，`app_process`
以 shell 身份运行（与 scrcpy-server 同一机制）：

- `icons [pkg ...]`：PackageManager 导出系统渲染图标（192×192
  PNG，stdout 二进制协议 SGPI v1），一次性运行。
- `lock <package> <displayId>`：常驻。事件监听
  （registerTaskStackListener）+ 反射
  IActivityTaskManager.getAllRootTaskInfos/moveRootTaskToDisplay，
  把该包跳出虚拟屏的根任务立即挪回。stdin EOF 退出；
  display 消失连续 3 次检测后退出。
- `guard <allowFile>`：常驻主屏守护。allowFile 为正在投屏的
  包名列表（逗号分隔，按 mtime 热加载）。主屏出现非投屏 App：
  投屏 App 拉起的界面（launchedFromPackage 推断）整任务挪进
  对应虚拟屏，其余关任务（第三方再 force-stop）；通话/权限/
  安装器等白名单永不关闭。

构建：`bash build.sh`（钉版 Temurin JDK 17 + R8/D8 8.5.35 +
android-34，SHA256 校验；TaskStackListener 为隐藏 API，用
stubs/ 编译期桩，运行时由设备 framework 提供，不打包进 dex）。
产物 helper.dex 以 base64 文本提交（helper.dex.b64）并内嵌 exe，
CI 无需 Android SDK。改源码后必须重跑 build.sh 并更新 .b64。
