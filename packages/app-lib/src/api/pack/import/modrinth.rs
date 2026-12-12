//! Read-only private SQLite snapshots and cancellable, in-place library adoption.
//! Source credentials, global settings and hooks are never migrated.

use std::{
	collections::{HashMap, HashSet},
	fs::{self, File, Metadata, OpenOptions},
	io::{Read, Seek, SeekFrom, Write},
	path::{Component, Path, PathBuf},
	sync::{Arc, LazyLock, Mutex, atomic::{AtomicBool, Ordering}},
	time::{Duration, SystemTime},
};

use anyhow::{Context, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{ConnectOptions, Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use tempfile::TempDir;
use uuid::Uuid;

use crate::{State, state::{InstanceLink, libraries::{self, InstanceFormat, InstanceJson}}};

const MAX_INSTANCES: usize = 10_000;
const MAX_JOBS: usize = 32;
const COPY_BUFFER: usize = 256 * 1024;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourcePreview {
	pub source_id: String,
	pub database_path: String,
	pub data_path: String,
	pub profiles_path: Option<String>,
	pub schema: String,
	pub instances: Vec<Candidate>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceDiscovery {
	pub database_path: Option<String>,
	pub data_path: Option<String>,
	pub preview: Option<SourcePreview>,
	pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
	pub id: String,
	pub name: String,
	pub game_version: Option<String>,
	pub loader: Option<String>,
	pub loader_version: Option<String>,
	pub importable: bool,
	pub issues: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
	pub source_id: String,
	pub instance_id: String,
	pub name: String,
	pub path: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failed {
	pub id: String,
	pub message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
	pub job_id: String,
	pub phase: String,
	pub current: Option<String>,
	pub completed: u32,
	pub total: u32,
	pub bytes_copied: u64,
	pub imported: Vec<Imported>,
	pub failed: Vec<Failed>,
	pub cancelled: bool,
	pub done: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("导入已取消")]
struct ImportCancelled;

struct Job {
	cancel: AtomicBool,
	snapshot: Mutex<Snapshot>,
}

impl Job {
	fn update(&self, update: impl FnOnce(&mut Snapshot)) {
		// A poisoned status lock must not strand a job permanently in progress.
		update(&mut self.snapshot.lock().unwrap_or_else(|e| e.into_inner()));
	}

	fn check(&self) -> anyhow::Result<()> {
		if self.cancel.load(Ordering::Acquire) { return Err(ImportCancelled.into()); }
		Ok(())
	}
}

static JOBS: LazyLock<Mutex<HashMap<String, Arc<Job>>>> =
	LazyLock::new(|| Mutex::new(HashMap::new()));

struct Record {
	candidate: Candidate,
	path: String,
	link: InstanceLink,
}

struct Source {
	preview: SourcePreview,
	records: Vec<Record>,
	data: PathBuf,
	profiles: PathBuf,
}

pub async fn inspect_source(database_path: String, data_path: String) -> crate::Result<SourcePreview> {
	Ok(load_source(database_path, data_path, None).await?.preview)
}

fn default_source_data_path(schema: &str, database: &Path) -> anyhow::Result<PathBuf> {
    if schema == "profiles" {
        return Ok(database.parent().context("数据库没有父目录")?.to_path_buf());
    }
    Ok(dirs::home_dir().context("无法确定用户主目录，请手动选择游戏数据根")?
        .join("Minecraft").join("Modrinth"))
}

pub fn known_database_candidates() -> Vec<PathBuf> {
    if cfg!(debug_assertions) { return Vec::new(); }
    let mut candidates = Vec::new();
    for base in [dirs::data_dir(), dirs::config_dir()].into_iter().flatten() {
        candidates.push(base.join("ModrinthApp").join("app.db"));
        candidates.push(base.join("com.modrinth.theseus").join("app.db"));
    }
    candidates
}

pub async fn discover_source(database_path: Option<String>) -> SourceDiscovery {
    let candidates = database_path.filter(|path| !path.trim().is_empty())
        .map(|path| vec![PathBuf::from(path)]).unwrap_or_else(known_database_candidates);
    let mut message = None;
    for database in candidates {
        let database = if database.is_dir() { database.join("app.db") } else { database };
        if !database.is_file() { continue; }
        match read_database(database.to_string_lossy().into_owned(), None).await {
            Ok((database, schema, _, custom)) => {
                let data = custom.map(PathBuf::from)
                    .map(Ok).unwrap_or_else(|| default_source_data_path(&schema, &database));
                return SourceDiscovery {
                    database_path: Some(database.to_string_lossy().into_owned()),
                    data_path: data.ok().map(|path| path.to_string_lossy().into_owned()),
                    preview: None,
                    message: Some("已读取数据库中的路径候选；请确认或修改游戏数据根，再预览实例。尚未读取该根中的实例文件。".into()),
                };
            },
            Err(error) => message = Some(format!("数据库不可用：{error:#}")),
        }
    }
    SourceDiscovery { database_path: None, data_path: None, preview: None,
        message: message.or_else(|| Some(if cfg!(debug_assertions) {
            "开发模式不自动读取生产数据，请手动选择 app.db。"
        } else {
            "未在官方默认位置找到可用数据库，请手动选择 app.db。"
        }.into())) }
}

pub async fn start_adoption(database_path: String, data_path: String, expected_source_id: String) -> crate::Result<String> {
	let id = Uuid::new_v4().to_string();
	let job = Arc::new(Job {
		cancel: AtomicBool::new(false),
		snapshot: Mutex::new(Snapshot {
			job_id: id.clone(), phase: "queued".into(), current: None,
			completed: 0, total: 0, bytes_copied: 0,
			imported: Vec::new(), failed: Vec::new(),
			cancelled: false, done: false,
		}),
	});
	{
		let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
		ensure!(jobs.len() < MAX_JOBS, "导入任务历史已满，请重启启动器后再创建新任务");
		ensure!(!jobs.values().any(|job| !job.snapshot.lock().unwrap_or_else(|e| e.into_inner()).done),
			"另一个 Modrinth 导入任务尚未结束");
		jobs.insert(id.clone(), job.clone());
	}
	tokio::spawn(async move {
		let result = run_adoption(&job, database_path, data_path, expected_source_id).await;
		job.update(|snapshot| {
			snapshot.cancelled = job.cancel.load(Ordering::Acquire);
			if let Err(error) = result {
				if !error.is::<ImportCancelled>() {
					for record in &snapshot.failed {
						tracing::warn!(instance_id = %record.id, "Modrinth 原地接入失败：{}", record.message);
					}
                    snapshot.failed.push(Failed { id: String::new(), message: format!("Modrinth 来源接入或库注册失败（已写 sidecar 保留，可重试）：{error:#}") });
				}
			}
			snapshot.phase = if snapshot.cancelled { "cancelled" } else if snapshot.failed.is_empty() { "completed" } else { "completed_with_errors" }.into();
			snapshot.current = None;
			snapshot.done = true;
		});
	});
	Ok(id)
}

pub fn import_status(job_id: String) -> crate::Result<Snapshot> {
	let job = find_job(&job_id)?;
	let snapshot = job.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone();
	Ok(snapshot)
}

pub fn cancel_import(job_id: String) -> crate::Result<()> {
	let job = find_job(&job_id)?;
	let snapshot = job.snapshot.lock().unwrap_or_else(|e| e.into_inner());
	if !snapshot.done {
		job.cancel.store(true, Ordering::Release);
	}
	Ok(())
}

fn find_job(id: &str) -> anyhow::Result<Arc<Job>> {
	JOBS.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
		.context("找不到该 Modrinth 导入任务；任务历史仅保留在本次启动器进程中")
}

async fn run_adoption(job: &Arc<Job>, database: String, data: String, expected_source_id: String) -> anyhow::Result<()> {
	let state = State::get().await?;
    let _admission = state.installs.admission.lock().await;
    ensure!(state.process_manager.get_all().is_empty(), "请先关闭所有游戏再接入");
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM install_jobs WHERE status IN ('queued', 'running')")
        .fetch_one(&state.pool).await?;
    ensure!(pending == 0, "请先完成后台安装任务再原地接入");
	job.check()?;
	job.update(|snapshot| snapshot.phase = "inspecting".into());
	let source = load_source(database, data, Some(job.clone())).await?;
    ensure!(source.preview.source_id == expected_source_id, "来源实例或元数据在预览后发生变化，请返回来源页重新预览全部实例");
    {
        let config = libraries::get_libraries_config(&state).await?;
        ensure!(!config.libraries.iter().any(|library| library.format != InstanceFormat::Modrinth
            && libraries::library_paths_equal(Path::new(&library.path), &source.profiles)),
            "来源 profiles 已注册为不兼容库格式，不能自动接入");
    }
	ensure!(!source.records.is_empty(), "来源数据库中没有可接入的实例");
	job.update(|snapshot| {
		snapshot.total = source.records.len() as u32;
	});
	for record in &source.records {
        if job.check().is_err() { break; }
		job.update(|snapshot| {
			snapshot.phase = "adopting".into();
			snapshot.current = Some(record.candidate.name.clone());
		});
		let result = if record.candidate.importable {
			let job = job.clone();
			let data = source.data.clone();
			let profiles = source.profiles.clone();
			let candidate = record.candidate.clone();
			let relative = record.path.clone();
			let link = record.link.clone();
			tokio::task::spawn_blocking(move || adopt_instance(&job, &data, &profiles, &relative, &candidate, &link)).await?
		} else {
			Err(anyhow::anyhow!(record.candidate.issues.join("；")))
		};
		match result {
			Ok(imported) => {
				job.update(|snapshot| {
					snapshot.imported.push(imported);
					snapshot.completed += 1;
				});
				libraries::invalidate_instance_list_cache();
			},
			Err(error) => {
				if error.is::<ImportCancelled>() { break; }
				job.update(|snapshot| {
					snapshot.failed.push(Failed {
						id: record.candidate.id.clone(),
						message: format!("Modrinth 实例原地接入失败：{error:#}"),
					});
					snapshot.completed += 1;
				});
			},
		}
	}
    let imported = job.snapshot.lock().unwrap_or_else(|e| e.into_inner()).imported.clone();
    if !imported.is_empty() {
        ensure!(checked_existing(&source.data)? == source.data
            && profiles_path(&source.data)? == source.profiles,
            "来源数据根在库注册前发生变化；已写 sidecar 保留，请核对后重试");
        job.update(|snapshot| snapshot.phase = "registering".into());
        let _registry = libraries::lock_registry().await;
        let mut config = libraries::get_libraries_config(&state).await?;
        let path = source.profiles.to_str().context("库路径必须为 UTF-8")?.to_owned();
        let registered = if let Some(existing) = config.libraries.iter().find(|library|
            libraries::library_paths_equal(Path::new(&library.path), &source.profiles)) {
            ensure!(existing.format == InstanceFormat::Modrinth, "来源 profiles 已注册为不兼容的库格式；sidecar 已保留，可修复后重试");
            existing.path.clone()
        } else {
            config.libraries.push(libraries::LibraryInfo {
                name: "Modrinth App".into(), path: path.clone(), format: InstanceFormat::Modrinth,
            });
            path
        };
        config.active_library_path = Some(registered);
        libraries::save_libraries_config(&state, &config).await?;
        for instance in &imported {
            crate::state::instances::watcher::watch_existing_instance_folder(
                &instance.instance_id, &instance.path, &state.file_watcher, &state.directories,
            ).await;
            crate::event::emit::emit_instance(&instance.instance_id, crate::event::InstancePayloadType::Created).await?;
        }
        crate::emit_library_changed().await?;
    }
	Ok(())
}

fn adopt_instance(
	job: &Job,
	data: &Path,
	profiles: &Path,
	relative: &str,
	candidate: &Candidate,
	link: &InstanceLink,
) -> anyhow::Result<Imported> {
	job.check()?;
	let instance = instance_source(data, relative)?;
	ensure!(instance.starts_with(profiles) && instance != profiles, "实例目录必须是 profiles 的后代");
    if let Some(existing) = read_existing_celestial_sidecar(&instance)? {
        ensure!(existing.game_version == candidate.game_version && existing.loader == candidate.loader
            && existing.loader_version == candidate.loader_version,
            "现有 Celestial sidecar 的游戏或加载器版本与来源不一致，不能覆盖");
        ensure!(sidecar_link_compatible(&existing, link), "现有 sidecar 无法保留来源整合包关联，不能覆盖，请先解决冲突");
    } else {
		let json = InstanceJson {
			name: Some(candidate.name.clone()),
			created: libraries::dir_created_time(&instance),
			game_version: candidate.game_version.clone(),
			loader: candidate.loader.clone(),
			loader_version: candidate.loader_version.clone(),
			link: Some(link.clone()),
			install_stage: "installed".into(),
			library_format: InstanceFormat::Modrinth,
			..InstanceJson::default()
		};
		job.check()?;
		ensure!(instance_source(data, relative)? == instance, "实例目录在接入期间发生变化");
		write_instance_sidecar_no_replace(&instance, &json)?;
	}
	ensure!(instance_source(data, relative)? == instance, "实例目录在接入期间发生变化");
	let path = instance.to_str().context("实例路径必须是有效的 UTF-8 编码")?.to_owned();
	Ok(Imported {
		source_id: candidate.id.clone(),
		instance_id: libraries::instance_id_from_path(&path),
		name: candidate.name.clone(),
		path,
	})
}

// Explicit roots may be absolute, but must not contain traversal or linked ancestors.
fn checked_existing(path: &Path) -> anyhow::Result<PathBuf> {
	ensure!(path.is_absolute(), "请明确选择绝对路径：{}", path.display());
	ensure!(!path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)),
		"路径不得包含向上跳转或当前目录分量：{}", path.display());
	for ancestor in path.ancestors() {
		let metadata = fs::symlink_metadata(ancestor)
			.with_context(|| format!("无法检查路径 {}", ancestor.display()))?;
		ensure!(!is_link(&metadata), "不允许使用符号链接、目录联接或重解析点：{}", ancestor.display());
	}
	Ok(dunce::canonicalize(path)?)
}

fn is_link(metadata: &Metadata) -> bool {
	#[cfg(windows)]
	{
		use std::os::windows::fs::MetadataExt;
		metadata.file_attributes() & 0x400 != 0
	}
	#[cfg(not(windows))]
	{ metadata.file_type().is_symlink() }
}

fn relative_path(value: &str) -> anyhow::Result<PathBuf> {
    ensure!(path_util::is_safe_file_name(value)
        && value.trim() == value && !value.ends_with('.')
        && !value.chars().any(|character| character.is_control() || "<>:\"|?*".contains(character)),
        "实例目录名称不安全；实例必须直接位于 profiles 下");
    Ok(PathBuf::from(value))
}

#[cfg(test)]
fn ensure_disjoint(first: &Path, second: &Path) -> anyhow::Result<()> {
	ensure!(!first.starts_with(second) && !second.starts_with(first),
		"源目录与目标目录必须相互独立，不得相同或互相包含");
	Ok(())
}

fn instance_source(data: &Path, relative: &str) -> anyhow::Result<PathBuf> {
	let relative = relative_path(relative)?;
    ensure!(relative.components().count() == 1, "实例必须直接位于 profiles 下，不支持嵌套目录");
	let profiles = checked_existing(&data.join("profiles"))?;
	ensure!(profiles.starts_with(data), "profiles 目录越出了所选数据目录");
	let path = checked_existing(&profiles.join(relative))?;
	ensure!(path.starts_with(&profiles) && path != profiles && path.is_dir(), "源实例目录无效或越界");
	Ok(path)
}

fn open_source(path: &Path) -> anyhow::Result<File> {
	let canonical = checked_existing(path)?;
	let mut options = OpenOptions::new();
	options.read(true);
	#[cfg(windows)]
	{
		use std::os::windows::fs::OpenOptionsExt;
		// Read sharing only: refuse an existing writer, and deny writes/deletion while open.
		options.share_mode(1).custom_flags(0x0020_0000);
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
	}
	let file = options.open(path).with_context(|| format!("源文件被占用或无法读取，请先关闭 Modrinth App 和游戏：{}", path.display()))?;
	let metadata = file.metadata()?;
	ensure!(metadata.is_file() && !is_link(&metadata), "只允许读取普通源文件");
	ensure!(checked_existing(path)? == canonical && same_identity(&metadata, &fs::symlink_metadata(path)?), "打开源文件期间路径发生变化");
	Ok(file)
}

fn same_identity(a: &Metadata, b: &Metadata) -> bool {
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		a.dev() == b.dev() && a.ino() == b.ino()
	}
	#[cfg(not(unix))]
	{ a.len() == b.len() && a.created().ok() == b.created().ok() && a.modified().ok() == b.modified().ok() }
}

fn require_unlocked(file: &File) -> anyhow::Result<()> {
	#[cfg(unix)]
	{
		use std::os::fd::AsRawFd;
		// SQLite uses POSIX record locks, not flock. GETLK does not acquire a lock
		// or write the database. Any existing reader/writer is a reason to stop.
		let mut lock: libc::flock = unsafe { std::mem::zeroed() };
		lock.l_type = libc::F_WRLCK as _;
		lock.l_whence = libc::SEEK_SET as _;
		let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) };
		ensure!(result != -1, "无法确认源数据库的锁定状态：{}", std::io::Error::last_os_error());
		ensure!(lock.l_type == libc::F_UNLCK as _, "源数据库仍被占用，请先关闭 Modrinth App 和游戏");
	}
	#[cfg(not(unix))]
	let _ = file;
	Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
	size: u64,
	modified: SystemTime,
	hash: [u8; 32],
}

