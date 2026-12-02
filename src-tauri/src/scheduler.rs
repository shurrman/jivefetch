use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        mpsc::{self, Sender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    artifacts,
    engine::{
        parse_engine_line, verified_output_file, BinaryDiscovery, EngineEvent, EngineExecutor,
        EngineFailureClassifier, YtDlpExecutor,
    },
    error::{SchedulerError, StorageError, UserErrorCode, UserFacingError},
    model::{AppSettings, AttemptReservation, ControlIntent, EngineStatus, MediaProbe, QueueTask},
    process_supervisor::{OwnedProcess, ProcessLine, ProcessSpawner, SystemProcessSpawner},
    storage,
    update::{
        compare_homebrew_versions, discover_homebrew, AppReleaseChecker, ApplicationUpdateProvider,
        ComponentUpdate, HomebrewUpdateProvider, HttpFormulaSource, HttpReleaseSource,
        PackageUpdateProvider, SystemUpdateCommandRunner, UpdateComponent, UpdateError,
        UpdateState, UpdateStatus,
    },
};

const STOP_GRACE: Duration = Duration::from_secs(3);

#[derive(Default)]
struct MaintenanceState {
    blocked: bool,
    engine_users: usize,
}

#[derive(Default)]
struct MaintenanceBarrier {
    state: Mutex<MaintenanceState>,
}

struct EngineUseLease {
    barrier: Arc<MaintenanceBarrier>,
}

struct MaintenanceLease {
    barrier: Arc<MaintenanceBarrier>,
}

impl MaintenanceBarrier {
    fn enter_engine_use(self: &Arc<Self>) -> Result<EngineUseLease, UpdateError> {
        let mut state = self.state.lock().map_err(|_| UpdateError::ProviderFailed)?;
        if state.blocked {
            return Err(UpdateError::Busy);
        }
        state.engine_users += 1;
        Ok(EngineUseLease {
            barrier: self.clone(),
        })
    }

    fn begin_maintenance(
        self: &Arc<Self>,
        active_processes: usize,
    ) -> Result<MaintenanceLease, UpdateError> {
        let mut state = self.state.lock().map_err(|_| UpdateError::ProviderFailed)?;
        if state.blocked || state.engine_users > 0 || active_processes > 0 {
            return Err(UpdateError::Busy);
        }
        state.blocked = true;
        Ok(MaintenanceLease {
            barrier: self.clone(),
        })
    }
}

impl Drop for EngineUseLease {
    fn drop(&mut self) {
        if let Ok(mut state) = self.barrier.state.lock() {
            state.engine_users = state.engine_users.saturating_sub(1);
        }
    }
}

impl Drop for MaintenanceLease {
    fn drop(&mut self) {
        if let Ok(mut state) = self.barrier.state.lock() {
            state.blocked = false;
        }
    }
}

#[derive(Clone)]
pub struct SchedulerRuntime {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    database_path: PathBuf,
    engines: Arc<dyn EngineExecutor>,
    process_spawner: Arc<dyn ProcessSpawner>,
    settings: Mutex<AppSettings>,
    database_writer: Mutex<()>,
    dispatcher: Mutex<()>,
    active: Mutex<HashMap<String, Sender<ControlIntent>>>,
    maintenance: Arc<MaintenanceBarrier>,
    update_operation: Mutex<()>,
    shutting_down: AtomicBool,
    app_updates: Option<Arc<dyn ApplicationUpdateProvider>>,
    package_updates: Option<Arc<dyn PackageUpdateProvider>>,
}

impl SchedulerRuntime {
    pub fn new(database_path: PathBuf, output_directory: PathBuf) -> Result<Self, SchedulerError> {
        let working_directory = engine_probe_directory(&database_path);
        let discovery = BinaryDiscovery::new(working_directory.clone());
        let app_updates = HttpReleaseSource::new().ok().map(|source| {
            Arc::new(AppReleaseChecker::new(source)) as Arc<dyn ApplicationUpdateProvider>
        });
        let package_updates = discover_homebrew().and_then(|brew| {
            HttpFormulaSource::new().ok().map(|formulas| {
                Arc::new(HomebrewUpdateProvider::new(
                    brew,
                    working_directory,
                    formulas,
                    SystemUpdateCommandRunner::default(),
                )) as Arc<dyn PackageUpdateProvider>
            })
        });
        Self::new_with_update_dependencies(
            database_path,
            output_directory,
            Arc::new(YtDlpExecutor::from_discovery(discovery)),
            Arc::new(SystemProcessSpawner),
            app_updates,
            package_updates,
        )
    }

    #[cfg(test)]
    fn new_with_dependencies(
        database_path: PathBuf,
        output_directory: PathBuf,
        engines: Arc<dyn EngineExecutor>,
        process_spawner: Arc<dyn ProcessSpawner>,
    ) -> Result<Self, SchedulerError> {
        Self::new_with_update_dependencies(
            database_path,
            output_directory,
            engines,
            process_spawner,
            None,
            None,
        )
    }

    fn new_with_update_dependencies(
        database_path: PathBuf,
        output_directory: PathBuf,
        engines: Arc<dyn EngineExecutor>,
        process_spawner: Arc<dyn ProcessSpawner>,
        app_updates: Option<Arc<dyn ApplicationUpdateProvider>>,
        package_updates: Option<Arc<dyn PackageUpdateProvider>>,
    ) -> Result<Self, SchedulerError> {
        let connection = storage::open_database(&database_path)?;
        storage::recover_interrupted(&connection)?;
        let settings = storage::load_settings(&connection, &output_directory)?;
        settings.validate()?;
        let configured_output = PathBuf::from(&settings.output_directory);
        fs::create_dir_all(&configured_output).map_err(SchedulerError::OutputDirectory)?;
        reconcile_completed_output_sizes(&connection, &configured_output)?;
        tracing::info!(
            concurrency = settings.concurrency,
            speed_limit_configured = settings.speed_limit_bytes_per_second.is_some(),
            browser_cookies_configured = settings.browser_for_cookies.is_some(),
            "scheduler initialized"
        );
        Ok(Self {
            inner: Arc::new(RuntimeInner {
                database_path,
                engines,
                process_spawner,
                settings: Mutex::new(settings),
                database_writer: Mutex::new(()),
                dispatcher: Mutex::new(()),
                active: Mutex::new(HashMap::new()),
                maintenance: Arc::new(MaintenanceBarrier::default()),
                update_operation: Mutex::new(()),
                shutting_down: AtomicBool::new(false),
                app_updates,
                package_updates,
            }),
        })
    }

    pub fn engine_status(&self) -> EngineStatus {
        self.inner.engines.status()
    }

    pub fn check_updates(&self) -> UpdateStatus {
        let _update_operation = match self.inner.update_operation.lock() {
            Ok(operation) => operation,
            Err(_) => return self.failed_update_status(&UpdateError::ProviderFailed),
        };
        if self.inner.shutting_down.load(AtomicOrdering::SeqCst) {
            return self.failed_update_status(&UpdateError::Busy);
        }
        let engines = self.engine_status();
        let app = match &self.inner.app_updates {
            Some(provider) => match provider.check(&engines.app_version) {
                Ok(Some(release)) => ComponentUpdate {
                    component: UpdateComponent::JiveFetch,
                    state: UpdateState::Available,
                    current_version: Some(engines.app_version.clone()),
                    latest_version: Some(release.version),
                    provider: Some("github".to_string()),
                    can_auto_update: false,
                    error_code: None,
                },
                Ok(None) => current_update(UpdateComponent::JiveFetch, engines.app_version.clone()),
                Err(error) => failed_update(
                    UpdateComponent::JiveFetch,
                    Some(engines.app_version.clone()),
                    &error,
                ),
            },
            None => unavailable_update(
                UpdateComponent::JiveFetch,
                Some(engines.app_version.clone()),
            ),
        };

        let installations = self.inner.engines.installations();
        let yt_dlp = self.check_engine_update(
            UpdateComponent::YtDlp,
            engines.yt_dlp.version.clone(),
            &installations,
        );
        let ffmpeg = self.check_engine_update(
            UpdateComponent::Ffmpeg,
            engines.ffmpeg.version.clone(),
            &installations,
        );
        UpdateStatus {
            app,
            yt_dlp,
            ffmpeg,
        }
    }

