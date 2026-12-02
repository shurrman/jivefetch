[English](README.md) | [Русский](README.ru.md) | [简体中文](README.zh-CN.md)

# JiveFetch

![JiveFetch 下载队列](docs/assets/jivefetch-hero.png)

JiveFetch 是一款本地优先的桌面应用，用于管理合法的媒体下载。它可在 macOS、Windows
与 Linux 上运行，并使用系统中已安装的 `yt-dlp`、FFmpeg 和 Deno，以支持当前 YouTube。

## 你将获得

- 持久队列、并发下载与全局速度限制。
- 覆盖视频、音频与合并阶段的真实总进度，并显示当前阶段、速度、ETA、已下载大小与总大小。
  继续任务时，在下载器重新连接 partial 文件期间仍显示最后确认的进度。
- 从来源实际提供的视频格式中选择；默认使用最高质量。
- 启动、暂停、停止、重试、移除、复制 URL，以及使用系统默认应用打开已验证完成文件。
- 从队列移除任务时，可选择是否同时删除其已验证最终文件与 JiveFetch 管理的 partial 文件。
- 可选使用所选浏览器的 Cookie 进行认证。
- 启动时检查 JiveFetch、`yt-dlp` 与 FFmpeg 更新。由 Homebrew 管理的引擎可在确认后升级；
  其他安装方式会显示手动更新说明。
- 可配置下载目录，以及跟随系统、浅色或深色主题。
- 英语、俄语与简体中文界面；首次启动默认使用英语。

## 如何使用

请先安装 `yt-dlp`、FFmpeg 与 Deno，然后下载适用于你的平台的 JiveFetch：

- macOS：Apple Silicon（`arm64`）DMG。
- Windows：64 位（`x64`）EXE 或 MSI。
- Linux：64 位（`x86_64`/`amd64`）AppImage 或 DEB。

- [macOS、Windows 与 Linux 安装指南](INSTALL.zh-CN.md)
- [版本与下载文件](https://github.com/shurrman/jivefetch/releases)
- [当前未签名 macOS 构建的额外步骤](docs/macos-installation.zh-CN.md)