fn fingerprint(file: &mut File, job: Option<&Job>) -> anyhow::Result<Stamp> {
	let before = file.metadata()?;
	file.seek(SeekFrom::Start(0))?;
	let mut hash = Sha256::new();
	let mut buffer = vec![0; COPY_BUFFER];
	loop {
		if let Some(job) = job { job.check()?; }
		let read = file.read(&mut buffer)?;
		if read == 0 { break; }
		hash.update(&buffer[..read]);
	}
	let after = file.metadata()?;
	ensure!(before.len() == after.len() && before.modified()? == after.modified()?, "读取期间源文件发生变化");
	Ok(Stamp { size: after.len(), modified: after.modified()?, hash: hash.finalize().into() })
}

fn sidecar(database: &Path, suffix: &str) -> PathBuf {
	let mut name = database.as_os_str().to_os_string();
	name.push(suffix);
	PathBuf::from(name)
}

fn reject_rollback_journal(database: &Path) -> anyhow::Result<()> {
	match fs::symlink_metadata(sidecar(database, "-journal")) {
		Ok(_) => bail!("源数据库存在回滚日志，请正常关闭 Modrinth App 后再预览"),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
		Err(error) => Err(error.into()),
	}
}

struct DatabaseSnapshot {
	directory: TempDir,
	path: PathBuf,
	database: PathBuf,
	// Keep source handles (and Windows share restrictions) until query completion.
	files: Vec<(PathBuf, File, Stamp)>,
}

