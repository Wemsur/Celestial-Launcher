//! Theseus settings management interface

pub use crate::state::content_store::StoreUsage;
pub use crate::{
    State,
    state::{Hooks, MemorySettings, Settings, WindowSize},
};

pub async fn store_usage() -> crate::Result<StoreUsage> {
    let state = State::get().await?;
    state.content_store.usage(&state).await
}

pub async fn store_cleanup() -> crate::Result<u64> {
    let state = State::get().await?;
    state.content_store.cleanup(&state, true).await
}

pub async fn store_set_cache_limit(bytes: u64) -> crate::Result<()> {
    State::get()
        .await?
        .content_store
        .set_cache_limit(bytes)
        .await
}

pub async fn default_app_directory() -> crate::Result<std::path::PathBuf> {
    let state = State::get().await?;
    Ok(crate::state::DirectoryInfo::default_config_dir_path()
        .unwrap_or(state.directories.settings_dir.clone()))
}

pub const PENDING_ADOPTION_KEY: &str = "celestial_pending_data_adoption";

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppDirectoryStatus {
    pub current: String,
    pub pending: Option<String>,
    pub adoption: bool,
}

pub async fn app_directory_status() -> crate::Result<AppDirectoryStatus> {
    let state = State::get().await?;
    let pending = crate::state::content_store::setting(&state.pool, PENDING_ADOPTION_KEY).await?
        .filter(|value| !value.is_empty())
        .map(|value| serde_json::from_str::<(String, String)>(&value)).transpose()?;
    let settings = Settings::get(&state.pool).await?;
    Ok(AppDirectoryStatus {
        current: state.directories.config_dir.to_string_lossy().into_owned(),
        adoption: pending.is_some(),
        pending: pending.map(|(_, target)| target).or_else(|| {
            (settings.custom_dir != settings.prev_custom_dir).then_some(settings.custom_dir).flatten()
        }),
    })
}

pub(crate) async fn validate_adoption_state(
    pool: &sqlx::SqlitePool,
    current: &std::path::Path,
    target: &std::path::Path,
) -> crate::Result<std::path::PathBuf> {
    use anyhow::ensure;
    let target = crate::state::libraries::validate_game_data_root(target)?;
    let current = dunce::canonicalize(current)?;
    ensure!(target != current && !target.starts_with(&current) && !current.starts_with(&target),
        "新旧游戏数据目录不能相同或互相包含");
    for key in ["store_directory_move", "store_directory_move_copied"] {
        ensure!(crate::state::content_store::setting(pool, key).await?.is_none_or(|value| value.is_empty()),
            "存在未完成的目录搬迁，请先完成或取消");
    }
    let active: i64 = sqlx::query_scalar("SELECT count(*) FROM install_jobs WHERE status IN ('queued', 'running')")
        .fetch_one(pool).await?;
    ensure!(active == 0, "仍有后台安装任务，请完成后再接管");
    let processes: i64 = sqlx::query_scalar("SELECT count(*) FROM processes").fetch_one(pool).await?;
    ensure!(processes == 0, "仍有游戏进程或尚未清理的进程记录，请关闭游戏并重启后再接管");
    for statement in [
        "SELECT count(*) FROM store_blobs",
        "SELECT count(*) FROM store_instance_files",
        "SELECT count(*) FROM store_retained_refs",
        "SELECT count(*) FROM store_operations",
    ] {
        let count: i64 = sqlx::query_scalar(statement)
            .fetch_one(pool).await?;
        ensure!(count == 0, "当前 Celestial 内容存储存在记账或引用，不能直接切换根目录");
    }
    let java_paths: Vec<String> = sqlx::query_scalar("SELECT path FROM java_versions").fetch_all(pool).await?;
    for path in java_paths {
        let path = std::path::PathBuf::from(path);
        let path = dunce::canonicalize(&path).unwrap_or(path);
        ensure!(!path.starts_with(&current), "Java 配置仍依赖旧游戏数据目录，不能直接接管");
    }
    for child in ["profiles", "meta", "icons", "synced-options", "caches/icons", "caches/game-locales"] {
        require_empty_or_missing(&current.join(child)).await?;
    }
    require_empty_store(&current.join("store")).await?;
    require_empty_store(&target.join("store")).await?;
    Ok(target)
}