    fn failed_update_status(&self, error: &UpdateError) -> UpdateStatus {
        let engines = self.engine_status();
        UpdateStatus {
            app: failed_update(UpdateComponent::JiveFetch, Some(engines.app_version), error),
            yt_dlp: failed_update(UpdateComponent::YtDlp, engines.yt_dlp.version, error),
            ffmpeg: failed_update(UpdateComponent::Ffmpeg, engines.ffmpeg.version, error),
        }
    }

    fn check_engine_update(
        &self,
        component: UpdateComponent,
        current_version: Option<String>,
        installations: &[crate::update::EngineInstallation],
    ) -> ComponentUpdate {
        if self.inner.shutting_down.load(AtomicOrdering::SeqCst) {
            return failed_update(component, current_version, &UpdateError::Busy);
        }
        let Some(installation) = installations
            .iter()
            .find(|installation| installation.component == component)
        else {
            return unavailable_update(component, current_version);
        };
        let Some(provider) = &self.inner.package_updates else {
            return unavailable_update(component, current_version);
        };
        match provider.check(installation) {
            Ok(Some(update)) => ComponentUpdate {
                component,
                state: UpdateState::Available,
                current_version: Some(update.current_version),
                latest_version: Some(update.latest_version),
                provider: Some(update.provider),
                can_auto_update: true,
                error_code: None,
            },
            Ok(None) => current_update(component, installation.version.clone()),
            Err(error) => failed_update(component, current_version, &error),
        }
    }

    pub fn update_engine(
        &self,
        component: UpdateComponent,
    ) -> Result<ComponentUpdate, SchedulerError> {
        let _update_operation = self
            .inner
            .update_operation
            .lock()
            .map_err(|_| SchedulerError::StatePoisoned)?;
        if self.inner.shutting_down.load(AtomicOrdering::SeqCst) {
            return Err(UpdateError::Busy.into());
        }
        if component == UpdateComponent::JiveFetch {
            return Err(UpdateError::ProviderMismatch.into());
        }
        let active_count = self
            .inner
            .active
            .lock()
            .map_err(|_| SchedulerError::StatePoisoned)?
            .len();
        let maintenance = self.inner.maintenance.begin_maintenance(active_count)?;
        if let Some(provider) = &self.inner.package_updates {
            provider.prepare();
            if self.inner.shutting_down.load(AtomicOrdering::SeqCst) {
                provider.cancel();
                return Err(UpdateError::Busy.into());
            }
        }
        let result = (|| {
            let provider = self
                .inner
                .package_updates
                .as_ref()
                .ok_or(UpdateError::ProviderUnavailable)?;
            let installation = self
                .inner
                .engines
                .installations()
                .into_iter()
                .find(|installation| installation.component == component)
                .ok_or(UpdateError::ProviderUnavailable)?;
            let Some(update) = provider.check(&installation)? else {
                return Ok(current_update(component, installation.version));
            };
            let upgrade_result = provider.upgrade(&update);
            let refreshed = self.inner.engines.refresh();
            let refreshed_version = match component {
                UpdateComponent::YtDlp => refreshed.yt_dlp.version,
                UpdateComponent::Ffmpeg => refreshed.ffmpeg.version,
                UpdateComponent::JiveFetch => None,
            };
            if let Some(refreshed_version) = refreshed_version {
                if !compare_homebrew_versions(&refreshed_version, &update.latest_version)?.is_lt() {
                    return Ok(ComponentUpdate {
                        component,
                        state: UpdateState::Updated,
                        current_version: Some(refreshed_version.clone()),
                        latest_version: Some(refreshed_version),
                        provider: Some(update.provider),
                        can_auto_update: false,
                        error_code: None,
                    });
                }
            }
            upgrade_result?;
            Err(UpdateError::ProviderFailed.into())
        })();
        drop(maintenance);
        self.kick();
        result
    }

    pub fn cancel_update(&self) {
        if let Some(provider) = &self.inner.package_updates {
            provider.cancel();
        }
    }

    pub fn settings(&self) -> Result<AppSettings, SchedulerError> {
        self.inner
            .settings
            .lock()
            .map(|settings| settings.clone())
            .map_err(|_| SchedulerError::StatePoisoned)
    }

    pub fn update_settings(
        &self,
        mut settings: AppSettings,
    ) -> Result<AppSettings, SchedulerError> {
        settings.output_directory = settings.output_directory.trim().to_string();
        settings.validate()?;
        fs::create_dir_all(&settings.output_directory).map_err(SchedulerError::OutputDirectory)?;
        self.with_database_mut(|connection| storage::save_settings(connection, &settings))?;
        *self
            .inner
            .settings
            .lock()
            .map_err(|_| SchedulerError::StatePoisoned)? = settings.clone();
        tracing::info!(
            concurrency = settings.concurrency,
            speed_limit_configured = settings.speed_limit_bytes_per_second.is_some(),
            browser_cookies_configured = settings.browser_for_cookies.is_some(),
            "settings updated"
        );
        self.kick();
        Ok(settings)
    }

    pub fn list_tasks(&self) -> Result<Vec<QueueTask>, SchedulerError> {
        let output_directory = PathBuf::from(self.settings()?.output_directory);
        let mut tasks = self.with_database(storage::list_tasks)?;
        for task in &mut tasks {
            task.output_available = task.state == "completed"
                && task.output_path.as_deref().is_some_and(|path| {
                    verified_output_file(Path::new(path), &output_directory).is_some()
                });
        }
        Ok(tasks)
    }

    pub fn completed_output_path(&self, task_id: &str) -> Result<PathBuf, SchedulerError> {
        let output_directory = PathBuf::from(self.settings()?.output_directory);
        let task = self.with_database(|connection| storage::load_task(connection, task_id))?;
        if task.state != "completed" {
            return Err(StorageError::OutputMissing.into());
        }
        let stored_path = task
            .output_path
            .as_deref()
            .ok_or(StorageError::OutputMissing)?;
        let (path, _) = verified_output_file(Path::new(stored_path), &output_directory)
            .ok_or(StorageError::OutputMissing)?;
        Ok(PathBuf::from(path))
    }

    pub fn probe_formats(&self, url: &str) -> Result<MediaProbe, SchedulerError> {
        let _engine_use = self.inner.maintenance.enter_engine_use()?;
        let settings = self.settings()?;
        Ok(self.inner.engines.probe_formats(
            url,
            Path::new(&settings.output_directory),
            settings.browser_cookie_source()?,
        )?)
    }

    pub fn add_task(
        &self,
        url: &str,
        format_selector: Option<&str>,
    ) -> Result<QueueTask, SchedulerError> {
        let task = self.with_database(|connection| {
            storage::insert_task_with_format(connection, url, format_selector)
        })?;
        tracing::info!(task_id = %task.id, "task enqueued");
        self.kick();
        Ok(task)
    }

    pub fn task_action(
        &self,
        task_id: &str,
        action: &str,
        expected_revision: i64,
    ) -> Result<QueueTask, SchedulerError> {
        let outcome = self.with_database_mut(|connection| {
            storage::apply_action(connection, task_id, action, expected_revision)
        })?;

        let mut task = outcome.task;
        if let Some(control) = outcome.control {
            let sender = self
                .inner
                .active
                .lock()
                .map_err(|_| SchedulerError::StatePoisoned)?
                .get(task_id)
                .cloned();
            if sender.is_none_or(|sender| sender.send(control).is_err()) {
                task = self.with_database_mut(|connection| {
                    storage::settle_orphaned_control(connection, task_id, control)
                })?;
            }
        }
        if outcome.should_dispatch {
            self.kick();
        }
        tracing::info!(task_id, action, state = %task.state, "task action applied");
        Ok(task)
    }

