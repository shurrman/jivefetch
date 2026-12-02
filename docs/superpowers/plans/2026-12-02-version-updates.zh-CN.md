[English](2026-12-02-version-updates.md) | [Русский](2026-12-02-version-updates.ru.md) | [简体中文](2026-12-02-version-updates.zh-CN.md)

# 版本检查与安全更新实施计划

> **面向 agentic workers：** 必须使用 superpowers:subagent-driven-development 或 superpowers:executing-plans 按任务执行；步骤使用 checkbox (`- [ ]`) 跟踪。

**目标：** 发布 JiveFetch `0.5.0`，包含启动版本检查、胶囊内更新按钮、经确认的 Homebrew 引擎升级、可选 relaunch 和公共最新版本元数据。

**架构：** 新 Rust update 模块负责 fixed-origin 网络检查、Homebrew ownership/version、受限更新进程和脱敏状态。`SchedulerRuntime` 为 probe、dispatch 和引擎变更提供原子 maintenance barrier。React 使用独立组件显示状态；GitHub Actions 先发布原生 Release，再部署 `latest.json`。

**技术栈：** Rust 1.88、Tauri 2、React 19、TypeScript 7、Vitest/Testing Library、reqwest rustls、semver、Homebrew Formula API、GitHub Actions/Pages。

**规格：** `docs/superpowers/specs/2026-12-02-version-updates-design.zh-CN.md`

## 全局约束

- Endpoint 为 `https://shurrman.github.io/jivefetch/latest.json`；只允许 HTTPS/fixed host/path、schema `1`、<=4 KiB、5 秒 timeout。
- Release URL 本地构造为 `https://github.com/shurrman/jivefetch/releases/tag/v{validated-version}`。
- Homebrew check 15 秒、upgrade 20 分钟，每个 stdout/stderr 最多 64 KiB。
- 只允许 `brew upgrade yt-dlp` 和 `brew upgrade ffmpeg`；不用 shell、`sudo` 或 UI 提供的命令数据。
- 引擎更新必须取得 maintenance lease、确认 mutation、执行 discovery/capability check，并单独确认 restart。
- UI 与变更的 Markdown contract 必须同步更新 EN/RU/简体中文。
- 未签名/未 notarize 的 `v0.5.0` 经明确批准作为 private-preview GitHub Latest，但不得宣称 production support。

## Review Focus

- queued dispatch/probe 与更新竞争时，maintenance barrier 必须阻止失败方启动。
- PATH 中更早出现非 Homebrew binary 时，不得提供自动更新。
- oversized/malformed/redirected/downgrade/foreign-host metadata 必须安全失败。
- 退出或断网时只终止 owned update tree；下次启动不得重复 mutation。
- 打开公开 Release 前确认准确的 JiveFetch 页面，不显示过时的登录警告。

---

### 任务 1：领域模型与应用版本检查

**文件：** 新建 `src-tauri/src/update.rs`；修改 `lib.rs`、`model.rs`、`error.rs`、`Cargo.toml`；在 `update.rs` 中测试。

**接口：** `UpdateComponent`、`UpdateState`、`ComponentUpdate`、`UpdateStatus`、`ReleaseMetadata`、`ReleaseSource`、`AppReleaseChecker::check(current)` 和稳定错误码。

- [ ] 先写 valid/equal/downgrade/malformed/oversized/fixed URL/foreign redirect 的 failing tests。
- [ ] 运行 focused `cargo test`，确认因缺少类型而 RED。
- [ ] 实现可 mock checker 与带固定限制的 reqwest+rustls production source。
- [ ] 运行 focused 与完整 Rust suite，确认 GREEN。
- [ ] Commit：`feat: add bounded application update checks`。

### 任务 2：Homebrew provider 与 bounded update process

**文件：** `update.rs`、`process_supervisor.rs`、`engine.rs` 和 process integration tests。

**接口：** `EngineInstallation`、`PackageUpdateProvider`、`HomebrewUpdateProvider`、`UpdateCommandRunner`、`EngineExecutor::refresh()`。

- [ ] 先写 `/opt/homebrew`、`/usr/local`、custom prefix/symlink/non-Homebrew PATH ownership、Formula API `_1` 和严格 allow-list 的 failing tests。
- [ ] 先写 noninteractive env、64 KiB cap、timeout child/grandchild termination、task control isolation 的 failing tests。
- [ ] 实现 fixed-host API、provider comparator、typed runner、sanitized classification、refresh/capability probe。
- [ ] 运行 focused/full Rust；测试不得执行真实 upgrade。
- [ ] Commit：`feat: add safe Homebrew engine updates`。