impl DatabaseSnapshot {
	fn capture(database: PathBuf, job: Option<&Job>) -> anyhow::Result<Self> {
		reject_rollback_journal(&database)?;
		let directory = tempfile::Builder::new().prefix("celestial-modrinth-db-").tempdir()?;
		let path = directory.path().join("app.db");
		let mut files = Vec::new();
		for suffix in ["", "-wal"] {
			let source_path = sidecar(&database, suffix);
			if suffix == "-wal" {
				match fs::symlink_metadata(&source_path) {
					Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
					Err(e) => return Err(e.into()),
					Ok(_) => {},
				}
			}
			let mut file = open_source(&source_path)?;
			require_unlocked(&file)?;
			let stamp = fingerprint(&mut file, job)?;
			files.push((source_path, file, stamp));
		}
		for (source_path, file, before) in &mut files {
			if let Some(job) = job { job.check()?; }
			let destination = if source_path.as_path() == database.as_path() { path.clone() } else { sidecar(&path, "-wal") };
			let mut output = OpenOptions::new().write(true).create_new(true).open(destination)?;
			file.seek(SeekFrom::Start(0))?;
			let mut buffer = vec![0; COPY_BUFFER];
			let mut digest = Sha256::new();
			loop {
				if let Some(job) = job { job.check()?; }
				let count = file.read(&mut buffer)?;
				if count == 0 { break; }
				output.write_all(&buffer[..count])?;
				digest.update(&buffer[..count]);
			}
			output.sync_all()?;
			let hash: [u8; 32] = digest.finalize().into();
			ensure!(hash == before.hash && fingerprint(file, job)? == *before, "创建快照期间源数据库或 WAL 发生变化，请关闭 Modrinth App 后重试");
		}
		let mut snapshot = Self { directory, path, database, files };
		snapshot.verify(job)?;
		Ok(snapshot)
	}