async fn require_empty_store(path: &std::path::Path) -> crate::Result<()> {
    match tokio::fs::symlink_metadata(path).await {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(_) => {},
    }
    let path = crate::state::libraries::checked_game_directory(path)?;
    let mut entries = tokio::fs::read_dir(&path).await?;
    while let Some(entry) = entries.next_entry().await? {
        anyhow::ensure!(entry.file_name() == "content" || entry.file_name() == "staging",
            "store {} 有未知数据，不能直接切换", path.display());
        require_empty_or_missing(&entry.path()).await?;
    }
    Ok(())
}

async fn require_empty_or_missing(path: &std::path::Path) -> crate::Result<()> {
    use anyhow::ensure;
    match tokio::fs::symlink_metadata(path).await {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => {
            let path = crate::state::libraries::checked_game_directory(path)?;
            let mut entries = tokio::fs::read_dir(&path).await?;
            ensure!(entries.next_entry().await?.is_none(),
                "目录 {} 已有数据，无法证明其引用独立，不能直接接管", path.display());
            Ok(())
        },
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameDataAdoptionCheck {
    pub eligible: bool,
    pub message: Option<String>,
}

async fn check_adoption_target(state: &State, path: &str) -> crate::Result<std::path::PathBuf> {
    use anyhow::ensure;
    ensure!(state.process_manager.get_all().is_empty(), "请先关闭所有游戏");
    ensure!(crate::EventState::list_progress_bars().await?.is_empty(), "仍有后台下载或资源任务，请完成后再接管");
    let settings = Settings::get(&state.pool).await?;
    ensure!(settings.prev_custom_dir == settings.custom_dir, "请先完成或取消现有目录变更");
    ensure!(crate::state::content_store::setting(&state.pool, PENDING_ADOPTION_KEY).await?
        .is_none_or(|value| value.is_empty()), "已存在待重启接管，请先取消");
    let target = validate_adoption_state(&state.pool, &state.directories.config_dir, std::path::Path::new(path)).await?;
    let settings_root = dunce::canonicalize(&state.directories.settings_dir)?;
    ensure!(!target.starts_with(&settings_root) && !settings_root.starts_with(&target),
        "游戏数据目录不能与 Celestial 数据库目录相同或互相包含");
    let config = crate::state::libraries::get_libraries_config(state).await?;
    ensure!(config.libraries.iter().any(|library| library.format == crate::state::libraries::InstanceFormat::Modrinth
        && crate::state::libraries::library_paths_equal(std::path::Path::new(&library.path), &target.join("profiles"))),
        "请先将目标 profiles 原地接入版本库");
    Ok(target)
}

pub async fn inspect_game_data_directory(path: String) -> crate::Result<GameDataAdoptionCheck> {
    let state = State::get().await?;
    let _settings = state.synced_options.lock().await;
    let _admission = state.installs.admission.lock().await;
    let _files = state.content_store.files_lock.lock().await;
    let _registry = crate::state::libraries::lock_registry().await;
    Ok(match check_adoption_target(&state, &path).await {
        Ok(_) => GameDataAdoptionCheck { eligible: true, message: None },
        Err(error) => GameDataAdoptionCheck { eligible: false, message: Some(format!("{error:#}")) },
    })
}

pub async fn adopt_game_data_directory(path: String, source_closed: bool) -> crate::Result<()> {
    use anyhow::ensure;
    ensure!(!crate::automation::is_active(), "Automation uses a fixed game data directory");
    ensure!(source_closed, "请先关闭 Modrinth App 和所有游戏");
    let state = State::get().await?;
    let _settings = state.synced_options.lock().await;
    let _admission = state.installs.admission.lock().await;
    let _files = state.content_store.files_lock.lock().await;
    let _registry = crate::state::libraries::lock_registry().await;
    let target = check_adoption_target(&state, &path).await?;
    let _target_lock = crate::state::content_store::ContentStore::lock_process(&target).await?;
    let pending = serde_json::to_string(&(state.directories.config_dir.to_string_lossy(), target.to_string_lossy()))?;
    crate::state::content_store::set_setting(&state.pool, PENDING_ADOPTION_KEY, &pending).await?;
    Ok(())
}

/// Gets entire settings
#[tracing::instrument]
pub async fn get() -> crate::Result<Settings> {
    let state = State::get().await?;
    let _guard = state.synced_options.lock().await;
    let mut settings = Settings::get(&state.pool).await?;
    if crate::state::game_options_sync_is_enabled(&state.pool).await?
        && let Some(fullscreen) =
            crate::api::instance::shared_fullscreen_value(&state).await?
        && settings.force_fullscreen != fullscreen
    {
        settings.force_fullscreen = fullscreen;
        settings.update(&state.pool).await?;
    }
    Ok(settings)
}

/// Sets entire settings
#[tracing::instrument]
pub async fn set(settings: Settings) -> crate::Result<()> {
    #[cfg(all(debug_assertions, feature = "test-automation"))]
    {
        crate::automation::validate_game_path(settings.custom_dir.as_deref()
            .ok_or_else(|| anyhow::anyhow!("Automation game directory cannot be cleared"))?)?;
        if let Some(previous) = &settings.prev_custom_dir {
            crate::automation::validate_game_path(previous)?;
        }
    }
    let state = State::get().await?;
    let _guard = state.synced_options.lock().await;
    let current_settings = Settings::get(&state.pool).await?;
    if settings.custom_dir != current_settings.custom_dir || settings.prev_custom_dir != current_settings.prev_custom_dir {
        anyhow::ensure!(crate::state::content_store::setting(&state.pool, PENDING_ADOPTION_KEY).await?
            .is_none_or(|value| value.is_empty()), "请先取消待重启的数据根接管，再设置正常目录搬迁");
    }
    let game_options_sync_enabled =
        crate::state::game_options_sync_is_enabled(&state.pool).await?;
    let current_fullscreen = if game_options_sync_enabled {
        crate::api::instance::shared_fullscreen_value(&state)
            .await?
            .unwrap_or(current_settings.force_fullscreen)
    } else {
        current_settings.force_fullscreen
    };
    let fullscreen_changed = current_fullscreen != settings.force_fullscreen;
    let shared_fullscreen_changed =
        if game_options_sync_enabled && fullscreen_changed {
            crate::api::instance::update_shared_fullscreen_from_app(
                &state,
                settings.force_fullscreen,
            )
            .await?
        } else {
            false
        };
    settings.update(&state.pool).await?;

    if !settings.telemetry {
        if let Some(analytics) = &state.analytics {
            analytics.opt_out();
        }
        crate::state::app_analytics::sync_installation_id(&state.pool, false)
            .await?;
    } else if !current_settings.telemetry
        && let Some(installation_id) =
            crate::state::app_analytics::sync_installation_id(&state.pool, true)
                .await?
        && let Some(analytics) = &state.analytics
    {
        analytics.opt_in(installation_id);
    }

    if shared_fullscreen_changed {
        let result =
            crate::api::instance::sync_all_participating_instances(&state)
                .await;
        if result.failed > 0 {
            tracing::warn!(
                "Fullscreen was saved, but {} synced instance(s) could not be updated",
                result.failed
            );
        }
    }

    Ok(())
}

#[tracing::instrument]
pub async fn cancel_directory_change(
    app_identifier: &str,
) -> crate::Result<()> {
    // This is called to handle state initialization errors due to folder migrations
    // failing, so fetching a DB connection pool from `State::get` is not reliable here
    let pool = crate::state::db::connect(app_identifier).await?;
    let mut settings = Settings::get(&pool).await?;
    if crate::state::content_store::setting(&pool, PENDING_ADOPTION_KEY).await?
        .is_some_and(|value| !value.is_empty()) {
        crate::state::content_store::set_setting(&pool, PENDING_ADOPTION_KEY, "").await?;
        return Ok(());
    }
    crate::state::move_app_directory::cancel_move(&pool).await?;

    if let Some(prev_custom_dir) = settings.prev_custom_dir {
        settings.prev_custom_dir = None;
        settings.custom_dir = Some(prev_custom_dir);
    }

    settings.update(&pool).await?;
    Ok(())
}

#[cfg(test)]
mod adoption_tests {
    use super::*;

    async fn fixture() -> (tempfile::TempDir, sqlx::SqlitePool, std::path::PathBuf, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let current = root.path().join("celestial");
        let target = root.path().join("official");
        for path in [current.join("profiles"), current.join("store/content"), current.join("store/staging"),
            target.join("profiles/instance"), target.join("meta/versions")] {
            tokio::fs::create_dir_all(path).await.unwrap();
        }
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1)
            .connect("sqlite::memory:").await.unwrap();
        for statement in [
            "CREATE TABLE app_metadata (key TEXT PRIMARY KEY, value TEXT, updated_at INTEGER)",
            "CREATE TABLE install_jobs (status TEXT)",
            "CREATE TABLE processes (pid INTEGER)",
            "CREATE TABLE java_versions (path TEXT)",
            "CREATE TABLE store_blobs (id TEXT)",
            "CREATE TABLE store_instance_files (id TEXT)",
            "CREATE TABLE store_retained_refs (id TEXT)",
            "CREATE TABLE store_operations (id TEXT)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        (root, pool, current, target)
    }

    #[tokio::test]
    async fn admission_only_validates_and_preserves_both_trees() {
        let (_root, pool, current, target) = fixture().await;
        let source_file = target.join("meta/versions/existing.json");
        tokio::fs::write(&source_file, b"existing metadata").await.unwrap();
        assert_eq!(validate_adoption_state(&pool, &current, &target).await.unwrap(), dunce::canonicalize(&target).unwrap());
        assert!(current.join("store/content").is_dir());
        assert_eq!(tokio::fs::read(source_file).await.unwrap(), b"existing metadata");
        assert!(!target.join("store").exists());
    }

    #[tokio::test]
    async fn populated_roots_store_references_and_pending_moves_are_rejected() {
        let (_root, pool, current, target) = fixture().await;
        let occupied = current.join("profiles/existing");
        tokio::fs::create_dir(&occupied).await.unwrap();
        assert!(validate_adoption_state(&pool, &current, &target).await.is_err());
        tokio::fs::remove_dir(occupied).await.unwrap();
        for (insert, delete) in [
            ("INSERT INTO store_blobs VALUES ('reference')", "DELETE FROM store_blobs"),
            ("INSERT INTO store_instance_files VALUES ('reference')", "DELETE FROM store_instance_files"),
            ("INSERT INTO store_retained_refs VALUES ('reference')", "DELETE FROM store_retained_refs"),
            ("INSERT INTO store_operations VALUES ('reference')", "DELETE FROM store_operations"),
        ] {
            sqlx::query(insert).execute(&pool).await.unwrap();
            assert!(validate_adoption_state(&pool, &current, &target).await.is_err());
            sqlx::query(delete).execute(&pool).await.unwrap();
        }
        for key in ["store_directory_move", "store_directory_move_copied"] {
            crate::state::content_store::set_setting(&pool, key, "pending").await.unwrap();
            assert!(validate_adoption_state(&pool, &current, &target).await.is_err());
            crate::state::content_store::set_setting(&pool, key, "").await.unwrap();
        }
        assert!(validate_adoption_state(&pool, &current, &current).await.is_err());
        tokio::fs::create_dir_all(target.join("store/content")).await.unwrap();
        tokio::fs::create_dir_all(target.join("store/staging")).await.unwrap();
        assert!(validate_adoption_state(&pool, &current, &target).await.is_ok());
        tokio::fs::write(target.join("store/content/blob"), b"unregistered content").await.unwrap();
        assert!(validate_adoption_state(&pool, &current, &target).await.is_err());
    }
}