### 任务 3：Scheduler maintenance barrier 与 coordinator

**文件：** `scheduler.rs`、`update.rs`、`error.rs` 和 inline tests。

**接口：** `check_updates`、`update_engine`、`cancel_update`、原子 probe/dispatch guard。

- [ ] 先写 dispatch/probe race、active attempt rejection、重复点击、shutdown cancel、release 后 kick 的 failing tests。
- [ ] 实现 lock-order-safe state；等待进程时不得持有 barrier lock。
- [ ] 实现 acquire/provider/upgrade/refresh/health/release 全流程，并保证所有路径释放 lease。
- [ ] 运行 focused/full Rust，包括原有 recovery/process-tree tests。
- [ ] Commit：`feat: coordinate engine updates with downloads`。

### 任务 4：Tauri commands、capabilities、open 与 relaunch

**文件：** `lib.rs`、Rust/Node dependencies、capability JSON、lockfiles。

**接口：** `check_updates`、`update_engine`、`open_app_release`、`restart_application`。

- [ ] 先写只接受 `ytDlp`/`ffmpeg`、拒绝 arbitrary URL/version、固定 GitHub origin 的 failing tests。
- [ ] 增加 async typed commands、spawn_blocking、process-plugin relaunch 和最小 opener/process capabilities。
- [ ] 运行 Rust tests 与 `npm run build`，确认 GREEN。
- [ ] Commit：`feat: expose safe update commands`。

### 任务 5：版本胶囊 UI、确认、重试与 i18n

**文件：** 新建 `src/UpdatePill.tsx`/test；修改 `App.tsx`、`api.ts`、`types.ts`、`i18n.tsx`、`styles.css` 和 package files。

**接口：** 支持 checking/current/available/updating/updated/error/retry 的 accessible pill。

- [ ] 增加 Vitest/jsdom/Testing Library，先写全部状态、三语言、准确的公开 release 确认、Homebrew no-rollback、单独 restart 的 failing tests。
- [ ] 运行 `npm test -- --run`，确认 RED。
- [ ] 实现 component/API/startup check，不阻塞现有 refresh。
- [ ] 添加全部 EN/RU/简体中文字符串，并保留已准备的 browser-cookie 错误修订。
- [ ] 运行 `npm test -- --run && npm run build`，确认 GREEN。
- [ ] Commit：`feat: add localized update controls`。

### 任务 6：文档、`0.5.0`、Release notes 与 Pages

**文件：** 三语言 README/INSTALL/AGENTS/CHANGES、`MEMORY.md`、三语言 architecture/security/packaging、三份 `v0.5.0` notes、版本文件和 workflows。

- [ ] 三语言说明 system-package update 与未来 managed sidecar updater 的不同 trust path。
- [ ] 所有 package/app version 升至 `0.5.0`，更新 release-note checks。
- [ ] 添加带 unsigned/unnotarized warning 的 same-page Release notes。
- [ ] CI 运行 frontend tests；Release 顺序为 draft → matrix → non-Latest publish → 独立 least-privilege Pages deploy/verify → Latest。
- [ ] 运行 `npm run check`、Markdown links、`git diff --check`、secret scan。
- [ ] Commit：`docs: prepare the 0.5.0 update release`。

### 任务 7：最终审查、本地安装与发布

- [ ] 完整 gate：npm install/tests/check；Rust fmt/Clippy/all-target tests；diff、links、secrets。
- [ ] 使用 `npm run tauri -- build --debug --no-bundle` 构建 macOS 应用。
- [ ] 执行 fresh whole-branch review；Critical/Important 仅通过 RED→GREEN 修复并重跑 gate。
- [ ] 安装 `/Applications/JiveFetch.app`，验证 `0.5.0`、引擎和 startup checks；只有 macOS 识别为新 identity 时才需重新授权 Full Disk Access。
- [ ] Push `main`、创建/push `v0.5.0`，等待 macOS/Linux/Windows CI 与 Release。
- [ ] 验证 Latest、assets/checksums、语言 anchors，以及含实际发布时间的公共 `latest.json`。
- [ ] 若最终 release IDs/state 与 tag 前文档不同，用证据更新 `MEMORY.md`，检查后 push follow-up。

