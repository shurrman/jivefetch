use std::{io::Read, time::Duration};

use reqwest::{
    blocking::Client,
    redirect::{Action, Attempt, Policy},
};
use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const APP_RELEASE_METADATA_URL: &str = "https://shurrman.github.io/jivefetch/latest.json";
const APP_RELEASE_PREFIX: &str = "https://github.com/shurrman/jivefetch/releases/tag/v";
const RELEASE_BODY_LIMIT: usize = 4 * 1024;
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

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
    #[error("release metadata request failed")]
    Request,
    #[error("release metadata is too large")]
    ResponseTooLarge,
    #[error("release metadata is invalid")]
    InvalidMetadata,
    #[error("release version is invalid")]
    InvalidVersion,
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

pub fn app_release_url(version: &str) -> Result<String, UpdateError> {
    let parsed = Version::parse(version).map_err(|_| UpdateError::InvalidVersion)?;
    if parsed.to_string() != version {
        return Err(UpdateError::InvalidVersion);
    }
    Ok(format!("{APP_RELEASE_PREFIX}{version}"))
}

#[cfg(test)]
mod tests {
    use super::{app_release_url, AppReleaseChecker, ReleaseDocument, ReleaseSource};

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
}
