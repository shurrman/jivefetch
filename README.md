[English](README.md) | [Русский](README.ru.md) | [简体中文](README.zh-CN.md)

# JiveFetch

![JiveFetch download queue](docs/assets/jivefetch-hero.png)

JiveFetch is a local-first desktop application for managing lawful media downloads.
It runs on macOS, Windows, and Linux and uses locally installed `yt-dlp`, FFmpeg, and
Deno for current YouTube support.

## What you get

- Persistent queue with concurrent downloads and a global speed limit.
- Truthful overall progress across video, audio, and merging, with the current stage,
  speed, ETA, downloaded size, and total size. Resume keeps the last confirmed progress
  visible while the downloader reconnects to its partial file.
- Selection from the video formats actually available at the source; maximum quality
  is the default.
- Start, Pause, Stop, Retry, Remove, Copy URL, and open a verified completed file in
  its default application.
- When removing a queue item, choose whether its verified final file and
  JiveFetch-managed partial files should also be deleted from disk.
- Optional authentication with cookies from a selected browser.
- Startup checks for JiveFetch, `yt-dlp`, and FFmpeg updates. Homebrew-managed engines
  can be upgraded after confirmation; other installations receive manual guidance.
- Configurable download folder and system, light, or dark theme.
- English, Russian, and Simplified Chinese interface; English is the first-run default.

## How to get it

Install `yt-dlp`, FFmpeg, and Deno, then download JiveFetch for your platform:

- macOS: Apple Silicon (`arm64`) DMG.
- Windows: 64-bit (`x64`) EXE or MSI.
- Linux: 64-bit (`x86_64`/`amd64`) AppImage or DEB.

- [Installation guide for macOS, Windows, and Linux](INSTALL.md)
- [Releases and downloads](https://github.com/shurrman/jivefetch/releases)
- [Additional steps for the current unsigned macOS build](docs/macos-installation.md)
