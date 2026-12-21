# icon-helper

极小 Android dex，供 scrcpy-gpui 运行时临时推到手机、导出应用图标（系统渲染，
含自适应图标合成），用完删除。源码只有 `IconHelper.java` 一个文件
（包 `com.scrcpygpui`，类 `IconHelper`），无第三方依赖。

## 产物

| 文件 | 说明 |
|---|---|
| `IconHelper.java` | 源码 |
| `icon-helper.dex` | 编译产物，5944 字节 |
| `build.sh` | 可复现构建脚本（钉版工具链 + SHA-256 校验） |

`icon-helper.dex` SHA-256：

```
afd6dcc90abbc5cadd06c2124f00627cb18f2559fc27baa8ca99be360e676f65
```

dex 头为 `dex\n035`（`--min-api 21`），内含
`Lcom/scrcpygpui/IconHelper;` 与 `Lcom/scrcpygpui/IconHelper$Entry;` 两个类。

## 运行时用法（Rust 侧）

```sh
adb push icon-helper.dex /data/local/tmp/scrcpy-gpui-icons.dex
adb shell CLASSPATH=/data/local/tmp/scrcpy-gpui-icons.dex \
    app_process /system/bin com.scrcpygpui.IconHelper [包名 ...]
# 用完删除手机上的临时文件
adb shell rm /data/local/tmp/scrcpy-gpui-icons.dex
```

- 带包名参数：只导出这些包（去重、保序）。
- 无参数：导出全部第三方包，即
  `getInstalledApplications(GET_META_DATA)` 中 `(flags & FLAG_SYSTEM) == 0`
  的包（注意：已更新的系统应用 `FLAG_UPDATED_SYSTEM_APP` 仍带
  `FLAG_SYSTEM`，不在此列；需要时显式传包名即可）。
- 单个包失败（不存在、图标加载异常等）只跳过该包，不中断整体。
- 退出码 0 = 协议已完整写出（条数可能为 0）；1 = 致命错误
  （拿不到 Context 等），此时 stdout 无完整协议，调用方应回退。
- 日志只走 stderr，stdout 只有下面的二进制协议。

## stdout 协议

全部整数大端（Java `DataOutputStream`）：

| 字段 | 类型 | 说明 |
|---|---|---|
| magic | 4 字节 | ASCII `SGPI` |
| version | int | = 1 |
| count | int | 条数 N |
| 每条：packageName | writeUTF | 2 字节长度 + modified UTF-8（包名是 ASCII，等同普通 UTF-8） |
| 每条：pngLength | int | PNG 字节数 |
| 每条：png | byte[] | 192×192 PNG |

图标渲染：普通 drawable 直接画满 192×192；`AdaptiveIconDrawable`
（API 26+）把 background/foreground 两层按 108→72 的可见区裁剪逻辑
放大绘制（bounds 为 (-48,-48,240,240)），使可见区正好填满 192×192，
不套圆形等遮罩，输出方形图标。取图标前把 Context 密度提到
xxxhdpi（640dpi），避免系统 Context 低密度导致位图图标被低清放大。

取 Context 的方式与 scrcpy-server 类似：反射
`android.app.ActivityThread.systemMain().getSystemContext()`
（失败时回退 `currentActivityThread()`），再取 `PackageManager`；
`app_process` 的 shell 身份下这是标准做法。

## 重建

```sh
./build.sh
```

脚本会下载钉版工具链到缓存目录
（`$ICON_HELPER_TOOLCHAIN`，默认 `~/.cache/scrcpy-gpui-icon-helper`；
不用 `/tmp` 是因为解压后的 JDK 约 300MB，`/tmp` 可能是小 tmpfs），
逐个校验 SHA-256 后编译。工具链：

- Temurin JDK 17.0.21.1+2（linux x64）：
  `https://github.com/adoptium/temurin17-binaries/releases/download/jdk-17.0.21.1%2B2/OpenJDK17U-jdk_x64_linux_hotspot_17.0.21.1_2.tar.gz`
- Google R8/D8 8.5.35：
  `https://storage.googleapis.com/r8-releases/raw/8.5.35/r8.jar`
  （注：`raw/main/r8.jar` 已不存在，返回 NoSuchKey，必须用钉版路径）
- Android platform 34（取其中 `android-34/android.jar`）：
  `https://dl.google.com/android/repository/platform-34-ext7_r03.zip`

编译命令（脚本内即此）：

```sh
javac -source 8 -target 8 -bootclasspath android.jar -d classes IconHelper.java
java -cp r8.jar com.android.tools.r8.D8 --min-api 21 --lib android.jar \
    --output . classes/com/scrcpygpui/IconHelper.class \
               'classes/com/scrcpygpui/IconHelper$Entry.class'
# 产出 classes.dex，重命名为 icon-helper.dex
```

`-bootclasspath android.jar` 而非 `-cp`，保证引用的 API 都在 Android 上
存在、不会混入宿主 JDK 的类。`getInstalledApplications(int)` 在新 SDK
里是 deprecated，会有一条编译 note，属预期（该重载全版本可用）。


## 仓库提交形式

GitHub snapshot 推送只支持 UTF-8 文本，二进制 `icon-helper.dex`
无法直接提交；仓库里提交的是 `icon-helper.dex.b64`（base64 文本），
exe 构建时 `include_str!` 内嵌、运行时内存解码。`build.sh` 重建后
请同步刷新 b64：`base64 -w 76 icon-helper.dex > icon-helper.dex.b64`。