    pub fn remove_task(
        &self,
        task_id: &str,
        expected_revision: i64,
        delete_files: bool,
    ) -> Result<(), SchedulerError> {
        let configured_output_directory = PathBuf::from(self.settings()?.output_directory);
        let _writer = self
            .inner
            .database_writer
            .lock()
            .map_err(|_| SchedulerError::StatePoisoned)?;
        let connection = storage::open_database(&self.inner.database_path)?;
        let target = storage::removal_target(&connection, task_id, expected_revision)?;
        let output_directory = target
            .artifact_root
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or(configured_output_directory);
        let removed_files = if delete_files {
            artifacts::remove_task_files(&output_directory, &target)
                .map_err(SchedulerError::ArtifactDeletion)?
        } else {
            0
        };
        storage::remove_task(&connection, task_id, expected_revision)?;
        tracing::info!(task_id, delete_files, removed_files, "task removed");
        Ok(())
    }

    pub fn kick(&self) {
        if self.inner.shutting_down.load(AtomicOrdering::SeqCst) {
            return;
        }
        let runtime = self.clone();
        thread::spawn(move || runtime.dispatch_available());
    }

    pub fn shutdown(&self) {
        if self.inner.shutting_down.swap(true, AtomicOrdering::SeqCst) {
            return;
        }
        self.cancel_update();
        let controls = match self.with_database_mut(storage::prepare_shutdown) {
            Ok(controls) => controls,
            Err(_) => {
                tracing::error!("failed to prepare task storage during shutdown");
                Vec::new()
            }
        };
        for (task_id, intent) in controls {
            let sender = self
                .inner
                .active
                .lock()
                .ok()
                .and_then(|active| active.get(&task_id).cloned());
            if sender.is_none_or(|sender| sender.send(intent).is_err()) {
                let _ = self.with_database_mut(|connection| {
                    storage::settle_orphaned_control(connection, &task_id, intent)
                });
            }
        }

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            self.cancel_update();
            let downloads_finished = self
                .inner
                .active
                .lock()
                .map(|active| active.is_empty())
                .unwrap_or(true);
            let update_finished = match self.inner.update_operation.try_lock() {
                Ok(_operation) => true,
                Err(std::sync::TryLockError::Poisoned(_)) => true,
                Err(std::sync::TryLockError::WouldBlock) => false,
            };
            if downloads_finished && update_finished {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn dispatch_available(&self) {
        let Ok(_dispatch_guard) = self.inner.dispatcher.try_lock() else {
            return;
        };
        loop {
            let _engine_use = match self.inner.maintenance.enter_engine_use() {
                Ok(lease) => lease,
                Err(_) => return,
            };
            let active_count = match self.inner.active.lock() {
                Ok(active) => active.len(),
                Err(_) => return,
            };
            let concurrency = match self.settings() {
                Ok(settings) => settings.concurrency,
                Err(_) => return,
            };
            if active_count >= concurrency {
                return;
            }

            let reservation = match self.with_database_mut(storage::reserve_next_attempt) {
                Ok(Some(reservation)) => reservation,
                Ok(None) => return,
                Err(error) => {
                    tracing::error!(error_code = %error.user_code(), "task reservation failed");
                    return;
                }
            };
            tracing::info!(
                task_id = %reservation.task_id,
                attempt_id = %reservation.attempt_id,
                "attempt reserved"
            );
            let (control_sender, control_receiver) = mpsc::channel();
            if let Ok(mut active) = self.inner.active.lock() {
                active.insert(reservation.task_id.clone(), control_sender);
            } else {
                let _ = self.with_database_mut(|connection| {
                    storage::fail_reservation(connection, &reservation, UserErrorCode::Scheduler)
                });
                return;
            }

            let runtime = self.clone();
            thread::spawn(move || {
                run_attempt(&runtime, &reservation, control_receiver);
                if let Ok(mut active) = runtime.inner.active.lock() {
                    active.remove(&reservation.task_id);
                }
                runtime.kick();
            });
        }
    }

    fn with_database<T>(
        &self,
        operation: impl FnOnce(&rusqlite::Connection) -> Result<T, StorageError>,
    ) -> Result<T, SchedulerError> {
        let _writer = self
            .inner
            .database_writer
            .lock()
            .map_err(|_| SchedulerError::StatePoisoned)?;
        let connection = storage::open_database(&self.inner.database_path)?;
        Ok(operation(&connection)?)
    }

    fn with_database_mut<T>(
        &self,
        operation: impl FnOnce(&mut rusqlite::Connection) -> Result<T, StorageError>,
    ) -> Result<T, SchedulerError> {
        let _writer = self
            .inner
            .database_writer
            .lock()
            .map_err(|_| SchedulerError::StatePoisoned)?;
        let mut connection = storage::open_database(&self.inner.database_path)?;
        Ok(operation(&mut connection)?)
    }
}

fn current_update(component: UpdateComponent, version: String) -> ComponentUpdate {
    ComponentUpdate {
        component,
        state: UpdateState::Current,
        current_version: Some(version.clone()),
        latest_version: Some(version),
        provider: None,
        can_auto_update: false,
        error_code: None,
    }
}

fn unavailable_update(
    component: UpdateComponent,
    current_version: Option<String>,
) -> ComponentUpdate {
    ComponentUpdate {
        component,
        state: UpdateState::Unavailable,
        current_version,
        latest_version: None,
        provider: None,
        can_auto_update: false,
        error_code: Some(UserErrorCode::UpdateUnavailable.as_str().to_string()),
    }
}

fn failed_update(
    component: UpdateComponent,
    current_version: Option<String>,
    error: &UpdateError,
) -> ComponentUpdate {
    ComponentUpdate {
        component,
        state: UpdateState::Error,
        current_version,
        latest_version: None,
        provider: None,
        can_auto_update: false,
        error_code: Some(error.user_code().as_str().to_string()),
    }
}

fn run_attempt(
    runtime: &SchedulerRuntime,
    reservation: &AttemptReservation,
    control_receiver: mpsc::Receiver<ControlIntent>,
) {
    let settings = match runtime.settings() {
        Ok(settings) => settings,
        Err(error) => {
            tracing::error!(
                task_id = %reservation.task_id,
                attempt_id = %reservation.attempt_id,
                error_code = %error.user_code(),
                "attempt could not read settings"
            );
            let _ = runtime.with_database_mut(|connection| {
                storage::fail_reservation(connection, reservation, UserErrorCode::Scheduler)
            });
            return;
        }
    };
    let output_directory = reservation
        .artifact_root
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&settings.output_directory));
    let speed_limit = per_attempt_speed_limit(&settings);
    let browser_for_cookies = match settings.browser_cookie_source() {
        Ok(source) => source,
        Err(error) => {
            let code = error.user_code();
            tracing::error!(
                task_id = %reservation.task_id,
                attempt_id = %reservation.attempt_id,
                error_code = %code,
                "attempt has invalid cookie settings"
            );
            let _ = runtime.with_database_mut(|connection| {
                storage::fail_reservation(connection, reservation, code)
            });
            return;
        }
    };
    let plan = match runtime.inner.engines.download_plan(
        &reservation.url,
        &output_directory,
        speed_limit,
        browser_for_cookies,
        reservation.format_selector.as_deref(),
        reservation.artifact_key.as_deref(),
    ) {
        Ok(plan) => plan,
        Err(error) => {
            let code = error.user_code();
            tracing::error!(
                task_id = %reservation.task_id,
                attempt_id = %reservation.attempt_id,
                error_code = %code,
                "engine plan rejected"
            );
            let _ = runtime.with_database_mut(|connection| {
                storage::fail_reservation(connection, reservation, code)
            });
            return;
        }
    };

