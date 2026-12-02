use std::{
    cmp::Ordering,
    env,
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering as AtomicOrdering},
    thread,
    time::{Duration, Instant},
};

use reqwest::{
    blocking::Client,
    redirect::{Action, Attempt, Policy},
};
use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    error::{UserErrorCode, UserFacingError},
    process_supervisor::{OutputStream, SupervisedProcess},
};

pub const APP_RELEASE_METADATA_URL: &str = "https://shurrman.github.io/jivefetch/latest.json";
const APP_RELEASE_PREFIX: &str = "https://github.com/shurrman/jivefetch/releases/tag/v";
const RELEASE_BODY_LIMIT: usize = 4 * 1024;
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
const PROVIDER_CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const ENGINE_UPDATE_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const UPDATE_OUTPUT_LIMIT: usize = 64 * 1024;
const UPDATE_OUTPUT_QUEUE_DEPTH: usize = 512;
const FORMULA_BODY_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum UpdateComponent {
    JiveFetch,
    YtDlp,
    Ffmpeg,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum UpdateState {
    Checking,
    Current,
    Available,
    Updating,
    Updated,
    Unavailable,
    Error,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ComponentUpdate {
    pub component: UpdateComponent,
    pub state: UpdateState,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub provider: Option<String>,
    pub can_auto_update: bool,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub app: ComponentUpdate,
    pub yt_dlp: ComponentUpdate,
    pub ffmpeg: ComponentUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRelease {
    pub version: String,
    pub published_at: String,
    pub release_url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseDocument {
    schema_version: u32,
    version: String,
    published_at: String,
}

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("an engine update cannot start while engines are in use")]
    Busy,
    #[error("release metadata request failed")]
    Request,
    #[error("release metadata is too large")]
    ResponseTooLarge,
    #[error("release metadata is invalid")]
    InvalidMetadata,
    #[error("release version is invalid")]
    InvalidVersion,
    #[error("engine is not managed by the selected provider")]
    ProviderMismatch,
    #[error("package provider is unavailable")]
    ProviderUnavailable,
    #[error("package provider returned invalid data")]
    ProviderInvalidData,
    #[error("package update failed")]
    ProviderFailed,
    #[error("package update timed out")]
    ProviderTimedOut,
}

impl UserFacingError for UpdateError {
    fn user_code(&self) -> UserErrorCode {
        match self {
            Self::Busy => UserErrorCode::UpdateBusy,
            Self::ProviderUnavailable | Self::ProviderMismatch => UserErrorCode::UpdateUnavailable,
            Self::ProviderTimedOut => UserErrorCode::UpdateTimedOut,
            Self::ResponseTooLarge
            | Self::InvalidMetadata
            | Self::InvalidVersion
            | Self::ProviderInvalidData => UserErrorCode::UpdateInvalidMetadata,
            Self::Request | Self::ProviderFailed => UserErrorCode::UpdateFailed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrewFormula {
    YtDlp,
    Ffmpeg,
}

impl BrewFormula {
    pub const fn name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "ffmpeg",
        }
    }

    pub const fn component(self) -> UpdateComponent {
        match self {
            Self::YtDlp => UpdateComponent::YtDlp,
            Self::Ffmpeg => UpdateComponent::Ffmpeg,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCommand {
    executable: PathBuf,
    arguments: Vec<String>,
    environment: Vec<(OsString, OsString)>,
    timeout: Duration,
}

impl UpdateCommand {
    pub fn prefix(executable: PathBuf, formula: BrewFormula) -> Self {
        Self::brew(executable, "--prefix", formula, PROVIDER_CHECK_TIMEOUT)
    }

    pub fn upgrade(executable: PathBuf, formula: BrewFormula) -> Self {
        Self::brew(executable, "upgrade", formula, ENGINE_UPDATE_TIMEOUT)
    }

    fn brew(
        executable: PathBuf,
        action: &'static str,
        formula: BrewFormula,
        timeout: Duration,
    ) -> Self {
        Self {
            executable,
            arguments: vec![action.to_string(), formula.name().to_string()],
            environment: vec![
                (OsString::from("CI"), OsString::from("1")),
                (OsString::from("HOMEBREW_NO_ANALYTICS"), OsString::from("1")),
                (OsString::from("NONINTERACTIVE"), OsString::from("1")),
            ],
            timeout,
        }
    }

    pub fn arguments(&self) -> Vec<&str> {
        self.arguments.iter().map(String::as_str).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub stdout: String,
    pub stderr: String,
}

pub trait UpdateCommandRunner: Send + Sync {
    fn prepare(&self) {}

    fn run(
        &self,
        command: &UpdateCommand,
        working_directory: &Path,
    ) -> Result<CommandResult, UpdateError>;
    fn cancel(&self) {}
}

#[derive(Debug, Default)]
pub struct SystemUpdateCommandRunner {
    cancelled: AtomicBool,
}

impl UpdateCommandRunner for SystemUpdateCommandRunner {
    fn prepare(&self) {
        self.cancelled.store(false, AtomicOrdering::SeqCst);
    }

    fn run(
        &self,
        command: &UpdateCommand,
        working_directory: &Path,
    ) -> Result<CommandResult, UpdateError> {
        if self.cancelled.load(AtomicOrdering::SeqCst) {
            return Err(UpdateError::ProviderFailed);
        }
        let mut process = SupervisedProcess::spawn_with_environment_and_output_limits(
            &command.executable,
            &command.arguments,
            working_directory,
            &command.environment,
            8 * 1024,
            UPDATE_OUTPUT_QUEUE_DEPTH,
        )
        .map_err(|_| UpdateError::ProviderUnavailable)?;
        let deadline = Instant::now() + command.timeout;
        let mut stdout = String::new();
        let mut stderr = String::new();
        loop {
            if self.cancelled.load(AtomicOrdering::SeqCst) {
                let _ = process.terminate_owned_tree(Duration::from_secs(3));
                return Err(UpdateError::ProviderFailed);
            }
            append_bounded_output(&process, &mut stdout, &mut stderr);
            match process.try_wait() {
                Ok(Some(status)) => {
                    for line in process.drain_output_until_closed(Duration::from_millis(250)) {
                        append_line(line.stream, &line.text, &mut stdout, &mut stderr);
                    }
                    return status
                        .success()
                        .then_some(CommandResult { stdout, stderr })
                        .ok_or(UpdateError::ProviderFailed);
                }
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                }
                Ok(None) => {
                    let _ = process.terminate_owned_tree(Duration::from_secs(3));
                    return Err(UpdateError::ProviderTimedOut);
                }
                Err(_) => return Err(UpdateError::ProviderFailed),
            }
        }
    }

    fn cancel(&self) {
        self.cancelled.store(true, AtomicOrdering::SeqCst);
    }
}

fn append_bounded_output(process: &SupervisedProcess, stdout: &mut String, stderr: &mut String) {
    for line in process.drain_output() {
        append_line(line.stream, &line.text, stdout, stderr);
    }
}

fn append_line(stream: OutputStream, line: &str, stdout: &mut String, stderr: &mut String) {
    let target = match stream {
        OutputStream::Stdout => stdout,
        OutputStream::Stderr => stderr,
    };
    if target.len() >= UPDATE_OUTPUT_LIMIT {
        return;
    }
    let remaining = UPDATE_OUTPUT_LIMIT - target.len();
    let safe_end = line
        .char_indices()
        .map(|(index, _)| index)
        .take_while(|index| *index <= remaining)
        .last()
        .unwrap_or(0);
    let slice = if line.len() <= remaining {
        line
    } else {
        &line[..safe_end]
    };
    target.push_str(slice);
    if target.len() < UPDATE_OUTPUT_LIMIT {
        target.push('\n');
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineInstallation {
    pub component: UpdateComponent,
    pub executable: PathBuf,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderUpdate {
    pub component: UpdateComponent,
    pub current_version: String,
    pub latest_version: String,
    pub provider: String,
}

pub trait FormulaSource: Send + Sync {
    fn latest(&self, formula: BrewFormula) -> Result<String, UpdateError>;
}

#[derive(Debug, Clone)]
pub struct HttpFormulaSource {
    client: Client,
}

impl HttpFormulaSource {
    pub fn new() -> Result<Self, UpdateError> {
        let client = Client::builder()
            .timeout(PROVIDER_CHECK_TIMEOUT)
            .redirect(Policy::custom(reject_redirect))
            .build()
            .map_err(|_| UpdateError::ProviderUnavailable)?;
        Ok(Self { client })
    }
}

impl FormulaSource for HttpFormulaSource {
    fn latest(&self, formula: BrewFormula) -> Result<String, UpdateError> {
        let url = format!(
            "https://formulae.brew.sh/api/formula/{}.json",
            formula.name()
        );
        let response = self
            .client
            .get(url)
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .map_err(|_| UpdateError::ProviderUnavailable)?;
        let mut body = Vec::with_capacity(FORMULA_BODY_LIMIT);
        response
            .take((FORMULA_BODY_LIMIT + 1) as u64)
            .read_to_end(&mut body)
            .map_err(|_| UpdateError::ProviderInvalidData)?;
        if body.len() > FORMULA_BODY_LIMIT {
            return Err(UpdateError::ResponseTooLarge);
        }
        parse_formula_response(&body)
    }
}

#[derive(Debug, Deserialize)]
struct FormulaDocument {
    versions: FormulaVersions,
}

#[derive(Debug, Deserialize)]
struct FormulaVersions {
    stable: String,
}

fn parse_formula_response(body: &[u8]) -> Result<String, UpdateError> {
    let document: FormulaDocument =
        serde_json::from_slice(body).map_err(|_| UpdateError::ProviderInvalidData)?;
    parse_homebrew_version(&document.versions.stable)?;
    Ok(document.versions.stable)
}

pub trait PackageUpdateProvider: Send + Sync {
    fn prepare(&self) {}

    fn check(
        &self,
        installation: &EngineInstallation,
    ) -> Result<Option<ProviderUpdate>, UpdateError>;
    fn upgrade(&self, update: &ProviderUpdate) -> Result<(), UpdateError>;
    fn cancel(&self) {}
}

pub struct HomebrewUpdateProvider<S, R> {
    brew: PathBuf,
    working_directory: PathBuf,
    formulas: S,
    commands: R,
}

impl<S, R> HomebrewUpdateProvider<S, R> {
    pub fn new(brew: PathBuf, working_directory: PathBuf, formulas: S, commands: R) -> Self {
        Self {
            brew,
            working_directory,
            formulas,
            commands,
        }
    }
}

impl<S, R> PackageUpdateProvider for HomebrewUpdateProvider<S, R>
where
    S: FormulaSource,
    R: UpdateCommandRunner,
{
    fn prepare(&self) {
        self.commands.prepare();
    }

    fn check(
        &self,
        installation: &EngineInstallation,
    ) -> Result<Option<ProviderUpdate>, UpdateError> {
        let formula = formula_for_component(installation.component)?;
        let prefix = self
            .commands
            .run(
                &UpdateCommand::prefix(self.brew.clone(), formula),
                &self.working_directory,
            )?
            .stdout;
        let prefix = PathBuf::from(prefix.trim());
        if !homebrew_owns_binary(&installation.executable, &prefix)? {
            return Err(UpdateError::ProviderMismatch);
        }
        let latest = self.formulas.latest(formula)?;
        if !compare_homebrew_versions(&installation.version, &latest)?.is_lt() {
            return Ok(None);
        }
        Ok(Some(ProviderUpdate {
            component: installation.component,
            current_version: installation.version.clone(),
            latest_version: latest,
            provider: "homebrew".to_string(),
        }))
    }

    fn upgrade(&self, update: &ProviderUpdate) -> Result<(), UpdateError> {
        let formula = formula_for_component(update.component)?;
        self.commands.run(
            &UpdateCommand::upgrade(self.brew.clone(), formula),
            &self.working_directory,
        )?;
        Ok(())
    }

    fn cancel(&self) {
        self.commands.cancel();
    }
}

fn formula_for_component(component: UpdateComponent) -> Result<BrewFormula, UpdateError> {
    match component {
        UpdateComponent::YtDlp => Ok(BrewFormula::YtDlp),
        UpdateComponent::Ffmpeg => Ok(BrewFormula::Ffmpeg),
        UpdateComponent::JiveFetch => Err(UpdateError::ProviderMismatch),
    }
}

pub fn homebrew_owns_binary(executable: &Path, prefix: &Path) -> Result<bool, UpdateError> {
    let executable = fs::canonicalize(executable).map_err(|_| UpdateError::ProviderMismatch)?;
    let prefix = fs::canonicalize(prefix).map_err(|_| UpdateError::ProviderMismatch)?;
    Ok(executable.starts_with(prefix))
}

pub fn discover_homebrew() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from("/opt/homebrew/bin/brew"),
        PathBuf::from("/usr/local/bin/brew"),
    ];
    if let Some(path) = env::var_os("PATH") {
        for candidate in env::split_paths(&path).map(|directory| directory.join("brew")) {
            if !candidates.contains(&candidate) {
                candidates.push(candidate);
            }
        }
    }
    first_existing_file(&candidates)
}

fn first_existing_file(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|candidate| candidate.is_file())
        .cloned()
}

pub fn compare_homebrew_versions(left: &str, right: &str) -> Result<Ordering, UpdateError> {
    Ok(parse_homebrew_version(left)?.cmp(&parse_homebrew_version(right)?))
}

fn parse_homebrew_version(value: &str) -> Result<(Vec<u64>, u64), UpdateError> {
    let (version, revision) = value
        .rsplit_once('_')
        .map_or((value, "0"), |(version, revision)| (version, revision));
    let version = version
        .split('.')
        .map(|part| {
            (!part.is_empty())
                .then(|| part.parse::<u64>().ok())
                .flatten()
                .ok_or(UpdateError::InvalidVersion)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if version.is_empty() {
        return Err(UpdateError::InvalidVersion);
    }
    let revision = revision
        .parse::<u64>()
        .map_err(|_| UpdateError::InvalidVersion)?;
    Ok((version, revision))
}

pub trait ReleaseSource: Send + Sync {
    fn fetch(&self) -> Result<Vec<u8>, String>;
}

#[derive(Debug, Clone)]
pub struct HttpReleaseSource {
    client: Client,
}

impl HttpReleaseSource {
    pub fn new() -> Result<Self, UpdateError> {
        let client = Client::builder()
            .timeout(RELEASE_TIMEOUT)
            .redirect(Policy::custom(reject_redirect))
            .build()
            .map_err(|_| UpdateError::Request)?;
        Ok(Self { client })
    }
}

fn reject_redirect(attempt: Attempt<'_>) -> Action {
    attempt.error("release metadata redirects are not allowed")
}

impl ReleaseSource for HttpReleaseSource {
    fn fetch(&self) -> Result<Vec<u8>, String> {
        let response = self
            .client
            .get(APP_RELEASE_METADATA_URL)
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .map_err(|_| "releaseMetadataRequestFailed".to_string())?;
        let mut body = Vec::with_capacity(RELEASE_BODY_LIMIT);
        response
            .take((RELEASE_BODY_LIMIT + 1) as u64)
            .read_to_end(&mut body)
            .map_err(|_| "releaseMetadataRequestFailed".to_string())?;
        Ok(body)
    }
}

pub struct AppReleaseChecker<S> {
    source: S,
}

pub trait ApplicationUpdateProvider: Send + Sync {
    fn check(&self, current: &str) -> Result<Option<AppRelease>, UpdateError>;
}

impl<S> AppReleaseChecker<S>
where
    S: ReleaseSource,
{
    pub const fn new(source: S) -> Self {
        Self { source }
    }

    pub fn check(&self, current: &str) -> Result<Option<AppRelease>, UpdateError> {
        let body = self.source.fetch().map_err(|_| UpdateError::Request)?;
        if body.len() > RELEASE_BODY_LIMIT {
            return Err(UpdateError::ResponseTooLarge);
        }
        let document: ReleaseDocument =
            serde_json::from_slice(&body).map_err(|_| UpdateError::InvalidMetadata)?;
        if document.schema_version != 1 || document.published_at.trim().is_empty() {
            return Err(UpdateError::InvalidMetadata);
        }
        let current = Version::parse(current).map_err(|_| UpdateError::InvalidVersion)?;
        let latest = Version::parse(&document.version).map_err(|_| UpdateError::InvalidVersion)?;
        if latest <= current {
            return Ok(None);
        }
        Ok(Some(AppRelease {
            release_url: app_release_url(&document.version)?,
            version: document.version,
            published_at: document.published_at,
        }))
    }
}

impl<S> ApplicationUpdateProvider for AppReleaseChecker<S>
where
    S: ReleaseSource,
{
    fn check(&self, current: &str) -> Result<Option<AppRelease>, UpdateError> {
        AppReleaseChecker::check(self, current)
    }
}

pub fn app_release_url(version: &str) -> Result<String, UpdateError> {
    let parsed = Version::parse(version).map_err(|_| UpdateError::InvalidVersion)?;
    if parsed.to_string() != version {
        return Err(UpdateError::InvalidVersion);
    }
    Ok(format!("{APP_RELEASE_PREFIX}{version}"))
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::{
        app_release_url, compare_homebrew_versions, parse_formula_response, AppReleaseChecker,
        BrewFormula, ReleaseDocument, ReleaseSource, UpdateCommand,
    };

    #[cfg(unix)]
    use super::{
        homebrew_owns_binary, CommandResult, EngineInstallation, FormulaSource,
        HomebrewUpdateProvider, PackageUpdateProvider, ProviderUpdate, SystemUpdateCommandRunner,
        UpdateCommandRunner, UpdateComponent, UpdateError,
    };

    struct StaticSource {
        body: Result<Vec<u8>, &'static str>,
    }

    impl ReleaseSource for StaticSource {
        fn fetch(&self) -> Result<Vec<u8>, String> {
            self.body.clone().map_err(str::to_string)
        }
    }

    fn checker(body: &str) -> AppReleaseChecker<StaticSource> {
        AppReleaseChecker::new(StaticSource {
            body: Ok(body.as_bytes().to_vec()),
        })
    }

    #[test]
    fn app_release_accepts_a_strictly_newer_version() {
        let update = checker(
            r#"{"schemaVersion":1,"version":"0.5.0","publishedAt":"2026-12-02T00:00:00Z"}"#,
        )
        .check("0.4.2")
        .unwrap()
        .unwrap();

        assert_eq!(update.version, "0.5.0");
        assert_eq!(
            update.release_url,
            "https://github.com/shurrman/jivefetch/releases/tag/v0.5.0"
        );
    }

    #[test]
    fn app_release_ignores_equal_and_older_versions() {
        for version in ["0.4.2", "0.4.1"] {
            let body = format!(
                r#"{{"schemaVersion":1,"version":"{version}","publishedAt":"2026-12-02T00:00:00Z"}}"#
            );
            assert!(checker(&body).check("0.4.2").unwrap().is_none());
        }
    }

    #[test]
    fn app_release_rejects_bad_schema_version_and_oversized_bodies() {
        let bad_documents = [
            r#"{"schemaVersion":2,"version":"0.5.0","publishedAt":"2026-12-02T00:00:00Z"}"#
                .as_bytes()
                .to_vec(),
            r#"{"schemaVersion":1,"version":"not-a-version","publishedAt":"2026-12-02T00:00:00Z"}"#
                .as_bytes()
                .to_vec(),
            vec![b'x'; 4097],
        ];

        for body in bad_documents {
            let result = AppReleaseChecker::new(StaticSource { body: Ok(body) }).check("0.4.2");
            assert!(result.is_err());
        }
    }

    #[test]
    fn app_release_url_accepts_only_valid_semver() {
        assert!(app_release_url("0.5.0").is_ok());
        assert!(app_release_url("https://example.com/release").is_err());
        assert!(app_release_url("0.5.0/../../other").is_err());
    }

    #[test]
    fn app_release_document_does_not_accept_a_remote_url() {
        let document = serde_json::from_str::<ReleaseDocument>(
            r#"{"schemaVersion":1,"version":"0.5.0","publishedAt":"2026-12-02T00:00:00Z","url":"https://example.com"}"#,
        );
        assert!(document.is_err());
    }

    #[test]
    fn homebrew_version_comparison_understands_formula_revisions() {
        assert!(compare_homebrew_versions("8.1.2", "8.1.2_1")
            .unwrap()
            .is_lt());
        assert!(compare_homebrew_versions("2026.11.23", "2026.12.01")
            .unwrap()
            .is_lt());
        assert!(compare_homebrew_versions("8.1.2_2", "8.1.2_1")
            .unwrap()
            .is_gt());
        assert!(compare_homebrew_versions("latest", "8.1.2").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn homebrew_ownership_uses_canonical_formula_prefix() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let prefix = directory.path().join("Cellar/yt-dlp/2026.11.23");
        let executable = prefix.join("bin/yt-dlp");
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::write(&executable, b"binary").unwrap();
        let opt = directory.path().join("opt/yt-dlp");
        fs::create_dir_all(opt.parent().unwrap()).unwrap();
        symlink(&prefix, &opt).unwrap();
        let linked = opt.join("bin/yt-dlp");

        assert!(homebrew_owns_binary(&linked, &opt).unwrap());
        assert!(!homebrew_owns_binary(&PathBuf::from("/usr/bin/false"), &opt).unwrap());
    }

    #[test]
    fn homebrew_update_commands_are_fixed_and_typed() {
        assert_eq!(
            UpdateCommand::upgrade(PathBuf::from("/opt/homebrew/bin/brew"), BrewFormula::YtDlp)
                .arguments(),
            ["upgrade", "yt-dlp"]
        );
        assert_eq!(
            UpdateCommand::upgrade(PathBuf::from("/usr/local/bin/brew"), BrewFormula::Ffmpeg)
                .arguments(),
            ["upgrade", "ffmpeg"]
        );
    }

    #[test]
    fn formula_response_reads_only_the_stable_version() {
        assert_eq!(
            parse_formula_response(br#"{"versions":{"stable":"8.1.2_1"},"name":"ffmpeg"}"#)
                .unwrap(),
            "8.1.2_1"
        );
        assert!(parse_formula_response(br#"{"versions":{"stable":"latest"}}"#).is_err());
    }

    #[cfg(unix)]
    struct StaticFormulaSource(&'static str);

    #[cfg(unix)]
    impl FormulaSource for StaticFormulaSource {
        fn latest(&self, _formula: BrewFormula) -> Result<String, UpdateError> {
            Ok(self.0.to_string())
        }
    }

    #[cfg(unix)]
    struct PrefixRunner(PathBuf);

    #[cfg(unix)]
    impl UpdateCommandRunner for PrefixRunner {
        fn run(
            &self,
            command: &UpdateCommand,
            _working_directory: &std::path::Path,
        ) -> Result<CommandResult, UpdateError> {
            if command.arguments().first() == Some(&"--prefix") {
                Ok(CommandResult {
                    stdout: self.0.to_string_lossy().into_owned(),
                    stderr: String::new(),
                })
            } else {
                Ok(CommandResult {
                    stdout: String::new(),
                    stderr: String::new(),
                })
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn homebrew_provider_offers_only_owned_newer_formulae() {
        let directory = tempfile::tempdir().unwrap();
        let prefix = directory.path().join("Cellar/ffmpeg/8.1.2");
        let executable = prefix.join("bin/ffmpeg");
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::write(&executable, b"binary").unwrap();
        let provider = HomebrewUpdateProvider::new(
            PathBuf::from("/opt/homebrew/bin/brew"),
            directory.path().to_path_buf(),
            StaticFormulaSource("8.1.3"),
            PrefixRunner(prefix),
        );

        let update = provider
            .check(&EngineInstallation {
                component: UpdateComponent::Ffmpeg,
                executable,
                version: "8.1.2".to_string(),
            })
            .unwrap();

        assert_eq!(
            update,
            Some(ProviderUpdate {
                component: UpdateComponent::Ffmpeg,
                current_version: "8.1.2".to_string(),
                latest_version: "8.1.3".to_string(),
                provider: "homebrew".to_string(),
            })
        );
    }

    #[test]
    fn brew_discovery_selects_only_an_existing_candidate() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing-brew");
        let present = directory.path().join("brew");
        fs::write(&present, b"binary").unwrap();

        assert_eq!(
            super::first_existing_file(&[missing, present.clone()]),
            Some(present)
        );
    }

    #[cfg(unix)]
    #[test]
    fn system_update_runner_bounds_output_and_times_out_owned_processes() {
        let runner = SystemUpdateCommandRunner::default();
        let output_command = UpdateCommand {
            executable: PathBuf::from("/bin/sh"),
            arguments: vec![
                "-c".to_string(),
                "printf '%070000d' 0; printf '%070000d' 0 >&2".to_string(),
            ],
            environment: Vec::new(),
            timeout: std::time::Duration::from_secs(2),
        };
        let output = runner
            .run(&output_command, std::path::Path::new("/tmp"))
            .unwrap();
        assert!(output.stdout.len() <= 64 * 1024);
        assert!(output.stderr.len() <= 64 * 1024);

        let timeout_command = UpdateCommand {
            executable: PathBuf::from("/bin/sh"),
            arguments: vec!["-c".to_string(), "sleep 5".to_string()],
            environment: Vec::new(),
            timeout: std::time::Duration::from_millis(50),
        };
        assert!(matches!(
            runner.run(&timeout_command, std::path::Path::new("/tmp")),
            Err(UpdateError::ProviderTimedOut)
        ));

        runner.cancel();
        assert!(matches!(
            runner.run(&output_command, std::path::Path::new("/tmp")),
            Err(UpdateError::ProviderFailed)
        ));
        runner.prepare();
        assert!(runner
            .run(&output_command, std::path::Path::new("/tmp"))
            .is_ok());
    }
}
