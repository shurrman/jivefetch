use std::{fs, path::PathBuf};

use tauri::{AppHandle, Manager, State};
use url::Url;

pub mod artifacts;
pub mod diagnostics;
pub mod engine;
pub mod error;
pub mod model;
pub mod process_supervisor;
pub mod scheduler;
pub mod storage;
pub mod update;

use error::{InputError, UserFacingError};
use model::{AppSettings, EngineStatus, MediaProbe, QueueTask};
use scheduler::SchedulerRuntime;
use update::{app_release_url, ComponentUpdate, UpdateComponent, UpdateError, UpdateStatus};

const DATABASE_FILE: &str = "jivefetch.sqlite3";
const OUTPUT_DIRECTORY: &str = "JiveFetch";

fn error_code(error: impl UserFacingError) -> String {
    error.user_code().as_str().to_string()
}

fn validate_url(value: &str) -> Result<String, InputError> {
    let trimmed = value.trim();
    let parsed = Url::parse(trimmed).map_err(|_| InputError::InvalidUrl)?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(InputError::UnsupportedScheme);
    }
    if parsed.host_str().is_none() {
        return Err(InputError::MissingHost);
    }
    Ok(trimmed.to_string())
}

fn validate_format_selector(value: Option<String>) -> Result<Option<String>, InputError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty()
        || value.len() > 256
        || value.starts_with('-')
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._+-/*".contains(character))
    {
        return Err(InputError::InvalidFormatSelection);
    }
    Ok(Some(value.to_string()))
}

fn update_component_from_command(value: &str) -> Result<UpdateComponent, UpdateError> {
    match value {
        "ytDlp" => Ok(UpdateComponent::YtDlp),
        "ffmpeg" => Ok(UpdateComponent::Ffmpeg),
        _ => Err(UpdateError::ProviderMismatch),
    }
}

fn release_url_for_version(version: &str) -> Result<String, UpdateError> {
    app_release_url(version)
}

#[tauri::command]
fn list_tasks(runtime: State<'_, SchedulerRuntime>) -> Result<Vec<QueueTask>, String> {
    runtime.list_tasks().map_err(error_code)
}

#[tauri::command]
fn engine_status(runtime: State<'_, SchedulerRuntime>) -> EngineStatus {
    runtime.engine_status()
}

#[tauri::command]
async fn check_updates(runtime: State<'_, SchedulerRuntime>) -> Result<UpdateStatus, String> {
    let runtime = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || runtime.check_updates())
        .await
        .map_err(|_| error::UserErrorCode::Scheduler.as_str().to_string())
}

#[tauri::command]
async fn update_engine(
    component: String,
    runtime: State<'_, SchedulerRuntime>,
) -> Result<ComponentUpdate, String> {
    let component = update_component_from_command(&component).map_err(error_code)?;
    let runtime = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || runtime.update_engine(component))
        .await
        .map_err(|_| error::UserErrorCode::Scheduler.as_str().to_string())?
        .map_err(error_code)
}

#[tauri::command]
fn open_app_release(version: String) -> Result<(), String> {
    let url = release_url_for_version(&version).map_err(error_code)?;
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|open_error| {
        tracing::error!(
            error_code = %error::UserErrorCode::UpdateFailed,
            reason = %open_error,
            "application release could not be opened"
        );
        error::UserErrorCode::UpdateFailed.as_str().to_string()
    })
}

#[tauri::command]
fn restart_application(app: AppHandle) {
    app.request_restart();
}

#[tauri::command]
fn get_settings(runtime: State<'_, SchedulerRuntime>) -> Result<AppSettings, String> {
    runtime.settings().map_err(error_code)
}

#[tauri::command]
fn update_settings(
    settings: AppSettings,
    runtime: State<'_, SchedulerRuntime>,
) -> Result<AppSettings, String> {
    runtime.update_settings(settings).map_err(error_code)
}

#[tauri::command]
async fn probe_url(
    url: String,
    runtime: State<'_, SchedulerRuntime>,
) -> Result<MediaProbe, String> {
    let url = validate_url(&url).map_err(error_code)?;
    let runtime = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || runtime.probe_formats(&url))
        .await
        .map_err(|_| error::UserErrorCode::Scheduler.as_str().to_string())?
        .map_err(error_code)
}

#[tauri::command]
fn add_task(
    url: String,
    format_selector: Option<String>,
    runtime: State<'_, SchedulerRuntime>,
) -> Result<QueueTask, String> {
    let format_selector = validate_format_selector(format_selector).map_err(error_code)?;
    runtime
        .add_task(
            &validate_url(&url).map_err(error_code)?,
            format_selector.as_deref(),
        )
        .map_err(error_code)
}

#[tauri::command]
fn task_action(
    task_id: String,
    action: String,
    expected_revision: i64,
    runtime: State<'_, SchedulerRuntime>,
) -> Result<QueueTask, String> {
    runtime
        .task_action(&task_id, &action, expected_revision)
        .map_err(error_code)
}

#[tauri::command]
async fn remove_task(
    task_id: String,
    expected_revision: i64,
    delete_files: bool,
    runtime: State<'_, SchedulerRuntime>,
) -> Result<(), String> {
    let runtime = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        runtime.remove_task(&task_id, expected_revision, delete_files)
    })
    .await
    .map_err(|_| error::UserErrorCode::Scheduler.as_str().to_string())?
    .map_err(error_code)
}

#[tauri::command]
fn open_output(task_id: String, runtime: State<'_, SchedulerRuntime>) -> Result<(), String> {
    let path = runtime
        .completed_output_path(&task_id)
        .map_err(error_code)?;
    tauri_plugin_opener::open_path(path, None::<&str>).map_err(|error| {
        tracing::error!(
            task_id,
            error_code = %error::UserErrorCode::OpenOutputFailed,
            reason = %error,
            "completed output could not be opened"
        );
        error::UserErrorCode::OpenOutputFailed.as_str().to_string()
    })
}

fn runtime_paths(
    app: &tauri::App,
) -> Result<(PathBuf, PathBuf, PathBuf), Box<dyn std::error::Error>> {
    let app_data = app.path().app_data_dir()?;
    fs::create_dir_all(&app_data)?;
    let output_directory = app.path().download_dir()?.join(OUTPUT_DIRECTORY);
    Ok((
        app_data.clone(),
        app_data.join(DATABASE_FILE),
        output_directory,
    ))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let (app_data, database_path, output_directory) = runtime_paths(app)?;
            diagnostics::init(&app_data)?;
            tracing::info!(version = env!("CARGO_PKG_VERSION"), "application starting");
            let runtime = SchedulerRuntime::new(database_path, output_directory)
                .map_err(std::io::Error::other)?;
            runtime.kick();
            app.manage(runtime);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_tasks,
            engine_status,
            check_updates,
            update_engine,
            open_app_release,
            restart_application,
            get_settings,
            update_settings,
            probe_url,
            add_task,
            task_action,
            remove_task,
            open_output
        ])
        .build(tauri::generate_context!())
        .expect("error while building JiveFetch");

    app.run(|app_handle, event| {
        if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
            app_handle.state::<SchedulerRuntime>().shutdown();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        release_url_for_version, update_component_from_command, validate_format_selector,
        validate_url,
    };
    use crate::update::UpdateComponent;

    #[test]
    fn accepts_http_urls_and_rejects_shell_like_input() {
        assert_eq!(
            validate_url(" https://example.com/video?id=1 ").unwrap(),
            "https://example.com/video?id=1"
        );
        assert!(validate_url("file:///etc/passwd").is_err());
        assert!(validate_url("https://example.com; touch /tmp/nope").is_err());
        assert!(validate_url("not a url").is_err());
    }

    #[test]
    fn accepts_only_bounded_typed_format_selectors() {
        assert_eq!(validate_format_selector(None).unwrap(), None);
        assert_eq!(
            validate_format_selector(Some("137+bestaudio/137/best".to_string())).unwrap(),
            Some("137+bestaudio/137/best".to_string())
        );
        assert!(validate_format_selector(Some("--exec=touch".to_string())).is_err());
        assert!(validate_format_selector(Some("best[height>720]".to_string())).is_err());
    }

    #[test]
    fn update_commands_accept_only_supported_engine_components() {
        assert_eq!(
            update_component_from_command("ytDlp").unwrap(),
            UpdateComponent::YtDlp
        );
        assert_eq!(
            update_component_from_command("ffmpeg").unwrap(),
            UpdateComponent::Ffmpeg
        );
        assert!(update_component_from_command("jiveFetch").is_err());
        assert!(update_component_from_command("brew upgrade ffmpeg").is_err());
    }

    #[test]
    fn release_opening_constructs_only_the_fixed_github_url() {
        assert_eq!(
            release_url_for_version("0.5.0").unwrap(),
            "https://github.com/shurrman/jivefetch/releases/tag/v0.5.0"
        );
        assert!(release_url_for_version("https://example.com/release").is_err());
        assert!(release_url_for_version("0.5.0/../../settings").is_err());
    }
}
