# assets/ — embedded scrcpy/adb runtime

`build.rs` embeds every file in this directory (except this README) into
the exe; on first run they are extracted to
`%LOCALAPPDATA%\ScrcpyGpuiManager\runtime\`.

## Current contents (official binaries, downloaded 2026-12-20)

- Source: https://github.com/Genymobile/scrcpy/releases/tag/v5.1
- Package: `scrcpy-win64-v5.1.zip`
- SHA256 (matches the release's official `SHA256SUMS.txt`):
  `c605b06a5875f54dcceecc499dcee0eca0e3102ecfacf738660c12dbcbdc78d4`
- Files kept: `scrcpy.exe`, `adb.exe`, `scrcpy-server`, `SDL3.dll`,
  `avcodec-63.dll`, `avformat-63.dll`, `avutil-61.dll`,
  `swresample-7.dll`, `libusb-1.0.dll`, `AdbWinApi.dll`,
  `AdbWinUsbApi.dll`, `LICENSE.txt` (Apache-2.0).

## Updating / rebuilding without committed binaries

The GitHub Actions workflow downloads the same official package and
verifies its SHA256 before building, so the binaries do not need to be
committed to git (they are in `.gitignore`). Locally, run:

```powershell
pwsh scripts/fetch-assets.ps1
```

That script downloads from the official Genymobile/scrcpy release only,
verifies SHA256 against the pinned value, and extracts the files above
into `assets/`. If `assets/` is empty, the build still succeeds but the
app reports at startup that no runtime was embedded and falls back to
scrcpy/adb next to the exe or on PATH.
