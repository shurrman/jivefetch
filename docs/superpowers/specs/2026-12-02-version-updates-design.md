[English](2026-12-02-version-updates-design.md) | [Русский](2026-12-02-version-updates-design.ru.md) | [简体中文](2026-12-02-version-updates-design.zh-CN.md)

# Version checks and safe updates design

## Intent

JiveFetch must check the installed versions of the application, `yt-dlp`, and
FFmpeg after startup. When a newer version is available, the corresponding
version pill in the header displays a compact green **Update** action. Updates
must remain explicit, safe, and understandable without embedding access tokens
or silently changing the user's system.

This feature is planned for JiveFetch `0.5.0`. The already prepared localized
browser-cookie error clarification is included in the same release.

## Goals

- Run non-blocking version checks shortly after startup.
- Keep the current installed version visible while a check is running.
- Show **Update** only when a strictly newer version is known.
- Open the exact private GitHub release for a JiveFetch update.
- Support confirmed automatic engine updates when their installation provider
  is recognized and can be invoked safely.
- Recheck the installed engine version after an update.
- Ask whether to restart JiveFetch after a successful engine update and relaunch
  automatically only after confirmation.
- Provide localized, actionable fallback instructions when automatic updating
  is unavailable.

## Non-goals

- JiveFetch will not replace its own installed application bundle in `0.5.0`.
- The application will not contain a GitHub token or access the private Releases
  API directly.
- This release will not introduce signed managed sidecars, an engine download
  CDN, privileged installers, `sudo`, or rollback of package-manager changes.
- Unsupported installation methods will not be guessed or mutated.

## Chosen approach

The feature uses a hybrid provider-aware updater:

1. A public GitHub Pages document exposes only the current JiveFetch version.
2. The application validates that value and constructs the release URL from a
   compile-time GitHub repository origin.
3. Engine versions are checked through a recognized local provider.
4. `0.5.0` implements automatic engine checks and upgrades for Homebrew-managed
   `yt-dlp` and FFmpeg on macOS. The architecture may also work with Homebrew on
   Linux, but Linux acceptance does not depend on it.
5. Windows, Linux, standalone binaries, and unknown providers receive exact
   localized update instructions instead of an unsafe automatic mutation.

This gives the current macOS installation a real one-click path while preserving
a safe fallback on every supported platform.

## User experience

Each header pill has a small update state:

- `checking`: the installed version remains visible; no blocking overlay appears;
- `current`: no button is shown;
- `available`: a green localized **Update** button appears inside the pill;
- `updating`: the button is disabled and displays localized progress text;
- `updated`: the newly detected version is displayed;
- `unavailable` or `error`: the application continues normally and exposes a
  concise localized explanation through the control's accessible title.

Selecting the JiveFetch update action opens the exact release page in the system
browser. Because installation is external, JiveFetch does not claim that it was
updated and does not request a restart at that point.

Selecting an engine update first displays a confirmation containing the engine,
installed version, target version, and provider. After a successful command,
JiveFetch discovers the binaries again and verifies the reported version. It
then asks whether to restart. Confirmation triggers a controlled application
relaunch; rejection leaves the updated engine available for the next launch.

Engine updates are disabled while any task is starting, downloading,
post-processing, pausing, or stopping. The message asks the user to wait or
pause/stop the affected tasks. This avoids replacing a binary used by a running
attempt.

## Backend architecture

Rust remains the source of truth. The frontend receives sanitized update state
and invokes typed Tauri commands; it never constructs package-manager commands.

The backend is split into the following responsibilities:

- `AppReleaseChecker`: fetches and validates the public metadata with a bounded
  timeout, compares semantic versions, and produces the fixed release URL;
- `UpdateProvider`: detects whether an installed engine is controlled by a
  supported provider and reports its latest available version;
- `HomebrewUpdateProvider`: executes typed `brew` argument arrays for discovery,
  version checking, and confirmed upgrades;
- `UpdateCoordinator`: applies active-task gates, serializes update operations,
  refreshes engine discovery, and returns localized-neutral error codes;
- the scheduler provides an atomic maintenance lease: acquiring it blocks new
  probes and dispatches, waits for all owned engine/update process trees to be
  absent, and releases the barrier after rediscovery or failure;
- the React UI maps update codes and states through the existing EN/RU/简体中文
  i18n dictionaries.

Only one update operation may run at a time. A probe or queued task cannot cross
the maintenance barrier between the idle check and the package-manager launch.
Checks and mutations use bounded output and timeouts. Raw process output,
executable paths, media URLs, browser
profiles, cookies, and authorization data are not returned to the UI or written
to structured logs.

## Public release metadata

GitHub Pages publishes:

`https://shurrman.github.io/jivefetch/latest.json`

The document contains only:

```json
{
  "schemaVersion": 1,
  "version": "0.5.0",
  "publishedAt": "2026-12-02T00:00:00Z"
}
```

The application accepts only HTTPS, the fixed host/path, schema version `1`, a
response no larger than 4 KiB, a 5-second total HTTP timeout, and a valid semantic
version newer than the installed version.
It ignores URLs or commands from the response. The release page is always built
as `https://github.com/shurrman/jivefetch/releases/tag/v{validated-version}`.