    let mut process = match runtime.inner.process_spawner.spawn(
        &plan.executable,
        &plan.args,
        &plan.working_directory,
    ) {
        Ok(process) => process,
        Err(_) => {
            tracing::error!(
                task_id = %reservation.task_id,
                attempt_id = %reservation.attempt_id,
                error_code = %UserErrorCode::EngineSpawnFailed,
                "engine spawn failed"
            );
            let _ = runtime.with_database_mut(|connection| {
                storage::fail_reservation(connection, reservation, UserErrorCode::EngineSpawnFailed)
            });
            return;
        }
    };

    if let Err(error) = runtime.with_database(|connection| {
        storage::mark_started(connection, reservation, process.id(), &plan.engine_version)
    }) {
        tracing::error!(
            task_id = %reservation.task_id,
            attempt_id = %reservation.attempt_id,
            error_code = %error.user_code(),
            "started process could not be persisted"
        );
        let _ = process.terminate_owned_tree(STOP_GRACE);
        let _ = runtime.with_database_mut(|connection| {
            storage::fail_reservation(connection, reservation, UserErrorCode::Storage)
        });
        return;
    }
    tracing::info!(
        task_id = %reservation.task_id,
        attempt_id = %reservation.attempt_id,
        pid = process.id(),
        engine_version = %plan.engine_version,
        browser_cookies = browser_for_cookies.is_some(),
        "engine process started"
    );

    let mut control = None;
    let mut final_output = None;
    let mut exit_success = false;
    let mut process_error = false;
    let mut storage_error = false;
    let mut failure = EngineFailureClassifier::default();
    let mut progress = ProgressAccumulator::from_reservation(reservation);

    loop {
        drain_engine_events(
            runtime,
            reservation,
            process.as_ref(),
            &mut final_output,
            &mut failure,
            &mut progress,
        );

        if let Ok(intent) = control_receiver.try_recv() {
            control = Some(intent);
            tracing::info!(
                task_id = %reservation.task_id,
                attempt_id = %reservation.attempt_id,
                intent = ?intent,
                "attempt control requested"
            );
            match process.terminate_owned_tree(STOP_GRACE) {
                Ok(_) => {}
                Err(_) => process_error = true,
            }
            break;
        }

        match process.try_wait() {
            Ok(Some(status)) => {
                exit_success = status.success();
                apply_engine_lines(
                    runtime,
                    reservation,
                    process.drain_output_until_closed(Duration::from_millis(250)),
                    &mut final_output,
                    &mut failure,
                    &mut progress,
                );
                break;
            }
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => {
                process_error = true;
                break;
            }
        }
    }

    let verified_output = final_output
        .as_deref()
        .and_then(|path| verified_output_file(path, &output_directory));
    if let Some((path, size)) = verified_output.as_ref() {
        storage_error = runtime
            .with_database(|connection| {
                storage::record_output(connection, &reservation.task_id, path, *size)
            })
            .is_err();
    }

    let success = exit_success && verified_output.is_some() && !process_error && !storage_error;
    let error_code = if storage_error {
        Some(UserErrorCode::Storage)
    } else if process_error {
        Some(UserErrorCode::ProcessSupervisor)
    } else if exit_success && verified_output.is_none() {
        Some(UserErrorCode::OutputMissing)
    } else if !exit_success {
        Some(
            failure
                .error_code(settings.browser_for_cookies.is_some())
                .unwrap_or(UserErrorCode::EngineFailed),
        )
    } else {
        None
    };
    if let Err(error) = runtime.with_database_mut(|connection| {
        storage::finalize_attempt(connection, reservation, control, success, error_code)
    }) {
        tracing::error!(
            task_id = %reservation.task_id,
            attempt_id = %reservation.attempt_id,
            error_code = %error.user_code(),
            "attempt result could not be persisted"
        );
    } else {
        tracing::info!(
            task_id = %reservation.task_id,
            attempt_id = %reservation.attempt_id,
            success,
            error_code = error_code.map(UserErrorCode::as_str),
            "attempt settled"
        );
    }
}

fn reconcile_completed_output_sizes(
    connection: &rusqlite::Connection,
    output_directory: &Path,
) -> Result<usize, StorageError> {
    let mut changed = 0;
    for task in storage::list_tasks(connection)? {
        if task.state != "completed" {
            continue;
        }
        let Some(stored_path) = task.output_path.as_deref() else {
            continue;
        };
        let Some((path, size)) = verified_output_file(Path::new(stored_path), output_directory)
        else {
            continue;
        };
        if task.output_path.as_deref() == Some(path.as_str())
            && task.downloaded_bytes == size
            && task.total_bytes == Some(size)
        {
            continue;
        }
        storage::record_output(connection, &task.id, &path, size)?;
        changed += 1;
    }
    Ok(changed)
}

fn per_attempt_speed_limit(settings: &AppSettings) -> Option<u64> {
    settings
        .speed_limit_bytes_per_second
        .map(|limit| (limit / settings.concurrency as u64).max(1))
}

fn engine_probe_directory(database_path: &Path) -> PathBuf {
    database_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir)
}

fn drain_engine_events(
    runtime: &SchedulerRuntime,
    reservation: &AttemptReservation,
    process: &dyn OwnedProcess,
    final_output: &mut Option<PathBuf>,
    failure: &mut EngineFailureClassifier,
    progress: &mut ProgressAccumulator,
) {
    apply_engine_lines(
        runtime,
        reservation,
        process.drain_output(),
        final_output,
        failure,
        progress,
    );
}

fn apply_engine_lines(
    runtime: &SchedulerRuntime,
    reservation: &AttemptReservation,
    lines: impl IntoIterator<Item = ProcessLine>,
    final_output: &mut Option<PathBuf>,
    failure: &mut EngineFailureClassifier,
    progress: &mut ProgressAccumulator,
) {
    for line in lines {
        failure.observe(line.stream, &line.text);
        match parse_engine_line(line.stream, &line.text) {
            Some(EngineEvent::DownloadPlan(components)) => progress.register_plan(components),
            Some(EngineEvent::Progress {
                component_id,
                stage,
                downloaded_bytes,
                total_bytes,
                speed,
                eta,
            }) => {
                let aggregate = progress.observe(
                    component_id,
                    stage,
                    downloaded_bytes,
                    total_bytes,
                    speed,
                    eta,
                );
                let _ = runtime.with_database(|connection| {
                    storage::update_progress(
                        connection,
                        &reservation.task_id,
                        &storage::ProgressUpdate {
                            progress: aggregate.progress,
                            downloaded_bytes: aggregate.downloaded_bytes,
                            total_bytes: aggregate.total_bytes,
                            speed: aggregate.speed,
                            eta: aggregate.eta,
                            download_stage: &aggregate.stage,
                        },
                    )
                });
            }
            Some(EngineEvent::PostProcessing) => {
                let _ = runtime.with_database(|connection| {
                    storage::mark_postprocessing(connection, &reservation.task_id)
                });
            }
            Some(EngineEvent::OutputFile(path)) => *final_output = Some(path),
            None => {}
        }
    }
}

#[derive(Debug, Default)]
struct ProgressAccumulator {
    components: HashMap<String, ComponentProgress>,
    maximum_progress: f64,
    checkpoint_downloaded_bytes: i64,
    checkpoint_total_bytes: Option<i64>,
    resume_offsets: HashMap<String, i64>,
    is_resume: bool,
}

#[derive(Debug, Default)]
struct ComponentProgress {
    downloaded_bytes: i64,
    total_bytes: Option<i64>,
}

#[derive(Debug, PartialEq)]
struct AggregatedProgress {
    progress: f64,
    downloaded_bytes: i64,
    total_bytes: Option<i64>,
    speed: Option<f64>,
    eta: Option<i64>,
    stage: String,
}

