[English](2026-12-02-version-updates.md) | [Русский](2026-12-02-version-updates.ru.md) | [简体中文](2026-12-02-version-updates.zh-CN.md)

# План реализации проверки версий и безопасных обновлений

> **Для agentic workers:** ОБЯЗАТЕЛЬНЫЙ SUB-SKILL: выполнять этот план по задачам через superpowers:subagent-driven-development или superpowers:executing-plans. Шаги отмечаются checkbox (`- [ ]`).

**Цель:** Выпустить JiveFetch `0.5.0` с проверкой версий при запуске, кнопками обновления внутри овалов, подтверждаемым обновлением Homebrew-движков, необязательным relaunch и публичными метаданными актуального релиза.

**Архитектура:** Новый Rust-модуль update отвечает за fixed-origin HTTP, ownership/version Homebrew, ограниченные update-процессы и очищенное состояние. `SchedulerRuntime` даёт атомарный maintenance-barrier для probe, dispatch и изменения движков. React отображает backend-состояние отдельным компонентом, а GitHub Actions сначала публикует native release и только затем `latest.json`.

**Стек:** Rust 1.88, Tauri 2, React 19, TypeScript 7, Vitest/Testing Library, reqwest rustls, semver, Homebrew Formula API, GitHub Actions/Pages.

**Спецификация:** `docs/superpowers/specs/2026-12-02-version-updates-design.ru.md`

## Общие ограничения

- Endpoint: `https://shurrman.github.io/jivefetch/latest.json`; только HTTPS/fixed host/path, schema `1`, до 4 KiB, timeout 5 секунд.
- URL релиза строится локально: `https://github.com/shurrman/jivefetch/releases/tag/v{validated-version}`.
- Homebrew check — 15 секунд; upgrade — 20 минут; stdout/stderr — не более 64 KiB каждый.
- Разрешены только `brew upgrade yt-dlp` и `brew upgrade ffmpeg`; без shell, `sudo` и данных команды из UI.
- Engine update требует maintenance lease, подтверждения mutation, discovery/capability check и отдельного подтверждения restart.
- UI и изменённые Markdown-контракты одновременно обновляются в EN/RU/简体中文.
- Неподписанный `v0.5.0` по явному решению выпускается как private-preview GitHub Latest без заявления production support.

## Фокус ревью

- Гонка queued dispatch/probe с update должна разрешаться maintenance-barrier.
- Если раньше Homebrew в `PATH` найден другой binary, auto-update не предлагается.
- Oversized/malformed/redirected/downgrade/foreign-host metadata безопасно отклоняется.
- Exit или потеря сети завершает только owned update tree; mutation не повторяется после запуска.
- Перед публичным release подтверждается точная страница JiveFetch без устаревшего предупреждения о GitHub login.

---

### Задача 1: Модель и проверка версии приложения

**Файлы:** создать `src-tauri/src/update.rs`; изменить `lib.rs`, `model.rs`, `error.rs`, `Cargo.toml`; тесты внутри `update.rs`.

**Интерфейсы:** `UpdateComponent`, `UpdateState`, `ComponentUpdate`, `UpdateStatus`, `ReleaseMetadata`, `ReleaseSource`, `AppReleaseChecker::check(current)` и стабильные error codes.

- [ ] Написать failing-тесты valid/equal/downgrade/malformed/oversized/fixed URL/foreign redirect.
- [ ] Запустить focused `cargo test`; ожидать FAIL из-за отсутствующих типов.
- [ ] Реализовать mockable checker и production reqwest+rustls с фиксированными лимитами.
- [ ] Получить GREEN focused и полного Rust suite.
- [ ] Commit: `feat: add bounded application update checks`.

### Задача 2: Homebrew provider и bounded update process

**Файлы:** `update.rs`, `process_supervisor.rs`, `engine.rs`, process integration tests.

**Интерфейсы:** `EngineInstallation`, `PackageUpdateProvider`, `HomebrewUpdateProvider`, `UpdateCommandRunner`, `EngineExecutor::refresh()`.

- [ ] Failing-тесты ownership для `/opt/homebrew`, `/usr/local`, custom prefix/symlink/non-Homebrew PATH; Formula API `_1`; строгий command allow-list.
- [ ] Failing-тесты noninteractive env, 64 KiB caps, timeout child/grandchild termination и изоляции task controls.
- [ ] Реализовать fixed-host API, provider comparison, typed runner, sanitized classification и refresh/capability probe.
- [ ] Получить GREEN focused/full Rust без запуска реального upgrade.
- [ ] Commit: `feat: add safe Homebrew engine updates`.

