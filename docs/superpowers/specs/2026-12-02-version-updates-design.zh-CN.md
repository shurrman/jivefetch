[English](2026-12-02-version-updates-design.md) | [Русский](2026-12-02-version-updates-design.ru.md) | [简体中文](2026-12-02-version-updates-design.zh-CN.md)

# 版本检查与安全更新设计

## 目的

JiveFetch 启动后应检查应用、`yt-dlp` 和 FFmpeg 的已安装版本。如果存在较新版本，
标题栏中对应的版本胶囊内显示紧凑的绿色 **更新** 按钮。更新必须明确、安全且易于理解，
不得嵌入访问令牌，也不得在用户不知情的情况下修改系统。

该功能计划用于 JiveFetch `0.5.0`。已经准备好的浏览器 Cookie 错误说明本地化修订也将
包含在同一版本中。

## 目标

- 启动后异步执行版本检查，不阻塞应用。
- 检查期间继续显示当前已安装版本。
- 只有确认存在更高版本时才显示 **更新**。
- JiveFetch 更新打开准确的公开 GitHub Release 页面。
- 仅在可靠识别安装提供方时，支持经用户确认的引擎自动更新。
- 更新后重新检查引擎的实际版本。
- 引擎更新成功后询问是否重启，并仅在确认后自动重新启动应用。
- 自动更新不可用时提供本地化且可执行的说明。

## 非目标

- `0.5.0` 不会由 JiveFetch 自动替换已安装的应用包。
- 应用不会包含 GitHub 令牌，也不会直接调用 Releases API。
- 本版本不引入签名的托管 sidecar、引擎 CDN、特权安装程序、`sudo` 或包管理器回滚。
- 不猜测或修改未知的安装方式。

## 选定方案

采用可识别提供方的混合更新器：

1. 公共 GitHub Pages 文档只公布当前 JiveFetch 版本。
2. 应用验证版本值，并使用编译时固定的 GitHub 仓库地址构造 Release URL。
3. 引擎版本通过识别出的本地提供方检查。
4. `0.5.0` 在 macOS 上为 Homebrew 管理的 `yt-dlp` 和 FFmpeg 实现自动检查与升级。
   架构也可兼容 Linux Homebrew，但 Linux 验收不依赖此功能。
5. Windows、Linux、独立二进制和未知提供方使用准确的本地化说明，不进行不安全的自动修改。

这样可为当前 macOS 安装提供真实的一键更新，同时为所有支持平台保留安全后备路径。

## 用户体验

每个版本胶囊都有紧凑状态：

- `checking`：继续显示已安装版本，不显示阻塞层；
- `current`：不显示按钮；
- `available`：胶囊内显示绿色 **更新** 按钮；
- `updating`：按钮禁用并显示本地化进度文字；
- `updated`：显示重新检测到的新版本；
- `unavailable` 或 `error`：应用继续正常工作，可通过控件的无障碍标题查看简短本地化说明。

选择 JiveFetch 更新会在系统浏览器中打开准确的 Release 页面。由于安装在应用外完成，
JiveFetch 此时不会声称更新成功，也不会请求重启。

更新引擎前会显示确认信息，包括引擎、当前版本、目标版本和提供方。命令成功后，
JiveFetch 重新发现二进制并验证版本，然后询问是否重启。确认后执行受控 relaunch；拒绝后，
新引擎将在下次启动时使用。

当任何任务处于启动、下载、后处理、暂停中或停止中时，禁止更新引擎。界面要求用户等待，
或暂停/停止相关任务，避免替换正在使用的二进制。

## 后端架构

Rust 继续作为唯一事实来源。前端只接收清理后的更新状态并调用类型化 Tauri 命令，
不会构造包管理器命令。

- `AppReleaseChecker` 在有限超时内获取和验证公共元数据、比较版本并生成固定 Release URL；
- `UpdateProvider` 判断引擎是否由支持的提供方管理，并报告最新可用版本；
- `HomebrewUpdateProvider` 使用类型化 `brew` 参数数组进行发现、检查和经确认的升级；
- `UpdateCoordinator` 检查活动任务、串行化更新、刷新引擎发现并返回与语言无关的错误码；
- scheduler 提供原子 maintenance lease：阻止新的 probe 和 dispatch，等待所有归属进程树消失，
  并在重新发现或失败后释放屏障；
- React 通过现有 EN/RU/简体中文 i18n 字典映射状态和错误码。

同一时间只允许一个更新操作。Probe 或排队任务不能在空闲检查与包管理器启动之间跨越
maintenance barrier。检查和变更均限制输出大小和运行时间。原始进程输出、
二进制路径、媒体 URL、浏览器配置路径、Cookie 和授权数据不会返回 UI 或写入结构化日志。

## 公共 Release 元数据

GitHub Pages 发布：
`https://shurrman.github.io/jivefetch/latest.json`

内容仅包括：

```json
{
  "schemaVersion": 1,
  "version": "0.5.0",
  "publishedAt": "2026-12-02T00:00:00Z"
}
```

应用只接受 HTTPS、固定 host/path、schema `1`、最大 4 KiB 响应、5 秒总 HTTP timeout，
以及高于当前版本的有效 semantic version。
响应中的 URL 或命令会被忽略。Release 页面始终构造为
`https://github.com/shurrman/jivefetch/releases/tag/v{已验证版本}`。