impl ProgressAccumulator {
    fn from_reservation(reservation: &AttemptReservation) -> Self {
        Self {
            maximum_progress: reservation.checkpoint_progress.clamp(0.0, 0.99),
            checkpoint_downloaded_bytes: reservation.checkpoint_downloaded_bytes.max(0),
            checkpoint_total_bytes: reservation
                .checkpoint_total_bytes
                .filter(|total| *total > 0),
            is_resume: reservation.is_resume,
            ..Self::default()
        }
    }

    fn register_plan(&mut self, components: Vec<crate::engine::DownloadComponent>) {
        for component in components {
            let entry = self.components.entry(component.id).or_default();
            entry.total_bytes = component.total_bytes.or(entry.total_bytes);
        }
    }

    fn observe(
        &mut self,
        component_id: String,
        stage: String,
        downloaded_bytes: i64,
        total_bytes: Option<i64>,
        speed: Option<f64>,
        component_eta: Option<i64>,
    ) -> AggregatedProgress {
        let observed_downloaded_bytes = downloaded_bytes.max(0);
        let component = self.components.entry(component_id.clone()).or_default();
        component.downloaded_bytes = component.downloaded_bytes.max(observed_downloaded_bytes);
        component.total_bytes = total_bytes.or(component.total_bytes);

        if self.is_resume && self.checkpoint_downloaded_bytes > 0 {
            self.resume_offsets
                .entry(component_id)
                .or_insert(observed_downloaded_bytes);
        }

        let observed_total = self
            .components
            .iter()
            .fold(0_i64, |total, (id, component)| {
                let offset = self.resume_offsets.get(id).copied().unwrap_or(0);
                total.saturating_add(component.downloaded_bytes.saturating_sub(offset))
            });
        let mut downloaded_bytes = if self.is_resume {
            self.checkpoint_downloaded_bytes
                .saturating_add(observed_total)
        } else {
            observed_total
        };
        let planned_total = self
            .components
            .values()
            .map(|component| component.total_bytes)
            .try_fold(0_i64, |total, component| {
                component.map(|value| total.saturating_add(value))
            })
            .filter(|total| *total > 0);
        let total_bytes = match (planned_total, self.checkpoint_total_bytes) {
            (Some(planned), Some(checkpoint)) => Some(planned.max(checkpoint)),
            (Some(planned), None) => Some(planned),
            (None, Some(checkpoint)) => Some(checkpoint),
            (None, None) => None,
        };
        if let Some(total) = total_bytes {
            downloaded_bytes = downloaded_bytes.min(total);
        }
        let measured_progress = total_bytes
            .map(|total| downloaded_bytes as f64 / total as f64)
            .unwrap_or(self.maximum_progress);
        self.maximum_progress = self
            .maximum_progress
            .max(measured_progress)
            .clamp(0.0, 0.99);
        let eta = match (total_bytes, speed.filter(|value| *value > 0.0)) {
            (Some(total), Some(bytes_per_second)) => Some(
                (((total - downloaded_bytes).max(0) as f64 / bytes_per_second).ceil() as i64)
                    .max(0),
            ),
            _ => component_eta,
        };

        AggregatedProgress {
            progress: self.maximum_progress,
            downloaded_bytes,
            total_bytes,
            speed,
            eta,
            stage,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs, io,
        path::PathBuf,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc, Arc, Mutex,
        },
        thread,
        time::Duration,
    };

    use super::{
        engine_probe_directory, per_attempt_speed_limit, reconcile_completed_output_sizes,
        MaintenanceBarrier, ProgressAccumulator, SchedulerRuntime,
    };
    use crate::{
        engine::{DownloadComponent, EngineExecutor, ExecutionPlan},
        error::{EngineError, ValidationError},
        model::{AppSettings, BrowserCookieSource, EngineInfo, EngineStatus, MediaProbe},
        process_supervisor::{OwnedProcess, ProcessSpawner},
        storage,
        update::{
            AppRelease, ApplicationUpdateProvider, ComponentUpdate, EngineInstallation,
            PackageUpdateProvider, ProviderUpdate, UpdateComponent, UpdateError, UpdateState,
        },
    };

    struct FakeEngine;

    impl EngineExecutor for FakeEngine {
        fn status(&self) -> EngineStatus {
            EngineStatus {
                app_version: "test".to_string(),
                ready: true,
                yt_dlp: EngineInfo {
                    available: true,
                    version: Some("test".to_string()),
                },
                ffmpeg: EngineInfo {
                    available: true,
                    version: Some("test".to_string()),
                },
            }
        }

        fn download_plan(
            &self,
            _url: &str,
            _output_directory: &std::path::Path,
            _speed_limit_bytes_per_second: Option<u64>,
            _browser_for_cookies: Option<BrowserCookieSource>,
            _format_selector: Option<&str>,
            _artifact_key: Option<&str>,
        ) -> Result<ExecutionPlan, EngineError> {
            unreachable!("no task is dispatched by this test")
        }

        fn probe_formats(
            &self,
            _url: &str,
            _output_directory: &std::path::Path,
            _browser_for_cookies: Option<BrowserCookieSource>,
        ) -> Result<MediaProbe, EngineError> {
            unreachable!("no probe is requested by this test")
        }
    }

    struct FakeSpawner;

    impl ProcessSpawner for FakeSpawner {
        fn spawn(
            &self,
            _executable: &std::path::Path,
            _args: &[String],
            _working_directory: &std::path::Path,
        ) -> io::Result<Box<dyn OwnedProcess>> {
            Err(io::Error::other("no process expected"))
        }
    }

    struct FakeApplicationUpdates;

    impl ApplicationUpdateProvider for FakeApplicationUpdates {
        fn check(&self, _current: &str) -> Result<Option<AppRelease>, UpdateError> {
            Ok(Some(AppRelease {
                version: "0.5.0".to_string(),
                published_at: "2026-12-02T00:00:00Z".to_string(),
                release_url: "https://github.com/shurrman/jivefetch/releases/tag/v0.5.0"
                    .to_string(),
            }))
        }
    }

    struct RefreshableEngine {
        upgraded: Arc<AtomicBool>,
    }

    impl EngineExecutor for RefreshableEngine {
        fn status(&self) -> EngineStatus {
            let version = if self.upgraded.load(Ordering::SeqCst) {
                "2026.12.01"
            } else {
                "2026.11.23"
            };
            EngineStatus {
                app_version: "0.4.2".to_string(),
                ready: true,
                yt_dlp: EngineInfo {
                    available: true,
                    version: Some(version.to_string()),
                },
                ffmpeg: EngineInfo {
                    available: true,
                    version: Some("8.1.2".to_string()),
                },
            }
        }

        fn installations(&self) -> Vec<EngineInstallation> {
            vec![EngineInstallation {
                component: UpdateComponent::YtDlp,
                executable: PathBuf::from("/opt/homebrew/bin/yt-dlp"),
                version: self.status().yt_dlp.version.unwrap(),
            }]
        }

        fn refresh(&self) -> EngineStatus {
            self.status()
        }

        fn download_plan(
            &self,
            _url: &str,
            _output_directory: &std::path::Path,
            _speed_limit_bytes_per_second: Option<u64>,
            _browser_for_cookies: Option<BrowserCookieSource>,
            _format_selector: Option<&str>,
            _artifact_key: Option<&str>,
        ) -> Result<ExecutionPlan, EngineError> {
            unreachable!("no task is dispatched by this test")
        }

        fn probe_formats(
            &self,
            _url: &str,
            _output_directory: &std::path::Path,
            _browser_for_cookies: Option<BrowserCookieSource>,
        ) -> Result<MediaProbe, EngineError> {
            unreachable!("no probe is requested by this test")
        }
    }

    struct FakePackageUpdates {
        upgraded: Arc<AtomicBool>,
    }

