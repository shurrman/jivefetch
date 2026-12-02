[English](2026-12-02-version-updates.md) | [Русский](2026-12-02-version-updates.ru.md) | [简体中文](2026-12-02-version-updates.zh-CN.md)

# Version Checks and Safe Updates Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship JiveFetch `0.5.0` with startup version checks, in-pill update actions, confirmed Homebrew engine upgrades, optional relaunch, and public release-version metadata.

**Architecture:** A new Rust update module owns fixed-origin network checks, Homebrew ownership/version logic, bounded update processes, and sanitized update state. `SchedulerRuntime` supplies an atomic maintenance barrier around probes, dispatch, and engine mutation. React renders the backend state through a focused update-pill component; GitHub Actions publishes the native release first and deploys `latest.json` afterward.

**Tech Stack:** Rust 1.88, Tauri 2, React 19, TypeScript 7, Vitest/Testing Library, reqwest rustls, semver, Homebrew Formula API, GitHub Actions/Pages.

**Spec:** `docs/superpowers/specs/2026-12-02-version-updates-design.md`

## Global Constraints

- Application metadata endpoint: `https://shurrman.github.io/jivefetch/latest.json`; HTTPS, fixed host/path, schema `1`, body <= 4 KiB, total timeout 5 seconds.
- JiveFetch release URL is constructed locally as `https://github.com/shurrman/jivefetch/releases/tag/v{validated-version}`.
- Homebrew check timeout is 15 seconds; upgrade timeout is 20 minutes; stdout and stderr are capped at 64 KiB each.
- Only `brew upgrade yt-dlp` and `brew upgrade ffmpeg` are permitted; no shell, `sudo`, or UI-supplied executable/formula.
- Engine updates require an atomic maintenance lease, explicit mutation confirmation, post-update discovery/capability checks, and separate restart confirmation.
- User-facing strings and changed Markdown contracts must be complete in EN/RU/简体中文.
- The unsigned/unnotarized `v0.5.0` is an explicitly approved private-preview GitHub Latest release and must not claim production signing/support.

## Review Focus

- A queued dispatch or format probe races with update acquisition: the maintenance barrier must prevent either from starting after the update wins.
- A non-Homebrew binary precedes Homebrew in `PATH`: no automatic update action may be offered for that engine.
- Pages or Formula API returns oversized, malformed, redirected, downgraded, or foreign-host metadata: the check fails quietly without constructing an unsafe URL.
- The app exits or the network disappears during `brew upgrade`: only the owned update tree is terminated, and the next launch rediscovers rather than replaying mutation.
- A public release page is opened: the confirmation must name the exact JiveFetch release without a stale login warning.

---

### Task 1: Update domain model and application release checker

**Files:**
- Create: `src-tauri/src/update.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src-tauri/src/model.rs`
- Modify: `src-tauri/src/error.rs`
- Modify: `src-tauri/Cargo.toml`
- Test: inline unit tests in `src-tauri/src/update.rs`

**Interfaces:**
- Produces: `UpdateComponent`, `UpdateState`, `ComponentUpdate`, `UpdateStatus`, `ReleaseMetadata`, `ReleaseSource`, `AppReleaseChecker::check(current: &str)`.
- Produces: stable update error codes consumed by Task 5 i18n.

- [ ] **Step 1: Write failing tests** for valid `0.5.0` metadata, equal/downgrade rejection, malformed schema/version, body over 4 KiB, fixed release URL, and foreign redirects.
- [ ] **Step 2: Run** `cargo test --manifest-path src-tauri/Cargo.toml update::tests::app_release -- --nocapture`; **Expected:** failures because the update module/types do not exist.
- [ ] **Step 3: Implement** the serializable model and `AppReleaseChecker` using a mockable `ReleaseSource`; the production source uses reqwest blocking + rustls, disables cross-origin redirects, and applies the exact limits above.
- [ ] **Step 4: Run the focused tests**; **Expected:** all application-release tests pass.
- [ ] **Step 5: Run** `cargo test --manifest-path src-tauri/Cargo.toml`; **Expected:** complete Rust suite passes.
- [ ] **Step 6: Commit** `feat: add bounded application update checks`.

### Task 2: Homebrew provider and bounded update process

**Files:**
- Modify: `src-tauri/src/update.rs`
- Modify: `src-tauri/src/process_supervisor.rs`
- Modify: `src-tauri/src/engine.rs`
- Test: inline tests plus `src-tauri/tests/process_supervisor.rs`

**Interfaces:**
- Consumes: Task 1 update models/error codes.
- Produces: `EngineInstallation`, `PackageUpdateProvider`, `HomebrewUpdateProvider`, `UpdateCommandRunner`, `EngineExecutor::refresh()`.