The release workflow deploys `latest.json` only after all native release builds
have succeeded and the GitHub release has been published. A failed metadata
deployment does not invalidate already-built artifacts, but the release is not
announced as update-discoverable until the public document is verified. If the
repository plan cannot publish a public Pages site, release publication pauses
until another public metadata endpoint is explicitly approved; no private token
is placed in the application.

Because the repository is private, the confirmation explains that the release
page requires an active GitHub sign-in and can otherwise appear as `404`.

## Homebrew behavior

Homebrew is recognized only when the canonical discovered `yt-dlp` or FFmpeg
executable is inside the canonical formula prefix reported by
`brew --prefix <formula>` (including Cellar/`opt` symlink resolution). Tests cover
Apple Silicon `/opt/homebrew`, Intel `/usr/local`, custom prefixes, and a
non-Homebrew binary earlier in `PATH`. Merely finding `brew` in `PATH` is not
sufficient proof of ownership.

The latest formula version is read from the fixed HTTPS Homebrew Formula API;
startup checks do not run `brew update` or modify local taps. Homebrew package
versions, including revisions such as `_1`, use provider-native comparison;
semantic-version comparison is reserved for JiveFetch. The confirmed `brew
upgrade` may perform Homebrew's normal metadata refresh, which is stated in the
confirmation. Mutations use only a fixed allow-list:

- `brew upgrade yt-dlp`
- `brew upgrade ffmpeg`

No shell is involved, formula names never come from the UI, and JiveFetch never
runs `sudo`. The update process runs non-interactively in a separately owned
process group/session, with a 20-minute timeout and a 64 KiB cap for each output
stream. The provider check timeout is 15 seconds. Timeout or shutdown terminates
only that owned update tree; task Pause/Stop commands cannot target it.

This operation updates a user-owned system package and is a separate trust path
from the future managed-sidecar updater described in the security and packaging
documents. It cannot provide JiveFetch-managed rollback. The confirmation states
this limitation. JiveFetch allows only a newer stable provider version, then runs
bounded `--version` and capability probes after the upgrade. A failed health check
is reported as unusable and never silently accepted; the user is directed to
Homebrew recovery instructions.

A package-manager failure preserves the previous UI version and returns a bounded
localized error with a link to the installation document.

## Unsupported providers and platforms

When a newer engine version can be identified but the provider cannot be safely
updated, the green action opens a localized instruction dialog. It names the
detected installation method when known and links to the relevant section of
the repository installation guide. If no reliable latest version can be
obtained, no misleading update button is displayed.

Provider interfaces remain extensible for a later release to add `winget`,
Chocolatey, Scoop, APT, DNF, Pacman, or managed sidecars after native CI and
provider-specific tests exist.

## Security and privacy

- No GitHub credential is stored or transmitted by JiveFetch.
- The public metadata contains no private repository content beyond an already
  published version number and timestamp.
- Network checks send no media URL, cookie selection, browser profile, queue
  data, output path, or device identifier.
- The application release URL uses a fixed origin and a validated version, so
  metadata cannot redirect users to another host.
- Engine updates require user confirmation and a fixed typed command.
- Restart requires a separate confirmation.
- Logs contain bounded state/error codes rather than raw provider output.

## Failure and recovery

Startup checking is best-effort. DNS, TLS, Pages, Homebrew, parsing, and timeout
failures never block adding or running downloads. A later manual retry is
available from the affected pill: `error` and retryable `unavailable` states show
a localized **Retry** action, which returns to `checking` and cannot overlap an
existing check or update.

If an upgrade process fails, JiveFetch rediscovers the actual installed version
before reporting the outcome. It never labels an engine updated based only on a
zero exit code. If rediscovery fails, the UI asks the user to restart manually
and retains the diagnostic error code.

Closing the application during an update requests graceful termination of the
owned update tree, waits for the bounded grace period, then kills only that tree.
On the next launch JiveFetch performs discovery and a capability health check; it
does not resume or repeat a package mutation automatically.

## Verification and release acceptance

The implementation must include:

- unit tests for semantic app-version comparison, provider-native package-version
  comparison, schema/size validation, fixed URL construction, provider ownership,
  allow-listed commands, and error mapping;
- coordinator tests for the maintenance barrier, concurrent probe/dispatch
  rejection, single-update serialization, repeated clicks, network loss after
  confirmation, shutdown/crash recovery, post-update rediscovery, capability
  health checks, and restart choices;
- frontend tests for pill states and all three locales;
- mocked HTTP and Homebrew processes; tests must not mutate the developer's
  installed packages;
- Rust formatting, Clippy, all Rust tests, frontend typecheck/tests/build,
  `git diff --check`, Markdown link validation, and secret scanning;
- Tauri capability tests for fixed-origin external opening and relaunch, while
  proving remote content cannot invoke privileged IPC and the webview CSP is not
  weakened;
- synchronized EN/RU/简体中文 updates to architecture, security, packaging,
  README, AGENTS, CHANGES, MEMORY, installation guidance, and release notes;
- release sequence: push tag `v0.5.0`, create a draft, complete native macOS,
  Linux, and Windows builds, publish the release, then deploy and verify Pages in
  a separate least-privilege job with `pages: write`, `id-token: write`, and its
  protected Pages environment;
- verification that the public `latest.json` reports `0.5.0` only after the
  release exists and uses the release's actual publication timestamp.

Whether unsigned `v0.5.0` is published as GitHub **Latest** or remains a
pre-release is a release-policy decision that must be confirmed before the tag is
created.