	fn verify(&mut self, job: Option<&Job>) -> anyhow::Result<()> {
		reject_rollback_journal(&self.database)?;
		let had_wal = self.files.len() == 2;
		let has_wal = match fs::symlink_metadata(sidecar(&self.database, "-wal")) {
			Ok(_) => true,
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
			Err(e) => return Err(e.into()),
		};
		ensure!(had_wal == has_wal, "预览期间源 WAL 出现或消失，请关闭 Modrinth App 后重试");
		for (path, file, before) in &mut self.files {
			require_unlocked(file)?;
			let metadata = fs::symlink_metadata(&*path)?;
			ensure!(!is_link(&metadata) && same_identity(&metadata, &file.metadata()?), "源数据库路径发生变化");
			ensure!(fingerprint(file, job)? == *before, "源数据库或 WAL 发生变化，请关闭 Modrinth App 后重试");
		}
		Ok(())
	}
}

async fn read_database(database: String, job: Option<Arc<Job>>) -> anyhow::Result<(PathBuf, String, Vec<Record>, Option<String>)> {
	let job_copy = job.clone();
	let (database, mut snapshot) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
		let input = checked_existing(Path::new(&database))?;
		let database = if input.is_dir() { checked_existing(&input.join("app.db"))? } else { input };
		ensure!(database.file_name().is_some_and(|n| n == "app.db"), "请选择 app.db 文件或其所在目录");
        if let Some(state) = State::get_if_initialized() {
            let own = checked_existing(&state.directories.settings_dir.join("app.db"))?;
            ensure!(database != own, "不能将 Celestial 自身数据库当作 Modrinth 来源");
        }
		let snapshot = DatabaseSnapshot::capture(database.clone(), job_copy.as_deref())?;
		Ok((database, snapshot))
	}).await??;
	// SQLite may rebuild SHM in this private writable directory. The source SHM
	// is neither needed nor opened. Do not use immutable: it would discard WAL.
	let options = SqliteConnectOptions::new().filename(&snapshot.path)
		.read_only(true).create_if_missing(false).busy_timeout(Duration::ZERO)
		.pragma("query_only", "ON").pragma("trusted_schema", "OFF")
		.disable_statement_logging();
	let connection = SqliteConnection::connect_with(&options).await;
	let result = match connection {
		Ok(mut connection) => {
			let result = read_records(&mut connection).await;
			// Close and join the SQLite worker before removing the snapshot on Windows,
			// including every schema/query error path. No pool owns hidden handles.
			let closed = connection.close().await;
			match (result, closed) {
				(Ok(value), Ok(())) => Ok(value),
				(Err(error), _) => Err(error),
				(_, Err(error)) => Err(error.into()),
			}
		},
		Err(error) => Err(error.into()),
	};
	let job_copy = job.clone();
	let checked = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
		let verify = snapshot.verify(job_copy.as_deref());
		// Drop source handles first; the private directory never outlives inspection.
		snapshot.files.clear();
		let cleanup = snapshot.directory.close();
		match (verify, cleanup) {
			(Ok(()), Ok(())) => Ok(()),
			(Err(error), Ok(())) => Err(error),
			(Ok(()), Err(error)) => Err(error).context("无法删除私有数据库快照"),
			(Err(error), Err(cleanup)) => Err(anyhow::anyhow!("{error:#}；同时无法删除私有数据库快照：{cleanup}")),
		}
	}).await?;
	checked?;
    let (schema, records, custom) = result?;
    Ok((database, schema, records, custom))
}

async fn load_source(database: String, data: String, job: Option<Arc<Job>>) -> anyhow::Result<Source> {
    ensure!(!data.trim().is_empty(), "请先确认数据库提供的游戏数据根路径");
    let (database, schema, mut records, _) = read_database(database, job.clone()).await?;

	let (data, profiles) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let candidate = PathBuf::from(data);
		let data = checked_existing(&candidate)?;
		ensure!(data.is_dir(), "游戏数据路径必须是目录");
		let profiles = profiles_path(&data)?;
		Ok((data, profiles))
	}).await??;
	let data_copy = data.clone();
	let profiles_copy = profiles.clone();
	let job_copy = job.clone();
	records = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
		let mut ids = HashMap::new();
		let mut paths = HashMap::new();
		for record in &records {
			*ids.entry(record.candidate.id.clone()).or_insert(0) += 1;
			*paths.entry(record.path.to_ascii_lowercase().replace('\\', "/")).or_insert(0) += 1;
		}
		for record in &mut records {
			if let Some(job) = job_copy.as_deref() { job.check()?; }
			let candidate = &mut record.candidate;
			if ids[&candidate.id] != 1 || paths[&record.path.to_ascii_lowercase().replace('\\', "/")] != 1 {
				candidate.issues.push("源数据库中存在重复的实例标识或目录".into());
			}
			candidate.importable = false;
            let instance = match instance_source(&data_copy, &record.path) {
				Ok(path) => path,
				Err(error) => {
					candidate.issues.push(format!("源实例目录无法接入：{error:#}"));
					continue;
				}
			};
			if !instance.starts_with(&profiles_copy) {
				candidate.issues.push("源实例目录越出了 profiles 文件夹".into());
				continue;
			}
			match fs::symlink_metadata(instance.join("instance.json")) {
				Ok(metadata) if is_link(&metadata) || !metadata.is_file() => candidate.issues.push("现有 instance.json 不是普通文件".into()),
				Ok(_) => match read_existing_celestial_sidecar(&instance) {
                    Ok(Some(existing)) if existing.game_version != candidate.game_version || existing.loader != candidate.loader
                        || existing.loader_version != candidate.loader_version => candidate.issues.push("现有 sidecar 与来源版本不兼容，不能覆盖".into()),
                    Ok(Some(existing)) if !sidecar_link_compatible(&existing, &record.link) =>
                        candidate.issues.push("现有 sidecar 无法保留来源整合包关联，不能覆盖，请先解决冲突".into()),
                    Err(error) => candidate.issues.push(format!("现有 instance.json 无法安全保留：{error:#}")),
                    _ => {},
                },
				Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
				Err(error) => candidate.issues.push(format!("无法检查现有 instance.json：{error}")),
			}
			candidate.importable = candidate.issues.is_empty();
		}
		Ok(records)
	}).await??;
	let mut hash = Sha256::new();
	hash.update(database.to_string_lossy().as_bytes());
	hash.update([0]);
	hash.update(data.to_string_lossy().as_bytes());
    for record in &records {
        hash.update(serde_json::to_vec(&(&record.candidate, &record.path, &record.link))?);
        hash.update([0]);
    }
	let source_id = format!("modrinth:{}", crate::util::content_hash::encode_hex(hash.finalize().as_slice()));
	let preview = SourcePreview {
		source_id, database_path: database.to_string_lossy().into_owned(),
		data_path: data.to_string_lossy().into_owned(), profiles_path: Some(profiles.to_string_lossy().into_owned()),
		schema, instances: records.iter().map(|record| record.candidate.clone()).collect(),
	};
	Ok(Source { preview, records, data, profiles })
}