- [ ] **Step 1: Write failing tests** for canonical Homebrew ownership across `/opt/homebrew`, `/usr/local`, custom prefixes and symlinks; reject a non-Homebrew binary earlier in `PATH`; parse Formula API versions including `_1`; allow-list exactly the two upgrade commands.
- [ ] **Step 2: Write failing process tests** proving noninteractive environment, 64 KiB stream caps, timeout termination of the owned child/grandchild tree, and task-control isolation.
- [ ] **Step 3: Run** the focused update/process tests; **Expected:** failures for missing provider/runner behavior.
- [ ] **Step 4: Implement** fixed-host Formula API checks, provider-native comparison, typed commands, bounded command execution, sanitized output classification, and refreshable engine discovery/capability probes.
- [ ] **Step 5: Run focused tests and then** `cargo test --manifest-path src-tauri/Cargo.toml`; **Expected:** all pass without invoking or upgrading real Homebrew packages.
- [ ] **Step 6: Commit** `feat: add safe Homebrew engine updates`.

### Task 3: Scheduler maintenance barrier and update coordinator

**Files:**
- Modify: `src-tauri/src/scheduler.rs`
- Modify: `src-tauri/src/update.rs`
- Modify: `src-tauri/src/error.rs`
- Test: inline scheduler/update tests

**Interfaces:**
- Consumes: `PackageUpdateProvider`, `UpdateCommandRunner`, refreshable engine discovery.
- Produces: `SchedulerRuntime::check_updates()`, `SchedulerRuntime::update_engine(component)`, `SchedulerRuntime::cancel_update()`, atomic probe/dispatch maintenance guards.

- [ ] **Step 1: Write failing scheduler tests** where dispatch and probe contend with lease acquisition, an active attempt rejects update, repeated clicks serialize, shutdown cancels the update tree, and release always kicks queued work afterward.
- [ ] **Step 2: Run** focused scheduler tests; **Expected:** failures showing the absent barrier/coordinator.
- [ ] **Step 3: Implement** one lock-order-safe maintenance state shared by probe entry, reservation+active registration, update acquisition, shutdown, and release; never hold it while waiting on a process.
- [ ] **Step 4: Implement** coordinator flow: acquire lease, confirm provider ownership, run upgrade, refresh discovery, run health checks, release lease on every path, and return sanitized state.
- [ ] **Step 5: Run focused tests and full Rust suite**; **Expected:** all pass, including existing recovery/process-tree tests.
- [ ] **Step 6: Commit** `feat: coordinate engine updates with downloads`.

### Task 4: Tauri commands, capabilities, external release opening, and relaunch

**Files:**
- Modify: `src-tauri/src/lib.rs`
- Modify: `src-tauri/Cargo.toml`
- Modify: `src-tauri/capabilities/default.json`
- Modify: `package.json`
- Modify: `package-lock.json`
- Test: Rust command helper tests and capability validation through build/check

**Interfaces:**
- Consumes: Task 3 runtime methods.
- Produces Tauri commands: `check_updates`, `update_engine`, `open_app_release`, `restart_application`.

- [ ] **Step 1: Write failing Rust tests** that accept only `ytDlp`/`ffmpeg`, reject arbitrary release URLs/versions, and require the fixed GitHub origin.
- [ ] **Step 2: Run focused tests**; **Expected:** failures because commands/helpers are absent.
- [ ] **Step 3: Add** typed async commands using `spawn_blocking`, Tauri process plugin relaunch, opener calls only for locally constructed URLs, and the minimum capabilities (`opener` fixed URL plus process restart).
- [ ] **Step 4: Run Rust tests and** `npm run build`; **Expected:** commands compile, capability schema validates, frontend still builds.
- [ ] **Step 5: Commit** `feat: expose safe update commands`.

### Task 5: Version-pill UI, confirmations, retry, and localization

**Files:**
- Create: `src/UpdatePill.tsx`
- Create: `src/UpdatePill.test.tsx`
- Modify: `src/App.tsx`
- Modify: `src/api.ts`
- Modify: `src/types.ts`
- Modify: `src/i18n.tsx`
- Modify: `src/styles.css`
- Modify: `package.json`
- Modify: `package-lock.json`

**Interfaces:**
- Consumes: Task 4 commands and Task 1 camelCase update state.
- Produces: accessible in-pill `UpdatePill` with checking/current/available/updating/updated/error/retry states.