### Задача 3: Maintenance-barrier scheduler и coordinator

**Файлы:** `scheduler.rs`, `update.rs`, `error.rs` и inline tests.

**Интерфейсы:** `check_updates`, `update_engine`, `cancel_update`, атомарные probe/dispatch guards.

- [ ] Failing-тесты race dispatch/probe, active-attempt rejection, повторного клика, shutdown cancel и повторного kick.
- [ ] Реализовать lock-order-safe state; не держать barrier lock во время ожидания процесса.
- [ ] Реализовать полный upgrade/refresh/health/release flow со снятием lease на всех ветках.
- [ ] Получить GREEN focused/full Rust, включая recovery/process-tree tests.
- [ ] Commit: `feat: coordinate engine updates with downloads`.

### Задача 4: Tauri commands, capabilities, open и relaunch

**Файлы:** `lib.rs`, Rust/Node dependencies, capability JSON, lockfiles.

**Интерфейсы:** `check_updates`, `update_engine`, `open_app_release`, `restart_application`.

- [ ] Failing-тесты: только `ytDlp`/`ffmpeg`, запрет arbitrary URL/version, fixed GitHub origin.
- [ ] Добавить async typed commands, spawn_blocking, process-plugin relaunch и минимальные opener/process capabilities.
- [ ] Получить GREEN Rust tests и `npm run build`.
- [ ] Commit: `feat: expose safe update commands`.

### Задача 5: UI овалов, confirmations, retry и i18n

**Файлы:** новый `src/UpdatePill.tsx` и test; изменить `App.tsx`, `api.ts`, `types.ts`, `i18n.tsx`, `styles.css`, package files.

**Интерфейс:** accessible pill для checking/current/available/updating/updated/error/retry.

- [ ] Добавить Vitest/jsdom/Testing Library и failing-тесты состояний, трёх языков, точного подтверждения публичного release, Homebrew no-rollback и отдельного restart.
- [ ] Получить ожидаемый RED через `npm test -- --run`.
- [ ] Реализовать component/API/startup check без блокировки существующих refresh.
- [ ] Добавить EN/RU/简体中文 строки и сохранить уже подготовленное уточнение browser-cookie ошибки.
- [ ] Получить GREEN `npm test -- --run && npm run build`.
- [ ] Commit: `feat: add localized update controls`.

### Задача 6: Документация, `0.5.0`, release notes и Pages

**Файлы:** все три README/INSTALL/AGENTS/CHANGES, `MEMORY.md`, три architecture/security/packaging, три `v0.5.0` release notes, package/Cargo/Tauri versions и workflows.

- [ ] Обновить три языка, отделив system-package update от будущего managed sidecar updater.
- [ ] Повысить все версии до `0.5.0` и release-note checks.
- [ ] Добавить same-page release notes с unsigned/unnotarized warning.
- [ ] Добавить frontend tests в CI и release sequence draft → matrix → non-Latest publish → отдельный least-privilege Pages deploy/verify → Latest.
- [ ] Получить GREEN `npm run check`, Markdown links, `git diff --check`, secret scan.
- [ ] Commit: `docs: prepare the 0.5.0 update release`.

### Задача 7: Финальное ревью, локальная установка и release

- [ ] Полный gate: npm install/tests/check; Rust fmt/Clippy/all-target tests; diff, links, secrets.
- [ ] Собрать macOS через `npm run tauri -- build --debug --no-bundle`.
- [ ] Выполнить fresh whole-branch review; Critical/Important исправлять только RED→GREEN и повторять gate.
- [ ] Установить `/Applications/JiveFetch.app`, запустить и проверить `0.5.0`, движки и startup checks; повторный Full Disk Access нужен только если macOS видит новую identity.
- [ ] Push `main`, создать/push `v0.5.0`, дождаться macOS/Linux/Windows CI/release.
- [ ] Проверить Latest, assets/checksums, anchors и публичный `latest.json` с реальным published timestamp.
- [ ] Если фактические release IDs/state отличаются, обновить `MEMORY.md` доказательствами, проверить и push follow-up.

