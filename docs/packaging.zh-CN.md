[English](packaging.md) | [Русский](packaging.ru.md) | [简体中文](packaging.zh-CN.md)

# 跨平台打包与引擎分发

## 1. 交付模型

JiveFetch 有两个版本化层：已签名 Tauri 应用，以及受管理的 `yt-dlp`、FFmpeg/ffprobe 和
可选 aria2c。Installer 在许可证和体积允许时包含固定 baseline；已验证的新版本存放在
app data，通过签名 compatibility manifest 选择，不修改密封 app bundle。

## 2. Engine registry

Engine registry 按顺序选择：健康的 managed override、bundled baseline、用户明确允许且
验证过的 system executable。记录 version、target、path identity、hash/source、capability、
license 和 health time；未知 `$PATH` 工具不会静默优先。

## 3. Layout

App bundle 保存不可变 baseline、notice 和 manifest；app data 保存 versioned managed
engine、staging 和 last-known-good metadata；用户配置仅保存 settings/reference；cache
只保存可安全删除的 probe/thumbnail。Mutable engine 不写入 signed/sealed bundle。

## 4. Target matrix

| OS | 架构 | 候选软件包 | 进程所有权 |
| --- | --- | --- | --- |
| Windows | 初始 x86_64，评估 arm64 | NSIS/MSI | Job Object kill-on-close |
| macOS | arm64/x86_64 | signed/notarized app/DMG | session/process group |
| Linux | 初始 x86_64，评估 arm64 | AppImage、按需 deb/rpm | session/process group |

只有 native CI 和 smoke 通过后才能宣称支持；仅 cross-compile 不足以证明。

## 5. 平台要求

### Windows

需要 WebView2 policy、code signing、native path、早期 Job assignment、user ACL、
long/non-ASCII path、杀毒延迟和安全卸载测试。

### macOS

需要 native/universal build、nested signing、hardened runtime、notarization、bundle 外
可变 engine、Gatekeeper/keychain/sleep 测试。在启用 production signing 前，需要记录先验证
checksum 的临时[未签名版本安装步骤](macos-installation.zh-CN.md)。

### Linux

需要 WebKitGTK、Secret Service fail-closed、明确 glibc target、Wayland/X11、AppImage
和 distro upgrade 测试。

## 6. Engine 获取与更新

`0.5.0` 不捆绑或管理 engine binary。它只能在用户明确确认且下载空闲时，以固定
allowlisted 参数列表更新 Homebrew-owned 系统 `yt-dlp` 或 FFmpeg。应用不使用
`sudo`，不猜测其他 package manager，也不承诺回滚 Homebrew 状态。其他安装仍需按
文档通过 package manager 手动更新。

未来 managed-sidecar flow：选择 allowed target/version；带限制下载到 staging；验证
manifest signature 与 hash；安全解包且防 traversal/symlink escape；检查名称和权限；
运行有界 `--version` probe；原子移动到不可变版本目录；激活并保留 previous；失败自动
rollback。不得越过 compatibility。

## 7. 许可证 gate

JiveFetch 源代码采用 Apache-2.0。`0.2.0` 只调用验证过的系统 executable，不再分发引擎。
Bundled/managed 引擎交付仍需依据[许可文档](licensing.zh-CN.md)审核准确二进制文件。

## 8. 可复现性与供应链

固定 toolchain/
lockfile/Actions SHA，最小 CI 权限，生成 SBOM、checksum 和 provenance，签名秘密不进仓库。

## 9. 发布 gate

在 application signing、notarization、managed sidecar 许可及其余 release gate 完成前，
成功构建的版本默认作为 GitHub pre-release 发布。经用户明确批准的 private preview 可在
native CI 成功后标记为 Latest，前提是 notes 明确说明 unsigned/unnotarized artifact，且不
宣称 production support。完整支持的 production release 必须通过以下全部 gate。

GitHub release 描述在同一页面嵌入 English、Русский 和简体中文三个部分。语言导航使用
具体 tag 页面的绝对 URL 加 section anchor，而不是相对于多版本列表的 anchor，因此切换
翻译时会可靠地留在包含共用 Assets 区域的 release 页面。

每个 target 必须通过 frontend/Rust、migration/crash、owned process tree、Cookie secret、
engine rollback、installer lifecycle、signature/notarization、SBOM/license 和 clean-machine
probe/download/postprocess gate。