Release workflow 仅在全部原生构建成功并发布 GitHub Release 后部署 `latest.json`。元数据部署
失败不会使已构建产物失效，但在验证公共文档前，不会宣布该版本可被自动发现。如果仓库套餐
不能发布公共 Pages 站点，则暂停发布，直到明确批准其他公共元数据端点；绝不把私有令牌放入应用。

由于仓库是公开的，确认框会说明准确的 Release 页面，不再显示过时的登录或 `404` 警告。

## Homebrew 行为

只有当发现的 `yt-dlp` 或 FFmpeg canonical path 位于 `brew --prefix <formula>` 返回的
canonical prefix 内时（包括 Cellar/`opt` symlink 解析），才认定 Homebrew 是其提供方。
测试覆盖 `/opt/homebrew`、`/usr/local`、自定义 prefix 和 PATH 中更靠前的非 Homebrew binary。
仅找到 `brew` 并不足以证明归属。

最新 formula 版本来自固定 HTTPS Homebrew Formula API；启动检查不会运行 `brew update` 或修改 taps。
包含 `_1` 等 revision 的包版本使用 provider-native 比较，semver 只用于 JiveFetch。经确认的
`brew upgrade` 可能执行 Homebrew 正常的 metadata refresh，确认框会明确说明。变更命令仅允许固定列表：

- `brew upgrade yt-dlp`
- `brew upgrade ffmpeg`

不使用 shell 或 `sudo`，公式名称不会来自 UI。更新进程以 noninteractive 方式运行在单独的
JiveFetch-owned process group/session 中，timeout 为 20 分钟，每个输出流最多 64 KiB；provider
检查 timeout 为 15 秒。Timeout 或 shutdown 只终止该更新树，任务 Pause/Stop 无法控制它。

这是用户系统包的更新，与未来具有签名和 rollback 的 managed-sidecar updater 属于不同 trust path。
JiveFetch 无法为 Homebrew 提供托管 rollback，确认框会说明此限制。只允许更高的 stable provider
版本，升级后执行受限的 `--version` 与 capability health check；失败不会被静默接受，并提供
Homebrew 恢复说明。

包管理器失败时保留界面中的旧版本，显示受限的本地化错误，并提供安装文档链接。

## 不支持的提供方和平台

如果已知存在新版本但无法安全自动更新，绿色按钮会打开本地化说明。能够识别时会显示安装方式，
并链接到安装指南的相关章节。如果无法可靠获得最新版本，则不显示误导性的更新按钮。

提供方接口允许未来在具备原生 CI 和专用测试后加入 `winget`、Chocolatey、Scoop、APT、DNF、
Pacman 或托管 sidecar。

## 安全与隐私

- JiveFetch 不保存或传输 GitHub 凭据。
- 公共元数据仅包含已发布的版本号和时间。
- 检查不会发送媒体 URL、Cookie、浏览器配置、队列、输出路径或设备标识符。
- Release URL 使用固定 origin 和已验证版本，元数据不能把用户重定向到其他主机。
- 引擎更新需要用户确认，并使用固定类型化命令。
- 重启需要单独确认。
- 日志只包含受限状态和错误码，不包含原始提供方输出。

## 失败与恢复

启动检查为尽力而为。DNS、TLS、Pages、Homebrew、解析或超时错误不会阻止添加或运行下载。
用户可以在对应胶囊中手动重试：`error` 与可重试的 `unavailable` 状态显示 **重试**，返回
`checking`，且不能与正在运行的检查或更新重叠。

升级进程失败后，JiveFetch 会重新发现实际安装版本，不会只根据零退出码宣布成功。如果重新发现
失败，UI 会要求用户手动重启，并保留诊断错误码。

更新期间关闭应用会先请求正常终止更新树，经过 grace period 后仅强制终止该树。下次启动执行
discovery 与 capability health check，不会自动重复或恢复包变更。

## 验证与发布验收

实现必须包括：

- 应用版本与 provider-native 包版本比较、schema/大小校验、固定 URL、提供方归属、命令允许列表
  和错误映射的单元测试；
- coordinator 测试：maintenance barrier、probe/dispatch 竞争、单更新串行化、重复点击、确认后断网、
  shutdown/crash recovery、更新后重新发现、capability health check 和重启选择；
- 三种语言和胶囊状态的前端测试；
- HTTP 与 Homebrew 使用 mock，测试不得修改开发机上的已安装包；
- Rust fmt、Clippy、全部 Rust 测试、前端 typecheck/tests/build、`git diff --check`、
  Markdown 链接检查和密钥扫描；
- Tauri capability 测试覆盖 fixed-origin external open 与 relaunch，并证明 remote content 无法调用
  privileged IPC 且 webview CSP 未被削弱；
- 同步更新 EN/RU/简体中文 architecture、security、packaging、README、AGENTS、CHANGES、MEMORY、
  安装说明和 release notes；
- 顺序为：推送 `v0.5.0` tag、创建 draft、完成 macOS/Linux/Windows 原生构建、发布但不改变
  Latest，然后由独立 least-privilege Pages job 使用 `pages: write`、`id-token: write` 和受保护
  环境部署并验证，最后才将 release 提升为 Latest；
- 仅在 Release 存在后，公共 `latest.json` 才显示 `0.5.0`，并使用 Release 实际发布时间。

用户已明确批准未签名的 `v0.5.0` 成为 GitHub **Latest**，但不得宣称 production support；
只有 Pages 验证成功后才提升。