    impl PackageUpdateProvider for FakePackageUpdates {
        fn check(
            &self,
            installation: &EngineInstallation,
        ) -> Result<Option<ProviderUpdate>, UpdateError> {
            Ok(
                (installation.version != "2026.12.01").then(|| ProviderUpdate {
                    component: installation.component,
                    current_version: installation.version.clone(),
                    latest_version: "2026.12.01".to_string(),
                    provider: "homebrew".to_string(),
                }),
            )
        }

        fn upgrade(&self, _update: &ProviderUpdate) -> Result<(), UpdateError> {
            self.upgraded.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    struct FakePartialFailureUpdates {
        upgraded: Arc<AtomicBool>,
    }

    impl PackageUpdateProvider for FakePartialFailureUpdates {
        fn check(
            &self,
            installation: &EngineInstallation,
        ) -> Result<Option<ProviderUpdate>, UpdateError> {
            Ok(Some(ProviderUpdate {
                component: installation.component,
                current_version: installation.version.clone(),
                latest_version: "2026.12.01".to_string(),
                provider: "homebrew".to_string(),
            }))
        }

        fn upgrade(&self, _update: &ProviderUpdate) -> Result<(), UpdateError> {
            self.upgraded.store(true, Ordering::SeqCst);
            Err(UpdateError::ProviderFailed)
        }
    }

    struct BlockingPackageUpdates {
        upgraded: Arc<AtomicBool>,
        active_calls: AtomicUsize,
        max_active_calls: Arc<AtomicUsize>,
        block_first_check: AtomicBool,
        first_check_started: Mutex<Option<mpsc::Sender<()>>>,
        release_first_check: Mutex<mpsc::Receiver<()>>,
    }

    impl BlockingPackageUpdates {
        fn enter(&self) {
            let active = self.active_calls.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active_calls.fetch_max(active, Ordering::SeqCst);
        }

        fn leave(&self) {
            self.active_calls.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl PackageUpdateProvider for BlockingPackageUpdates {
        fn check(
            &self,
            installation: &EngineInstallation,
        ) -> Result<Option<ProviderUpdate>, UpdateError> {
            self.enter();
            if self.block_first_check.swap(false, Ordering::SeqCst) {
                if let Some(started) = self.first_check_started.lock().unwrap().take() {
                    started.send(()).unwrap();
                }
                self.release_first_check.lock().unwrap().recv().unwrap();
            }
            self.leave();
            Ok(Some(ProviderUpdate {
                component: installation.component,
                current_version: installation.version.clone(),
                latest_version: "2026.12.01".to_string(),
                provider: "homebrew".to_string(),
            }))
        }

        fn upgrade(&self, _update: &ProviderUpdate) -> Result<(), UpdateError> {
            self.enter();
            self.upgraded.store(true, Ordering::SeqCst);
            self.leave();
            Ok(())
        }
    }

    struct CancellationRaceUpdates {
        upgraded: Arc<AtomicBool>,
        cancelled: AtomicBool,
        prepare_started: Mutex<Option<mpsc::Sender<()>>>,
        release_prepare: Mutex<mpsc::Receiver<()>>,
        cancel_observed: Mutex<Option<mpsc::Sender<()>>>,
    }

    struct BlockingUpgradeDuringShutdown {
        upgrade_started: Mutex<Option<mpsc::Sender<()>>>,
        release_upgrade: Mutex<mpsc::Receiver<()>>,
    }

    impl PackageUpdateProvider for BlockingUpgradeDuringShutdown {
        fn check(
            &self,
            installation: &EngineInstallation,
        ) -> Result<Option<ProviderUpdate>, UpdateError> {
            Ok(Some(ProviderUpdate {
                component: installation.component,
                current_version: installation.version.clone(),
                latest_version: "2026.12.01".to_string(),
                provider: "homebrew".to_string(),
            }))
        }

        fn upgrade(&self, _update: &ProviderUpdate) -> Result<(), UpdateError> {
            if let Some(started) = self.upgrade_started.lock().unwrap().take() {
                started.send(()).unwrap();
            }
            self.release_upgrade.lock().unwrap().recv().unwrap();
            Err(UpdateError::ProviderFailed)
        }
    }

    impl PackageUpdateProvider for CancellationRaceUpdates {
        fn prepare(&self) {
            if let Some(started) = self.prepare_started.lock().unwrap().take() {
                started.send(()).unwrap();
            }
            self.release_prepare.lock().unwrap().recv().unwrap();
            self.cancelled.store(false, Ordering::SeqCst);
        }

        fn check(
            &self,
            installation: &EngineInstallation,
        ) -> Result<Option<ProviderUpdate>, UpdateError> {
            Ok(Some(ProviderUpdate {
                component: installation.component,
                current_version: installation.version.clone(),
                latest_version: "2026.12.01".to_string(),
                provider: "homebrew".to_string(),
            }))
        }

        fn upgrade(&self, _update: &ProviderUpdate) -> Result<(), UpdateError> {
            if self.cancelled.load(Ordering::SeqCst) {
                return Err(UpdateError::ProviderFailed);
            }
            self.upgraded.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn cancel(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
            if let Some(observed) = self.cancel_observed.lock().unwrap().take() {
                observed.send(()).unwrap();
            }
        }
    }

    fn settings() -> AppSettings {
        AppSettings {
            concurrency: 2,
            speed_limit_bytes_per_second: None,
            browser_for_cookies: None,
            output_directory: std::env::temp_dir().to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn validates_resource_settings() {
        assert!(settings().validate().is_ok());

        let mut invalid = settings();
        invalid.concurrency = 0;
        assert_eq!(invalid.validate(), Err(ValidationError::InvalidConcurrency));

        invalid = settings();
        invalid.speed_limit_bytes_per_second = Some(1);
        assert_eq!(invalid.validate(), Err(ValidationError::InvalidSpeedLimit));

        invalid = settings();
        invalid.browser_for_cookies = Some("unsupported".to_string());
        assert_eq!(
            invalid.validate(),
            Err(ValidationError::InvalidCookieBrowser)
        );

        invalid = settings();
        invalid.output_directory = "relative/path".to_string();
        assert_eq!(
            invalid.validate(),
            Err(ValidationError::InvalidOutputDirectory)
        );
    }

    #[test]
    fn probes_engines_from_app_data_instead_of_the_protected_download_folder() {
        let database_path = PathBuf::from("app-data").join("jivefetch.sqlite3");
        assert_eq!(
            engine_probe_directory(&database_path),
            PathBuf::from("app-data")
        );
    }

    #[test]
    fn accepts_narrow_engine_and_process_test_doubles() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = SchedulerRuntime::new_with_dependencies(
            directory.path().join("queue.sqlite3"),
            directory.path().join("output"),
            Arc::new(FakeEngine),
            Arc::new(FakeSpawner),
        )
        .unwrap();
        assert!(runtime.engine_status().ready);
    }

    #[test]
    fn maintenance_barrier_is_atomic_for_probes_dispatch_and_repeated_updates() {
        let barrier = Arc::new(MaintenanceBarrier::default());
        let probe = barrier.enter_engine_use().unwrap();
        assert!(barrier.begin_maintenance(0).is_err());
        drop(probe);

        let maintenance = barrier.begin_maintenance(0).unwrap();
        assert!(barrier.enter_engine_use().is_err());
        assert!(barrier.begin_maintenance(0).is_err());
        drop(maintenance);

        assert!(barrier.enter_engine_use().is_ok());
        assert!(barrier.begin_maintenance(1).is_err());
    }

    #[test]
    fn update_coordinator_checks_upgrades_and_rediscovers_engines() {
        let directory = tempfile::tempdir().unwrap();
        let upgraded = Arc::new(AtomicBool::new(false));
        let runtime = SchedulerRuntime::new_with_update_dependencies(
            directory.path().join("queue.sqlite3"),
            directory.path().join("output"),
            Arc::new(RefreshableEngine {
                upgraded: upgraded.clone(),
            }),
            Arc::new(FakeSpawner),
            Some(Arc::new(FakeApplicationUpdates)),
            Some(Arc::new(FakePackageUpdates {
                upgraded: upgraded.clone(),
            })),
        )
        .unwrap();

        let status = runtime.check_updates();
        assert_eq!(status.app.state, UpdateState::Available);
        assert_eq!(status.yt_dlp.state, UpdateState::Available);
        assert_eq!(status.ffmpeg.state, UpdateState::Unavailable);

        assert_eq!(
            runtime.update_engine(UpdateComponent::YtDlp).unwrap(),
            ComponentUpdate {
                component: UpdateComponent::YtDlp,
                state: UpdateState::Updated,
                current_version: Some("2026.12.01".to_string()),
                latest_version: Some("2026.12.01".to_string()),
                provider: Some("homebrew".to_string()),
                can_auto_update: false,
                error_code: None,
            }
        );
        assert!(upgraded.load(Ordering::SeqCst));
    }

    #[test]
    fn update_coordinator_reports_the_rediscovered_version_after_a_partial_provider_failure() {
        let directory = tempfile::tempdir().unwrap();
        let upgraded = Arc::new(AtomicBool::new(false));
        let runtime = SchedulerRuntime::new_with_update_dependencies(
            directory.path().join("queue.sqlite3"),
            directory.path().join("output"),
            Arc::new(RefreshableEngine {
                upgraded: upgraded.clone(),
            }),
            Arc::new(FakeSpawner),
            None,
            Some(Arc::new(FakePartialFailureUpdates {
                upgraded: upgraded.clone(),
            })),
        )
        .unwrap();

        let result = runtime.update_engine(UpdateComponent::YtDlp).unwrap();
        assert_eq!(result.state, UpdateState::Updated);
        assert_eq!(result.current_version.as_deref(), Some("2026.12.01"));
    }

    #[test]
    fn update_checks_and_mutations_never_overlap() {
        let directory = tempfile::tempdir().unwrap();
        let upgraded = Arc::new(AtomicBool::new(false));
        let max_active_calls = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let runtime = SchedulerRuntime::new_with_update_dependencies(
            directory.path().join("queue.sqlite3"),
            directory.path().join("output"),
            Arc::new(RefreshableEngine {
                upgraded: upgraded.clone(),
            }),
            Arc::new(FakeSpawner),
            None,
            Some(Arc::new(BlockingPackageUpdates {
                upgraded: upgraded.clone(),
                active_calls: AtomicUsize::new(0),
                max_active_calls: max_active_calls.clone(),
                block_first_check: AtomicBool::new(true),
                first_check_started: Mutex::new(Some(started_tx)),
                release_first_check: Mutex::new(release_rx),
            })),
        )
        .unwrap();

        let check_runtime = runtime.clone();
        let check = thread::spawn(move || check_runtime.check_updates());
        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();

        let update_runtime = runtime.clone();
        let update = thread::spawn(move || update_runtime.update_engine(UpdateComponent::YtDlp));
        thread::sleep(Duration::from_millis(100));
        assert_eq!(max_active_calls.load(Ordering::SeqCst), 1);
        assert!(!upgraded.load(Ordering::SeqCst));

        release_tx.send(()).unwrap();
        check.join().unwrap();
        update.join().unwrap().unwrap();
        assert_eq!(max_active_calls.load(Ordering::SeqCst), 1);
        assert!(upgraded.load(Ordering::SeqCst));
    }

    #[test]
    fn shutdown_cancellation_survives_provider_prepare_race() {
        let directory = tempfile::tempdir().unwrap();
        let upgraded = Arc::new(AtomicBool::new(false));
        let (prepare_tx, prepare_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (cancel_tx, cancel_rx) = mpsc::channel();
        let runtime = SchedulerRuntime::new_with_update_dependencies(
            directory.path().join("queue.sqlite3"),
            directory.path().join("output"),
            Arc::new(RefreshableEngine {
                upgraded: upgraded.clone(),
            }),
            Arc::new(FakeSpawner),
            None,
            Some(Arc::new(CancellationRaceUpdates {
                upgraded: upgraded.clone(),
                cancelled: AtomicBool::new(false),
                prepare_started: Mutex::new(Some(prepare_tx)),
                release_prepare: Mutex::new(release_rx),
                cancel_observed: Mutex::new(Some(cancel_tx)),
            })),
        )
        .unwrap();

        let update_runtime = runtime.clone();
        let update = thread::spawn(move || update_runtime.update_engine(UpdateComponent::YtDlp));
        prepare_rx.recv_timeout(Duration::from_secs(1)).unwrap();

        let shutdown_runtime = runtime.clone();
        let shutdown = thread::spawn(move || shutdown_runtime.shutdown());
        cancel_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        release_tx.send(()).unwrap();

        shutdown.join().unwrap();
        assert!(update.join().unwrap().is_err());
        assert!(!upgraded.load(Ordering::SeqCst));
    }

    #[test]
    fn shutdown_waits_for_updater_when_database_preparation_fails() {
        let directory = tempfile::tempdir().unwrap();
        let upgraded = Arc::new(AtomicBool::new(false));
        let (upgrade_tx, upgrade_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (shutdown_tx, shutdown_rx) = mpsc::channel();
        let runtime = SchedulerRuntime::new_with_update_dependencies(
            directory.path().join("queue.sqlite3"),
            directory.path().join("output"),
            Arc::new(RefreshableEngine {
                upgraded: upgraded.clone(),
            }),
            Arc::new(FakeSpawner),
            None,
            Some(Arc::new(BlockingUpgradeDuringShutdown {
                upgrade_started: Mutex::new(Some(upgrade_tx)),
                release_upgrade: Mutex::new(release_rx),
            })),
        )
        .unwrap();

        let update_runtime = runtime.clone();
        let update = thread::spawn(move || update_runtime.update_engine(UpdateComponent::YtDlp));
        upgrade_rx.recv_timeout(Duration::from_secs(1)).unwrap();

        let poison_runtime = runtime.clone();
        let poison = thread::spawn(move || {
            let _guard = poison_runtime.inner.database_writer.lock().unwrap();
            panic!("poison database writer for shutdown regression test");
        });
        assert!(poison.join().is_err());

        let shutdown_runtime = runtime.clone();
        let shutdown = thread::spawn(move || {
            shutdown_runtime.shutdown();
            shutdown_tx.send(()).unwrap();
        });
        assert!(shutdown_rx
            .recv_timeout(Duration::from_millis(200))
            .is_err());

        release_tx.send(()).unwrap();
        shutdown_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        shutdown.join().unwrap();
        assert!(update.join().unwrap().is_err());
        assert!(!upgraded.load(Ordering::SeqCst));
    }

    #[test]
    fn divides_the_global_speed_budget_between_execution_slots() {
        let mut configured = settings();
        configured.concurrency = 4;
        configured.speed_limit_bytes_per_second = Some(2 * 1024 * 1024);
        assert_eq!(per_attempt_speed_limit(&configured), Some(512 * 1024));
    }

    #[test]
    fn aggregates_video_and_audio_without_resetting_overall_progress() {
        let mut progress = ProgressAccumulator::default();
        progress.register_plan(vec![
            DownloadComponent {
                id: "video".to_string(),
                stage: "video".to_string(),
                total_bytes: Some(800),
            },
            DownloadComponent {
                id: "audio".to_string(),
                stage: "audio".to_string(),
                total_bytes: Some(200),
            },
        ]);

        let video = progress.observe(
            "video".to_string(),
            "video".to_string(),
            800,
            Some(800),
            Some(100.0),
            Some(0),
        );
        assert_eq!(video.progress, 0.8);
        assert_eq!(video.downloaded_bytes, 800);
        assert_eq!(video.total_bytes, Some(1000));

        let audio = progress.observe(
            "audio".to_string(),
            "audio".to_string(),
            40,
            Some(200),
            Some(20.0),
            Some(8),
        );
        assert_eq!(audio.progress, 0.84);
        assert_eq!(audio.downloaded_bytes, 840);
        assert_eq!(audio.total_bytes, Some(1000));
        assert_eq!(audio.eta, Some(8));
        assert_eq!(audio.stage, "audio");
    }

    #[test]
    fn resumed_attempt_keeps_its_checkpoint_then_adds_only_new_bytes() {
        let reservation = crate::model::AttemptReservation {
            task_id: "task".to_string(),
            attempt_id: "attempt".to_string(),
            url: "https://example.com/video".to_string(),
            format_selector: None,
            checkpoint_progress: 0.7,
            checkpoint_downloaded_bytes: 700,
            checkpoint_total_bytes: Some(1_000),
            is_resume: true,
            artifact_key: None,
            artifact_root: None,
        };
        let mut progress = ProgressAccumulator::from_reservation(&reservation);
        progress.register_plan(vec![
            DownloadComponent {
                id: "video".to_string(),
                stage: "video".to_string(),
                total_bytes: Some(800),
            },
            DownloadComponent {
                id: "audio".to_string(),
                stage: "audio".to_string(),
                total_bytes: Some(200),
            },
        ]);

        let first_observation = progress.observe(
            "audio".to_string(),
            "audio".to_string(),
            100,
            Some(200),
            Some(20.0),
            Some(5),
        );
        assert_eq!(first_observation.progress, 0.7);
        assert_eq!(first_observation.downloaded_bytes, 700);
        assert_eq!(first_observation.total_bytes, Some(1_000));

        let advanced = progress.observe(
            "audio".to_string(),
            "audio".to_string(),
            120,
            Some(200),
            Some(20.0),
            Some(4),
        );
        assert_eq!(advanced.progress, 0.72);
        assert_eq!(advanced.downloaded_bytes, 720);
        assert_eq!(advanced.total_bytes, Some(1_000));
        assert_eq!(advanced.eta, Some(14));
    }

    #[test]
    fn reconciles_zero_byte_metrics_for_a_completed_output_after_restart() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("output");
        fs::create_dir_all(&output).unwrap();
        let media = output.join("video.webm");
        fs::write(&media, b"complete media").unwrap();

        let connection = storage::open_database(&directory.path().join("queue.sqlite3")).unwrap();
        let task = storage::insert_task(&connection, "https://example.com/video").unwrap();
        connection
            .execute(
                "UPDATE tasks SET state = 'completed', progress = 1.0, output_path = ?1
                 WHERE id = ?2",
                rusqlite::params![media.to_string_lossy(), task.id],
            )
            .unwrap();

        assert_eq!(
            reconcile_completed_output_sizes(&connection, &output).unwrap(),
            1
        );
        let repaired = storage::load_task(&connection, &task.id).unwrap();
        assert_eq!(repaired.downloaded_bytes, 14);
        assert_eq!(repaired.total_bytes, Some(14));
        assert_eq!(
            reconcile_completed_output_sizes(&connection, &output).unwrap(),
            0
        );
    }

    #[test]
    fn exposes_completed_output_only_while_the_verified_file_exists() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("output");
        fs::create_dir_all(&output).unwrap();
        let database = directory.path().join("queue.sqlite3");
        let runtime = SchedulerRuntime::new_with_dependencies(
            database.clone(),
            output.clone(),
            Arc::new(FakeEngine),
            Arc::new(FakeSpawner),
        )
        .unwrap();
        let media = output.join("video.mp4");
        fs::write(&media, b"complete media").unwrap();
        let connection = storage::open_database(&database).unwrap();
        let task = storage::insert_task(&connection, "https://example.com/video").unwrap();
        connection
            .execute(
                "UPDATE tasks SET state = 'completed', progress = 1.0, output_path = ?1
                 WHERE id = ?2",
                rusqlite::params![media.to_string_lossy(), task.id],
            )
            .unwrap();

        let listed = runtime.list_tasks().unwrap();
        assert!(listed[0].output_available);
        assert_eq!(
            runtime.completed_output_path(&task.id).unwrap(),
            media.canonicalize().unwrap()
        );

        fs::remove_file(&media).unwrap();
        assert!(!runtime.list_tasks().unwrap()[0].output_available);
        assert!(runtime.completed_output_path(&task.id).is_err());
    }

    #[test]
    fn removes_a_task_with_its_tracked_output_and_owned_partials() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("output");
        let database = directory.path().join("queue.sqlite3");
        let runtime = SchedulerRuntime::new_with_dependencies(
            database.clone(),
            output.clone(),
            Arc::new(FakeEngine),
            Arc::new(FakeSpawner),
        )
        .unwrap();
        let connection = storage::open_database(&database).unwrap();
        let task = storage::insert_task(&connection, "https://example.com/video").unwrap();
        let final_file = output.join("video.mp4");
        fs::write(&final_file, b"complete media").unwrap();
        connection
            .execute(
                "UPDATE tasks SET state = 'completed', output_path = ?1 WHERE id = ?2",
                rusqlite::params![final_file.to_string_lossy(), task.id],
            )
            .unwrap();
        let partials = crate::artifacts::partial_directory(&output, &task.id).unwrap();
        fs::create_dir_all(&partials).unwrap();
        fs::write(partials.join("video.part"), b"partial").unwrap();

        runtime.remove_task(&task.id, task.revision, true).unwrap();

        assert!(!final_file.exists());
        assert!(!partials.exists());
        assert!(matches!(
            storage::load_task(&connection, &task.id),
            Err(crate::error::StorageError::TaskNotFound)
        ));
    }

    #[test]
    fn removing_only_the_queue_item_keeps_every_file() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("output");
        let database = directory.path().join("queue.sqlite3");
        let runtime = SchedulerRuntime::new_with_dependencies(
            database.clone(),
            output.clone(),
            Arc::new(FakeEngine),
            Arc::new(FakeSpawner),
        )
        .unwrap();
        let connection = storage::open_database(&database).unwrap();
        let task = storage::insert_task(&connection, "https://example.com/video").unwrap();
        let final_file = output.join("video.mp4");
        fs::write(&final_file, b"complete media").unwrap();
        connection
            .execute(
                "UPDATE tasks SET state = 'completed', output_path = ?1 WHERE id = ?2",
                rusqlite::params![final_file.to_string_lossy(), task.id],
            )
            .unwrap();
        let partials = crate::artifacts::partial_directory(&output, &task.id).unwrap();
        fs::create_dir_all(&partials).unwrap();
        fs::write(partials.join("video.part"), b"partial").unwrap();

        runtime.remove_task(&task.id, task.revision, false).unwrap();

        assert!(final_file.exists());
        assert!(partials.exists());
    }

    #[test]
    fn unsafe_file_deletion_keeps_the_task_recoverable_after_restart() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("output");
        let database = directory.path().join("queue.sqlite3");
        let outside = directory.path().join("outside.mp4");
        fs::write(&outside, b"do not delete").unwrap();
        let runtime = SchedulerRuntime::new_with_dependencies(
            database.clone(),
            output.clone(),
            Arc::new(FakeEngine),
            Arc::new(FakeSpawner),
        )
        .unwrap();
        let connection = storage::open_database(&database).unwrap();
        let task = storage::insert_task(&connection, "https://example.com/video").unwrap();
        connection
            .execute(
                "UPDATE tasks SET state = 'stopped', output_path = ?1 WHERE id = ?2",
                rusqlite::params![outside.to_string_lossy(), task.id],
            )
            .unwrap();

        assert!(runtime.remove_task(&task.id, task.revision, true).is_err());
        drop(connection);
        drop(runtime);

        let restarted = SchedulerRuntime::new_with_dependencies(
            database,
            output,
            Arc::new(FakeEngine),
            Arc::new(FakeSpawner),
        )
        .unwrap();
        assert_eq!(restarted.list_tasks().unwrap().len(), 1);
        assert!(outside.exists());
    }
}