async fn columns(connection: &mut SqliteConnection, table: &str) -> anyhow::Result<HashSet<String>> {
	let exists: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?")
		.bind(table).fetch_one(&mut *connection).await?;
	if exists == 0 { return Ok(HashSet::new()); }
	Ok(sqlx::query_scalar::<_, String>("SELECT name FROM pragma_table_info(?)")
		.bind(table).fetch_all(&mut *connection).await?.into_iter().collect())
}

fn require_columns(columns: &HashSet<String>, required: &[&str], table: &str) -> anyhow::Result<()> {
	for column in required {
		ensure!(columns.contains(*column), "不支持的 Modrinth 数据库结构：缺少 {table}.{column} 列");
	}
	Ok(())
}

async fn configured_data_path(connection: &mut SqliteConnection) -> anyhow::Result<Option<String>> {
	let settings = columns(connection, "settings").await?;
	if !settings.contains("custom_dir") {
		return Ok(None);
	}
	let row = sqlx::query("SELECT custom_dir FROM settings LIMIT 1")
		.fetch_optional(&mut *connection).await?;
    let value = row.map(|row| row.try_get::<Option<String>, _>("custom_dir")).transpose()?.flatten();
    Ok(value.filter(|path| !path.trim().is_empty()))
}

fn read_existing_celestial_sidecar(instance: &Path) -> anyhow::Result<Option<InstanceJson>> {
	let path = instance.join("instance.json");
	match fs::symlink_metadata(&path) {
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
		Err(error) => return Err(error.into()),
		Ok(metadata) => ensure!(!is_link(&metadata) && metadata.is_file(), "现有 instance.json 不是普通文件"),
	}
	let file = open_source(&path)?;
	let mut bytes = Vec::new();
	file.take(2 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
	ensure!(bytes.len() <= 2 * 1024 * 1024, "现有 instance.json 超过大小限制");
	let value: Value = serde_json::from_slice(&bytes).context("现有 instance.json 不是有效 JSON")?;
	ensure!(value.get("install_stage").is_some() && value.get("library_format").is_some(),
		"现有 instance.json 不是 Celestial Launcher 格式，不能覆盖");
	let json = serde_json::from_value::<InstanceJson>(value).context("现有 Celestial instance.json 格式不兼容")?;
	ensure!(json.library_format == InstanceFormat::Modrinth, "现有 instance.json 属于其他库格式，不能覆盖");
    ensure!(!json.quarantined && json.install_stage == "installed", "现有 sidecar 隔离或安装状态不兼容，不能自动接入");
	Ok(Some(json))
}

fn sidecar_link_compatible(existing: &InstanceJson, source: &InstanceLink) -> bool {
    if matches!(source, InstanceLink::Unmanaged) {
        return true;
    }
    match (existing.link.as_ref().map(serde_json::to_value), serde_json::to_value(source)) {
        (Some(Ok(existing)), Ok(source)) => existing == source,
        _ => false,
    }
}

fn write_instance_sidecar_no_replace(instance: &Path, json: &InstanceJson) -> anyhow::Result<()> {
	let bytes = serde_json::to_vec_pretty(json)?;
	let mut temp = tempfile::NamedTempFile::new_in(instance)?;
	temp.write_all(&bytes)?;
	temp.as_file().sync_all()?;
	temp.persist_noclobber(instance.join("instance.json"))
		.map_err(|error| anyhow::anyhow!("instance.json 已存在或无法安全发布：{}", error.error))?;
	Ok(())
}

fn profiles_path(data: &Path) -> anyhow::Result<PathBuf> {
	let data = checked_existing(data)?;
	ensure!(data.is_dir(), "游戏数据路径必须是目录");
	let profiles = checked_existing(&data.join("profiles"))
		.context("游戏数据根目录下未找到安全的 profiles 文件夹")?;
	ensure!(profiles.is_dir() && profiles.starts_with(&data), "profiles 必须是游戏数据根目录中的文件夹");
	Ok(profiles)
}

async fn read_records(connection: &mut SqliteConnection) -> anyhow::Result<(String, Vec<Record>, Option<String>)> {
	let instances = columns(connection, "instances").await?;
	let profiles = columns(connection, "profiles").await?;
	let modern = !instances.is_empty();
	let query = if modern {
		require_columns(&instances, &["id", "path", "name", "install_stage", "applied_content_set_id"], "instances")?;
		let sets = columns(connection, "instance_content_sets").await?;
		require_columns(&sets, &["id", "instance_id", "game_version", "loader", "loader_version"], "instance_content_sets")?;
		"SELECT i.id, i.path, i.name, i.install_stage, cs.game_version, cs.loader, cs.loader_version, cs.id AS matched_set FROM instances i LEFT JOIN instance_content_sets cs ON cs.id = i.applied_content_set_id AND cs.instance_id = i.id ORDER BY i.id LIMIT 10001"
	} else {
		require_columns(&profiles, &["path", "name", "install_stage", "game_version", "mod_loader", "mod_loader_version"], "profiles")?;
		"SELECT path AS id, path, name, install_stage, game_version, mod_loader AS loader, mod_loader_version AS loader_version, NULL AS matched_set FROM profiles ORDER BY path LIMIT 10001"
	};
	let rows = sqlx::query(query).fetch_all(&mut *connection).await?;
	ensure!(rows.len() <= MAX_INSTANCES, "源实例过多，无法安全预览；最多支持 10000 个实例");
	let mut records = Vec::new();
	for row in rows {
		let mut candidate = Candidate {
			id: row.try_get::<Option<String>, _>("id")?.unwrap_or_default(),
            name: row.try_get::<Option<String>, _>("name")?.unwrap_or_else(|| "无名称实例".into()), game_version: row.try_get("game_version")?,
			loader: row.try_get("loader")?, loader_version: row.try_get("loader_version")?, importable: false, issues: Vec::new(),
		};
        if row.try_get::<Option<String>, _>("install_stage")?.as_deref() != Some("installed") {
            candidate.issues.push("来源实例尚未完成安装或状态异常，不能作为已安装实例接入".into());
        }
		if modern && row.try_get::<Option<String>, _>("matched_set")?.is_none() {
			candidate.issues.push("已应用内容集不存在，或内容集属于其他实例".into());
		}
		if candidate.id.trim().is_empty() || candidate.name.trim().is_empty() {
			candidate.issues.push("实例标识或名称缺失".into());
		}
		if !candidate.game_version.as_deref().is_some_and(valid_version) {
			candidate.issues.push("Minecraft 版本缺失或无效，导入时不会联网补齐".into());
		}
		match candidate.loader.as_deref() {
			Some("vanilla") => {
				if candidate.loader_version.as_deref().is_some_and(|v| !v.is_empty()) {
					candidate.issues.push("原版实例却包含加载器版本，源元数据不一致".into());
				}
			},
			Some("fabric" | "quilt" | "forge" | "neoforge") => {
				if !candidate.loader_version.as_deref().is_some_and(valid_version) {
					candidate.issues.push("加载器版本缺失或无效，导入时不会联网补齐".into());
				}
			},
			_ => candidate.issues.push("加载器缺失或不受支持，不会默认按原版导入".into()),
		}
		records.push(Record { candidate, path: row.try_get::<Option<String>, _>("path")?.unwrap_or_default(), link: InstanceLink::Unmanaged });
	}
	if modern {
		let links = columns(connection, "instance_links").await?;
		if !links.is_empty() {
			require_columns(&links, &["instance_id", "link_kind", "modrinth_project_id", "modrinth_version_id"], "instance_links")?;
			let links = sqlx::query("SELECT instance_id, link_kind, modrinth_project_id, modrinth_version_id FROM instance_links ORDER BY instance_id, link_kind LIMIT 10001")
				.fetch_all(&mut *connection).await?;
			ensure!(links.len() <= MAX_INSTANCES, "源整合包关联数量过多");
			let mut linked = HashSet::new();
			for row in links {
				let id: String = row.try_get("instance_id")?;
				ensure!(linked.insert(id.clone()), "源整合包关联存在重复记录");
				if let Some(record) = records.iter_mut().find(|r| r.candidate.id == id) {
                    match row.try_get::<String, _>("link_kind")?.as_str() {
                        "unmanaged" => {},
                        "modrinth_modpack" => {
                            if let Some(link) = modpack_link(row.try_get("modrinth_project_id")?, row.try_get("modrinth_version_id")?) {
                                record.link = link;
                            } else {
                                record.candidate.issues.push("Modrinth 整合包项目或版本关联无效".into());
                            }
                        },
                        kind => record.candidate.issues.push(format!("来源关联类型 {kind} 暂不支持安全接入，不会丢弃关联后按普通实例接入")),
                    }
				}
			}
		}
	} else if profiles.contains("linked_project_id") && profiles.contains("linked_version_id") {
		let links = sqlx::query("SELECT path, linked_project_id, linked_version_id FROM profiles LIMIT 10001")
			.fetch_all(&mut *connection).await?;
		for row in links {
			let path: String = row.try_get("path")?;
			if let Some(record) = records.iter_mut().find(|r| r.path == path) {
				let project: Option<String> = row.try_get("linked_project_id")?;
				let version: Option<String> = row.try_get("linked_version_id")?;
                if let Some(link) = modpack_link(project.clone(), version.clone()) {
                    record.link = link;
                } else if let Some(project_id) = project.as_ref().filter(|id| valid_modrinth_id(id))
                    && version.as_deref().is_none_or(str::is_empty) {
                    record.link = InstanceLink::ServerProject { project_id: project_id.clone() };
                } else if project.as_deref().is_some_and(|value| !value.is_empty())
                    || version.as_deref().is_some_and(|value| !value.is_empty()) {
                    record.candidate.issues.push("旧版项目或整合包关联无效，不能安全保留".into());
                }
			}
		}
	}
	let configured_data_path = configured_data_path(connection).await?;
	Ok((if modern { "instances-content-sets" } else { "profiles" }.into(), records, configured_data_path))
}

fn valid_version(value: &str) -> bool {
	!value.is_empty() && value.len() <= 256 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
		&& value != "." && value != ".."
}

fn modpack_link(project: Option<String>, version: Option<String>) -> Option<InstanceLink> {
	match (project, version) {
		(Some(project_id), Some(version_id)) if valid_modrinth_id(&project_id) && valid_modrinth_id(&version_id) => {
			Some(InstanceLink::ModrinthModpack { project_id, version_id })
		},
		_ => None,
	}
}

fn valid_modrinth_id(value: &str) -> bool {
	value.len() == 8 && value.bytes().all(|c| c.is_ascii_alphanumeric())
}

// Source credentials and executable overrides are intentionally not part of the mapped metadata.
#[cfg(test)]
mod tests {
	use super::*;
	use sqlx::sqlite::SqliteJournalMode;

	fn job() -> Arc<Job> {
		Arc::new(Job {
			cancel: AtomicBool::new(false),
			snapshot: Mutex::new(Snapshot {
				job_id: "synthetic".into(), phase: "queued".into(), current: None,
				completed: 0, total: 2, bytes_copied: 0, imported: vec![], failed: vec![],
				cancelled: false, done: false,
			}),
		})
	}

	async fn fixture(modern: bool) -> TempDir {
		let directory = tempfile::tempdir().unwrap();
		fs::create_dir_all(directory.path().join("data/profiles/one/mods")).unwrap();
		fs::write(directory.path().join("data/profiles/one/mods/example.jar"), b"independent game bytes").unwrap();
		fs::write(directory.path().join("data/profiles/one/usercache.json"), b"do not import identity").unwrap();
		let mut connection = SqliteConnection::connect_with(
			&SqliteConnectOptions::new().filename(directory.path().join("app.db"))
				.create_if_missing(true).journal_mode(SqliteJournalMode::Delete).disable_statement_logging(),
		).await.unwrap();
		let statements = if modern {
			vec![
				"CREATE TABLE instances (id TEXT, path TEXT, name TEXT, applied_content_set_id TEXT, unrelated TEXT, install_stage TEXT DEFAULT 'installed')",
				"CREATE TABLE instance_content_sets (id TEXT, instance_id TEXT, game_version TEXT, loader TEXT, loader_version TEXT)",
				"CREATE TABLE instance_links (instance_id TEXT, link_kind TEXT, modrinth_project_id TEXT, modrinth_version_id TEXT)",
				"INSERT INTO instances (id, path, name, applied_content_set_id, unrelated) VALUES ('new-id', 'one', 'New instance', 'set-id', 'ignored')",
				"INSERT INTO instance_content_sets VALUES ('set-id', 'new-id', '1.21.1', 'fabric', '0.16.9')",
				"INSERT INTO instance_links VALUES ('new-id', 'modrinth_modpack', 'AbCd1234', 'EfGh5678')",
			]
		} else {
			vec![
				"CREATE TABLE profiles (path TEXT, name TEXT, game_version TEXT, mod_loader TEXT, mod_loader_version TEXT, linked_project_id TEXT, linked_version_id TEXT, override_hook_pre_launch TEXT, unrelated TEXT, install_stage TEXT DEFAULT 'installed')",
				"INSERT INTO profiles (path, name, game_version, mod_loader, mod_loader_version, linked_project_id, linked_version_id, override_hook_pre_launch, unrelated) VALUES ('one', 'Old instance', '1.20.1', 'vanilla', NULL, 'AbCd1234', 'EfGh5678', 'never execute or import', 'ignored')",
			]
		};
		for statement in statements {
			sqlx::query(statement).execute(&mut connection).await.unwrap();
		}
		connection.close().await.unwrap();
		directory
	}

	async fn fixture_source(root: &TempDir) -> Source {
		load_source(root.path().join("app.db").to_str().unwrap().into(),
			root.path().join("data").to_str().unwrap().into(), None).await.unwrap()
	}

	async fn mutate(root: &TempDir, statement: &str) {
		let mut connection = SqliteConnection::connect_with(
			&SqliteConnectOptions::new().filename(root.path().join("app.db")).create_if_missing(false).disable_statement_logging(),
		).await.unwrap();
		sqlx::query(statement).execute(&mut connection).await.unwrap();
		connection.close().await.unwrap();
	}

	#[tokio::test]
	async fn legacy_schema_is_whitelisted_read_only_and_accepts_unrelated_columns() {
		let root = fixture(false).await;
		let database = root.path().join("app.db");
		let before = fs::read(&database).unwrap();
		let source = fixture_source(&root).await;
		assert_eq!(source.preview.schema, "profiles");
		assert_eq!(source.preview.instances[0].id, "one");
		assert_eq!(source.preview.instances[0].loader.as_deref(), Some("vanilla"));
		assert!(source.preview.instances[0].importable);
		assert!(matches!(source.records[0].link, InstanceLink::ModrinthModpack { .. }));
		assert_eq!(fs::read(database).unwrap(), before);
		assert!(!root.path().join("app.db-shm").exists());
	}

	#[tokio::test]
	async fn modern_schema_uses_content_set_not_profiles_and_validates_ownership() {
		let root = fixture(true).await;
		let source = fixture_source(&root).await;
		assert_eq!(source.preview.schema, "instances-content-sets");
		let candidate = &source.preview.instances[0];
		assert_eq!(candidate.id, "new-id");
		assert_eq!(candidate.game_version.as_deref(), Some("1.21.1"));
		assert_eq!(candidate.loader_version.as_deref(), Some("0.16.9"));
		assert!(candidate.importable);
		mutate(&root, "UPDATE instance_content_sets SET instance_id = 'someone-else'").await;
		let source = fixture_source(&root).await;
		assert!(!source.preview.instances[0].importable);
		assert!(source.preview.instances[0].loader.is_none());
		assert!(source.preview.instances[0].issues.iter().any(|i| i.contains("其他实例")));
	}

	#[tokio::test]
	async fn unknown_missing_loader_and_missing_schema_never_become_vanilla() {
		let root = fixture(false).await;
		mutate(&root, "UPDATE profiles SET mod_loader = 'unknown-loader'").await;
		assert!(!fixture_source(&root).await.preview.instances[0].importable);
		mutate(&root, "UPDATE profiles SET mod_loader = NULL").await;
		assert!(!fixture_source(&root).await.preview.instances[0].importable);
		mutate(&root, "ALTER TABLE profiles RENAME COLUMN game_version TO unknown_game_version").await;
		assert!(load_source(root.path().to_str().unwrap().into(), root.path().join("data").to_str().unwrap().into(), None).await.is_err());
	}

	#[tokio::test]
	async fn nonvanilla_without_loader_version_is_not_importable() {
		let root = fixture(true).await;
		mutate(&root, "UPDATE instance_content_sets SET loader_version = NULL").await;
		assert!(!fixture_source(&root).await.preview.instances[0].importable);
	}

	#[tokio::test]
	async fn traversal_and_duplicate_source_directories_are_not_importable() {
		let root = fixture(false).await;
		mutate(&root, "UPDATE profiles SET path = '../outside'").await;
		assert!(!fixture_source(&root).await.preview.instances[0].importable);
		mutate(&root, "UPDATE profiles SET path = 'one'").await;
		mutate(&root, "INSERT INTO profiles SELECT * FROM profiles").await;
		assert!(fixture_source(&root).await.preview.instances.iter().all(|c| !c.importable));
	}

	#[test]
	fn both_platform_path_conventions_and_overlap_are_rejected() {
            for invalid in ["", ".", "..", "../bad", "one/../bad", "one\\..\\bad", "/absolute", "\\rooted", "C:\\absolute", "C:relative", "a//b", "one.", "one ", " one", "NUL.txt", "COM1", "CONIN$", "LPT¹", "one:stream", "bad?name"] {
			assert!(relative_path(invalid).is_err(), "{invalid}");
		}
		assert!(relative_path("safe folder/subdir").is_err());
        assert!(relative_path("safe folder").is_ok());
		assert!(ensure_disjoint(Path::new("/same"), Path::new("/same")).is_err());
		assert!(ensure_disjoint(Path::new("/same"), Path::new("/same/nested")).is_err());
		assert!(ensure_disjoint(Path::new("/one"), Path::new("/two")).is_ok());
	}

	#[tokio::test]
	async fn committed_wal_is_visible_without_opening_or_modifying_the_source_database() {
		let root = tempfile::tempdir().unwrap();
		let live = root.path().join("synthetic-writer");
		let selected = root.path().join("selected-source");
		fs::create_dir(&live).unwrap();
		fs::create_dir_all(selected.join("data/profiles/one")).unwrap();
		let mut writer = SqliteConnection::connect_with(
			&SqliteConnectOptions::new().filename(live.join("app.db")).create_if_missing(true)
				.journal_mode(SqliteJournalMode::Wal).disable_statement_logging(),
		).await.unwrap();
		for statement in [
			"PRAGMA wal_autocheckpoint = 0",
			"CREATE TABLE profiles (path TEXT, name TEXT, game_version TEXT, mod_loader TEXT, mod_loader_version TEXT, install_stage TEXT DEFAULT 'installed')",
			"INSERT INTO profiles (path, name, game_version, mod_loader, mod_loader_version) VALUES ('one', 'WAL only', '1.21.1', 'vanilla', NULL)",
		] {
			sqlx::query(statement).execute(&mut writer).await.unwrap();
		}
		// Preserve a closed, synthetic source containing committed WAL-only rows.
		fs::copy(live.join("app.db"), selected.join("app.db")).unwrap();
		fs::copy(live.join("app.db-wal"), selected.join("app.db-wal")).unwrap();
		writer.close().await.unwrap();
		let before_db = fs::read(selected.join("app.db")).unwrap();
		let before_wal = fs::read(selected.join("app.db-wal")).unwrap();
		let source = load_source(selected.to_str().unwrap().into(), selected.join("data").to_str().unwrap().into(), None).await.unwrap();
		assert_eq!(source.preview.instances[0].name, "WAL only");
		assert_eq!(before_db, fs::read(selected.join("app.db")).unwrap());
		assert_eq!(before_wal, fs::read(selected.join("app.db-wal")).unwrap());
		assert!(!selected.join("app.db-shm").exists());
	}

	#[tokio::test]
	async fn appearing_wal_and_rollback_journals_fail_closed() {
		let root = fixture(false).await;
		let database = root.path().join("app.db");
		let mut snapshot = DatabaseSnapshot::capture(database.clone(), None).unwrap();
		fs::write(sidecar(&database, "-wal"), b"a new writer appeared").unwrap();
		assert!(snapshot.verify(None).is_err());
		drop(snapshot);
		fs::remove_file(sidecar(&database, "-wal")).unwrap();
		fs::write(sidecar(&database, "-journal"), b"pending rollback").unwrap();
		assert!(DatabaseSnapshot::capture(database, None).is_err());
	}

	#[tokio::test]
	async fn invalid_modpack_association_is_not_silently_imported_as_unmanaged() {
		let root = fixture(true).await;
		mutate(&root, "UPDATE instance_links SET modrinth_version_id = NULL").await;
		let source = fixture_source(&root).await;
		assert!(!source.preview.instances[0].importable);
		assert!(source.preview.instances[0].issues.iter().any(|issue| issue.contains("关联")));
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn symlinks_and_changed_database_snapshots_are_rejected() {
		use std::os::unix::fs::symlink;
		let root = fixture(false).await;
        fs::rename(root.path().join("data/profiles/one"), root.path().join("outside")).unwrap();
        symlink(root.path().join("outside"), root.path().join("data/profiles/one")).unwrap();
        let source = fixture_source(&root).await;
        assert!(!source.preview.instances[0].importable);
		let mut snapshot = DatabaseSnapshot::capture(root.path().join("app.db"), None).unwrap();
		let directory = snapshot.directory.path().to_owned();
		OpenOptions::new().append(true).open(root.path().join("app.db")).unwrap().write_all(b"changed").unwrap();
		assert!(snapshot.verify(None).is_err());
		drop(snapshot);
		assert!(!directory.exists());
	}

	#[cfg(windows)]
	#[tokio::test]
	async fn snapshot_source_handles_deny_writes_and_delete_without_source_mutation() {
		let root = fixture(false).await;
		let snapshot = DatabaseSnapshot::capture(root.path().join("app.db"), None).unwrap();
		let directory = snapshot.directory.path().to_owned();
		assert!(OpenOptions::new().write(true).open(root.path().join("app.db")).is_err());
		assert!(fs::remove_file(root.path().join("app.db")).is_err());
		drop(snapshot);
		assert!(!directory.exists());
	}

    #[tokio::test]
    async fn adoption_keeps_game_tree_and_link_and_is_idempotent() {
        let root = fixture(true).await;
        let source = fixture_source(&root).await;
        let record = &source.records[0];
        let database_before = fs::read(root.path().join("app.db")).unwrap();
        let game = source.profiles.join("one/mods/example.jar");
        let before = fs::read(&game).unwrap();
        let first = adopt_instance(&job(), &source.data, &source.profiles, &record.path, &record.candidate, &record.link).unwrap();
        let sidecar = source.profiles.join("one/instance.json");
        let sidecar_before = fs::read(&sidecar).unwrap();
        let second = adopt_instance(&job(), &source.data, &source.profiles, &record.path, &record.candidate, &record.link).unwrap();
        assert_eq!(first.instance_id, second.instance_id);
        assert_eq!(fs::read(sidecar).unwrap(), sidecar_before);
        assert_eq!(fs::read(game).unwrap(), before);
        assert_eq!(fs::read(root.path().join("app.db")).unwrap(), database_before);
        assert!(source.profiles.join("one/usercache.json").is_file());
        let json = read_existing_celestial_sidecar(&source.profiles.join("one")).unwrap().unwrap();
        assert!(matches!(json.link, Some(InstanceLink::ModrinthModpack { .. })));
        assert!(json.launch_overrides.is_none());
    }

    #[tokio::test]
    async fn incompatible_sidecar_is_never_overwritten() {
        let root = fixture(false).await;
        let file = root.path().join("data/profiles/one/instance.json");
        fs::write(&file, b"{\"unrelated\":true}").unwrap();
        let source = fixture_source(&root).await;
        assert!(!source.preview.instances[0].importable);
        let record = &source.records[0];
        assert!(adopt_instance(&job(), &source.data, &source.profiles, &record.path, &record.candidate, &record.link).is_err());
        assert_eq!(fs::read(file).unwrap(), b"{\"unrelated\":true}");
    }

    #[tokio::test]
    async fn discovery_reads_custom_dir_but_does_not_touch_candidate_root() {
        let root = fixture(true).await;
        mutate(&root, "CREATE TABLE settings(custom_dir TEXT)").await;
        mutate(&root, "INSERT INTO settings VALUES ('/missing/unconfirmed-root')").await;
        let discovery = discover_source(Some(root.path().join("app.db").to_string_lossy().into_owned())).await;
        assert_eq!(discovery.data_path.as_deref(), Some("/missing/unconfirmed-root"));
        assert!(discovery.preview.is_none());
        assert!(!root.path().join("data/profiles/one/instance.json").exists());
    }

    #[test]
    fn default_root_is_schema_based_not_path_keyword_based() {
        let database = Path::new("/").join("synthetic").join("modern-looking").join("app.db");
        assert_eq!(default_source_data_path("profiles", &database).unwrap(), database.parent().unwrap());
        if cfg!(debug_assertions) { assert!(known_database_candidates().is_empty()); }
    }

    #[tokio::test]
    async fn incomplete_source_instances_are_not_marked_installed() {
        let root = fixture(true).await;
        mutate(&root, "UPDATE instances SET install_stage = 'minecraft_installing'").await;
        assert!(!fixture_source(&root).await.preview.instances[0].importable);
    }

    #[tokio::test]
    async fn preview_fingerprint_changes_with_source_metadata() {
        let root = fixture(true).await;
        let before = fixture_source(&root).await.preview.source_id;
        mutate(&root, "UPDATE instances SET name = 'Changed after preview'").await;
        assert_ne!(fixture_source(&root).await.preview.source_id, before);
    }

    #[tokio::test]
    async fn existing_sidecar_cannot_silently_drop_a_source_link() {
        let root = fixture(true).await;
        let source = fixture_source(&root).await;
        let record = &source.records[0];
        adopt_instance(&job(), &source.data, &source.profiles, &record.path, &record.candidate, &record.link).unwrap();
        let file = source.profiles.join("one/instance.json");
        let mut json: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        json["link"] = Value::String("unmanaged".into());
        let bytes = serde_json::to_vec(&json).unwrap();
        fs::write(&file, &bytes).unwrap();
        assert!(!fixture_source(&root).await.preview.instances[0].importable);
        assert!(adopt_instance(&job(), &source.data, &source.profiles, &record.path, &record.candidate, &record.link).is_err());
        assert_eq!(fs::read(file).unwrap(), bytes);
    }

    #[tokio::test]
    async fn unsupported_source_links_are_reported_instead_of_discarded() {
        let root = fixture(true).await;
        mutate(&root, "UPDATE instance_links SET link_kind = 'shared_instance'").await;
        let source = fixture_source(&root).await;
        assert!(!source.preview.instances[0].importable);
        assert!(source.preview.instances[0].issues.iter().any(|issue| issue.contains("不会丢弃关联")));
    }

    #[tokio::test]
    async fn legacy_project_only_link_is_preserved() {
        let root = fixture(false).await;
        mutate(&root, "UPDATE profiles SET linked_version_id = NULL").await;
        let source = fixture_source(&root).await;
        assert!(matches!(&source.records[0].link, InstanceLink::ServerProject { project_id } if project_id == "AbCd1234"));
    }

	#[test]
	fn status_contract_uses_camel_case_and_cancel_token_is_explicit() {
		let job = job();
		let value = serde_json::to_value(job.snapshot.lock().unwrap().clone()).unwrap();
		assert_eq!(value["jobId"], "synthetic");
		assert_eq!(value["bytesCopied"], 0);
		assert!(value.get("job_id").is_none());
		assert!(job.check().is_ok());
		job.cancel.store(true, Ordering::Release);
		assert!(job.check().is_err());
	}
}