- [ ] **Step 1: Add Vitest/jsdom/Testing Library and failing tests** for all pill states, green Update visibility only when available, disabled updating state, Retry transition, three locale labels, exact public-release confirmation, Homebrew no-rollback confirmation, and separate restart confirmation.
- [ ] **Step 2: Run** `npm test -- --run`; **Expected:** failing tests because `UpdatePill` and API bindings are absent.
- [ ] **Step 3: Implement** API/types/component and integrate startup check without blocking existing engine/task refresh; preserve installed versions during checking and keep failures non-blocking.
- [ ] **Step 4: Add all EN/RU/简体中文 strings**, including the pre-existing browser-cookie clarification already present in the worktree.
- [ ] **Step 5: Run** `npm test -- --run && npm run build`; **Expected:** UI tests and production build pass.
- [ ] **Step 6: Commit** `feat: add localized update controls`.

### Task 6: Documentation, version `0.5.0`, release notes, and Pages workflow

**Files:**
- Modify: `README.md`, `README.ru.md`, `README.zh-CN.md`
- Modify: `INSTALL.md`, `INSTALL.ru.md`, `INSTALL.zh-CN.md`
- Modify: `AGENTS.md`, `AGENTS.en.md`, `AGENTS.zh-CN.md`
- Modify: `CHANGES.md`, `CHANGES.ru.md`, `CHANGES.zh-CN.md`
- Modify: `MEMORY.md`
- Modify: `docs/architecture*.md`, `docs/security*.md`, `docs/packaging*.md`
- Create: `docs/releases/v0.5.0.md`, `docs/releases/v0.5.0.ru.md`, `docs/releases/v0.5.0.zh-CN.md`
- Modify: `package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`, `src-tauri/tauri.conf.json`
- Modify: `.github/workflows/release.yml`
- Modify: `.github/workflows/native-ci.yml` if tests are not already covered

**Interfaces:**
- Consumes: completed behavior from Tasks 1-5.
- Produces: matching `0.5.0` versions, same-page tri-language notes, least-privilege post-release Pages deployment, private-preview Latest publication.

- [ ] **Step 1: Update the three-language contracts** to distinguish confirmed system-package updates from future signed managed sidecars and document permissions, recovery, GitHub login, and manual fallbacks.
- [ ] **Step 2: Bump every package/app version to `0.5.0`** and update release-note/check scripts.
- [ ] **Step 3: Add tri-language release notes** with unsigned/unnotarized warning and same-page absolute anchors.
- [ ] **Step 4: Update CI/release workflow** so frontend tests run natively; tag creates draft, matrix builds/uploads, release is published as non-prerelease but not Latest, a separate Pages-permission job publishes and verifies release-derived `latest.json`, and only then the release is promoted to Latest.
- [ ] **Step 5: Run** `npm run check`, Markdown link validation, `git diff --check`, and secret scan; **Expected:** all pass.
- [ ] **Step 6: Commit** `docs: prepare the 0.5.0 update release`.

### Task 7: Whole-branch review, local installation, push, tag, and release verification

**Files:**
- No planned source changes except one TDD fix pass for Critical/Important review findings.
- Runtime artifact: `/Applications/JiveFetch.app`.

**Interfaces:**
- Consumes: all prior tasks.
- Produces: verified local `0.5.0`, pushed `main`, tag `v0.5.0`, cross-platform GitHub Latest release, verified public `latest.json`.

- [ ] **Step 1: Run the full local gate:** `npm ci`, `npm test -- --run`, `npm run check`, Rust fmt, Clippy `-D warnings`, all-target Rust tests, `git diff --check`, Markdown links, secret scan.
- [ ] **Step 2: Build** `npm run tauri -- build --debug --no-bundle`; **Expected:** successful local macOS application build.
- [ ] **Step 3: Perform a fresh whole-branch review** against the spec/plan; fix only Critical/Important findings via RED→GREEN, rerun the full gate, and record deferred minors.
- [ ] **Step 4: Install** the verified local app into `/Applications`, preserving normal macOS permissions; launch and confirm version `0.5.0`, engine discovery, startup checks, and no need to regrant Full Disk Access unless macOS identifies it as a different signed identity.
- [ ] **Step 5: Push `main`, create/push `v0.5.0`, and monitor both native CI and release workflow** until macOS/Linux/Windows jobs finish.
- [ ] **Step 6: Verify GitHub release** is `draft=false`, `prerelease=false`, Latest, has expected installers/checksums and working language anchors.
- [ ] **Step 7: Enable/configure GitHub Pages workflow if needed and verify** public `latest.json` contains schema `1`, version `0.5.0`, and actual release publication time.
- [ ] **Step 8: Update `MEMORY.md`** with final commit/run/release evidence only if release state differs from the pre-tag documentation; commit/push that follow-up only after checks.

