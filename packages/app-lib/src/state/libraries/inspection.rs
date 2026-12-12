//! Read-only library admission checks. This module never initializes State,
//! writes sidecars, opens SQLite, or asks the network for version metadata.

use super::InstanceFormat;
use super::version_resolve::{is_game_version, resolve_version_for_inspection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

pub(super) const MAX_METADATA_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DIRECTORY_ENTRIES: usize = 10_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryProbe {
	pub canonical_path: Option<String>,
	pub kind: String,
	pub valid_count: u32,
	pub invalid_count: u32,
	pub suggested_path: Option<String>,
	pub message: Option<String>,
}

impl LibraryProbe {
	fn new(kind: &str, root: Option<&Path>, message: &str) -> Self {
		Self {
			canonical_path: root.map(|p| p.to_string_lossy().into_owned()),
			kind: kind.to_owned(),
			valid_count: 0,
			invalid_count: 0,
			suggested_path: None,
			message: Some(message.to_owned()),
		}
	}

	fn wrong_level(root: &Path, suggested: Option<&Path>, message: &str) -> Self {
		let mut probe = Self::new("wrong_level", Some(root), message);
		probe.suggested_path = suggested.map(|p| p.to_string_lossy().into_owned());
		probe
	}
}

pub(super) fn invalid_data(message: &str) -> io::Error {
	io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Reject all links, including Windows junctions and other reparse points,
/// rather than merely checking `is_symlink` (which misses junctions).
pub(super) fn is_link(metadata: &Metadata) -> bool {
	if metadata.file_type().is_symlink() {
		return true;
	}
	#[cfg(windows)]
	{
		use std::os::windows::fs::MetadataExt;
		if metadata.file_attributes() & 0x400 != 0 {
			return true;
		}
	}
	false
}

/// Validate the selected path's ancestors BEFORE canonicalization can follow a
/// link. A selected junction itself is not an implicit permission to read its
/// target. Parent components are allowed only after checking preceding parts.
pub(super) fn canonical_directory(path: &Path) -> io::Result<PathBuf> {
	if path.as_os_str().is_empty() {
		return Err(io::Error::new(io::ErrorKind::NotFound, "未选择文件夹"));
	}
	let absolute = std::path::absolute(path)?;
	let mut current = PathBuf::new();
	for component in absolute.components() {
		current.push(component.as_os_str());
		let metadata = fs::symlink_metadata(&current)?;
		if is_link(&metadata) {
			return Err(invalid_data("路径包含符号链接或 Windows 重解析点，不能安全读取"));
		}
		if !metadata.is_dir() {
			return Err(io::Error::new(io::ErrorKind::NotADirectory, "所选路径不是文件夹"));
		}
	}
	dunce::canonicalize(absolute)
}

/// `root` must already be canonical. Every descendant component is checked
/// without following links, and canonical containment is checked as well.
pub(super) fn checked_path(root: &Path, path: &Path) -> io::Result<PathBuf> {
	let relative = path.strip_prefix(root).map_err(|_| invalid_data("路径越出所选文件夹"))?;
	let mut current = root.to_path_buf();
	for component in relative.components() {
		if !matches!(component, Component::Normal(_)) {
			return Err(invalid_data("路径不是合法的直接后代"));
		}
		current.push(component.as_os_str());
		if is_link(&fs::symlink_metadata(&current)?) {
			return Err(invalid_data("跳过符号链接或 Windows 重解析点"));
		}
	}
	let canonical = dunce::canonicalize(&current)?;
	if !canonical.starts_with(root) {
		return Err(invalid_data("规范路径越出所选文件夹"));
	}
	Ok(canonical)
}

/// Cross-platform component rules also reject Windows ADS and drive syntax
/// when inspecting a Windows-created manifest on another OS.
pub(super) fn valid_component(name: &str) -> bool {
	!name.is_empty()
		&& name != "."
		&& name != ".."
		&& name.len() <= 255
		&& !name.ends_with(['.', ' '])
		&& !name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
		&& !matches!(name.split('.').next().unwrap_or_default().to_ascii_uppercase().as_str(),
			"CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" |
			"LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9")
}

pub(super) fn open_checked_file(root: &Path, path: &Path, limit: u64) -> io::Result<File> {
	let path = checked_path(root, path)?;
	let metadata = fs::symlink_metadata(&path)?;
	if !metadata.is_file() || metadata.len() > limit {
		return Err(invalid_data("元数据不是普通文件或超过大小上限"));
	}
	let mut options = OpenOptions::new();
	options.read(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
	}
	#[cfg(windows)]
	{
		use std::os::windows::fs::OpenOptionsExt;
		// FILE_FLAG_OPEN_REPARSE_POINT: never follow a replaced final link.
		options.custom_flags(0x00200000);
	}
	let file = options.open(&path)?;
	let metadata = file.metadata()?;
	if is_link(&metadata) || !metadata.is_file() || metadata.len() > limit {
		return Err(invalid_data("元数据已改变或超过大小上限"));
	}
	checked_path(root, &path)?;
	Ok(file)
}

pub(super) fn read_metadata_json(root: &Path, path: &Path) -> io::Result<Value> {
	let file = open_checked_file(root, path, MAX_METADATA_BYTES)?;
	let mut bytes = Vec::new();
	file.take(MAX_METADATA_BYTES + 1).read_to_end(&mut bytes)?;
	if bytes.len() as u64 > MAX_METADATA_BYTES {
		return Err(invalid_data("元数据超过大小上限"));
	}
	serde_json::from_slice(&bytes).map_err(|_| invalid_data("元数据 JSON 无效"))
}

fn entries(root: &Path) -> io::Result<Vec<PathBuf>> {
	let mut paths = Vec::new();
	for entry in fs::read_dir(root)? {
		if paths.len() >= MAX_DIRECTORY_ENTRIES {
			return Err(invalid_data("文件夹条目过多，无法完成安全检查"));
		}
		paths.push(entry?.path());
	}
	Ok(paths)
}

fn safe_directory_exists(root: &Path, name: &str) -> io::Result<bool> {
	match checked_path(root, &root.join(name)) {
		Ok(path) => Ok(fs::metadata(path)?.is_dir()),
		Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
		Err(error) => Err(error),
	}
}

fn safe_file_exists(root: &Path, name: &str) -> io::Result<bool> {
	match checked_path(root, &root.join(name)) {
		Ok(path) => Ok(fs::metadata(path)?.is_file()),
		Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
		Err(error) => Err(error),
	}
}

fn sidecar_valid(root: &Path, dir: &Path) -> io::Result<bool> {
	let json = read_metadata_json(root, &dir.join("instance.json"))?;
	Ok(json.get("game_version").and_then(Value::as_str).is_some_and(is_game_version)
		&& json.get("loader").and_then(Value::as_str).is_some_and(|loader| {
			matches!(loader, "vanilla" | "fabric" | "forge" | "neoforge" | "quilt")
		}))
}

/// Structural hint only, NOT a statement about SQLite compatibility. No DB is
/// opened (even read-only SQLite connections can create WAL/SHM sidecars).
fn modrinth_data_root(root: &Path, paths: &[PathBuf]) -> io::Result<bool> {
	if safe_directory_exists(root, "profiles")? {
		// app.db is deliberately not parsed and by itself proves nothing.
		let database = root.join("app.db");
		if paths.contains(&database) {
			let database = checked_path(root, &database)?;
			if fs::metadata(database)?.is_file() {
				return Ok(true);
			}
		}
		let profiles = root.join("profiles");
		if official_profile_layout(root, &profiles)? {
			return Ok(true);
		}
	}
	if root.file_name().is_some_and(|name| name.eq_ignore_ascii_case("profiles")) {
		if official_profile_layout(root, root)? {
			return Ok(true);
		}
		// Selecting the profiles subfolder of a data root must not bypass the
		// import gate, even before any game folders have been populated. A
		// local JSON-backed library takes precedence over this weak hint.
		let mut local = false;
		for path in paths {
			let metadata = fs::symlink_metadata(path)?;
			if !metadata.is_dir() || is_link(&metadata) {
				continue;
			}
			match sidecar_valid(root, path) {
				Ok(true) => { local = true; break; }
				Ok(false) => {}
				Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) => {}
				Err(error) => return Err(error),
			}
		}
		if !local && let Some(parent) = root.parent() {
			// Metadata only: never open or parse the adjacent source SQLite file.
			return safe_file_exists(parent, "app.db");
		}
	}
	Ok(false)
}

fn official_profile_layout(root: &Path, profiles: &Path) -> io::Result<bool> {
	for path in entries(profiles)? {
		let metadata = fs::symlink_metadata(&path)?;
		if is_link(&metadata) || !metadata.is_dir() {
			continue;
		}
		let dir = checked_path(root, &path)?;
		// Local JSON-backed libraries also commonly use the name `profiles`.
		// A valid local sidecar must not be mistaken for an official profile.
		match sidecar_valid(root, &dir) {
			Ok(true) => continue,
			Ok(false) => {}
			Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) => {}
			Err(error) => return Err(error),
		}
		if (safe_directory_exists(&dir, "mods")? || safe_directory_exists(&dir, "config")?)
			&& (safe_directory_exists(&dir, ".minecraft")?
				|| safe_directory_exists(&dir, "saves")?
				|| safe_directory_exists(&dir, "logs")?
				|| safe_file_exists(&dir, "options.txt")?
				|| safe_file_exists(&dir, "profile.json")?)
		{
			return Ok(true);
		}
	}
	Ok(false)
}

fn scan(root: &Path, format: &InstanceFormat) -> io::Result<(u32, u32)> {
	let scan_root = match format {
		InstanceFormat::Minecraft => {
			if !safe_directory_exists(root, "versions")? {
				return Ok((0, 0));
			}
			checked_path(root, &root.join("versions"))?
		}
		InstanceFormat::Modrinth => root.to_path_buf(),
	};
	let mut valid = 0u32;
	let mut invalid = 0u32;
	for path in entries(&scan_root)? {
		let metadata = fs::symlink_metadata(&path)?;
		if is_link(&metadata) {
			invalid = invalid.saturating_add(1);
			continue;
		}
		if !metadata.is_dir() {
			continue;
		}
		let dir = checked_path(&scan_root, &path)?;
		let result = match format {
			InstanceFormat::Minecraft => resolve_version_for_inspection(&dir, &scan_root),
			InstanceFormat::Modrinth => sidecar_valid(root, &dir),
		};
		match result {
			Ok(true) => valid = valid.saturating_add(1),
			Ok(false) => invalid = invalid.saturating_add(1),
			Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) => {
				invalid = invalid.saturating_add(1);
			}
			Err(error) => return Err(error),
		}
	}
	Ok((valid, invalid))
}

fn inspect_directory(root: &Path, format: &InstanceFormat) -> io::Result<LibraryProbe> {
	let paths = entries(root)?;
	// Detect wrong-level and import-only roots before the empty-folder shortcut:
	// an empty `versions` directory is still not a library root.
	if *format == InstanceFormat::Minecraft
		&& root.file_name().is_some_and(|name| name.eq_ignore_ascii_case("versions")) {
		return Ok(LibraryProbe::wrong_level(root, root.parent(), "请选择 versions 的上一级游戏库文件夹"));
	}
	if modrinth_data_root(root, &paths)? {
		return Ok(LibraryProbe::new("modrinth_data", Some(root),
			"检测到官方或疑似 Modrinth 数据布局，请使用导入功能；尚未验证数据库兼容性，不能直接注册为本地库"));
	}
	if paths.contains(&root.join("instance.json")) {
		return Ok(LibraryProbe::wrong_level(root, root.parent(), "所选文件夹是单个实例，请选择包含实例的游戏库"));
	}
	if *format == InstanceFormat::Minecraft
		&& root.parent().and_then(Path::file_name).is_some_and(|name| name.eq_ignore_ascii_case("versions")) {
		return Ok(LibraryProbe::wrong_level(root, root.parent().and_then(Path::parent),
			"所选文件夹位于 versions 内，是单个版本，请选择游戏库根目录"));
	}
	if *format == InstanceFormat::Minecraft
		&& safe_directory_exists(root, ".minecraft")? {
		let minecraft = checked_path(root, &root.join(".minecraft"))?;
		return Ok(LibraryProbe::wrong_level(root, Some(&minecraft), "此文件夹包含 .minecraft，请选择其中的 .minecraft 文件夹"));
	}
	if paths.is_empty() {
		return Ok(LibraryProbe::new("empty", Some(root), "空文件夹，可以新建游戏库"));
	}
	// A standalone Minecraft manifest is also a single-instance selection, even
	// when the enclosing folders do not happen to be named `versions`.
	if *format == InstanceFormat::Minecraft
		&& let (Some(parent), Some(name)) = (root.parent(), root.file_name().and_then(|name| name.to_str())) {
		if valid_component(name) && resolve_version_for_inspection(root, parent)? {
			return Ok(LibraryProbe::wrong_level(root, Some(parent), "所选文件夹是单个 Minecraft 实例，不是游戏库根目录"));
		}
	}
	let (valid, invalid) = scan(root, format)?;
	let mut probe = if valid > 0 {
		LibraryProbe::new("existing", Some(root), "检测到可识别的本地版本")
	} else {
		LibraryProbe::new("nonempty_unknown", Some(root), "文件夹非空，但没有可识别版本；仅在明确确认后才可添加")
	};
	probe.valid_count = valid;
	probe.invalid_count = invalid;
	Ok(probe)
}

/// Probe an existing directory without creating it or registering anything.
/// All failures are data, so the UI can distinguish missing paths, files and
/// denied access without interpreting a command transport error.
pub fn inspect_library(path: &Path, format: InstanceFormat) -> LibraryProbe {
	let root = match canonical_directory(path) {
		Ok(root) => root,
		Err(error) => return inaccessible(None, error),
	};
	match inspect_directory(&root, &format) {
		Ok(probe) => probe,
		Err(error) => inaccessible(Some(&root), error),
	}
}

fn inaccessible(root: Option<&Path>, error: io::Error) -> LibraryProbe {
	let message = match error.kind() {
		io::ErrorKind::NotFound => "路径不存在，请先创建并选择文件夹".to_owned(),
		io::ErrorKind::NotADirectory => "所选路径不是文件夹".to_owned(),
		io::ErrorKind::PermissionDenied => "没有读取此文件夹或其版本元数据的权限".to_owned(),
		_ => format!("无法安全检查此文件夹：{error}"),
	};
	LibraryProbe::new("inaccessible", root, &message)
}

/// Canonical identity comparison for registration, including aliases in older
/// registry rows. It does not inspect any game metadata or initialize State.
pub fn library_paths_equal(left: &Path, right: &Path) -> bool {
	if same_file::is_same_file(left, right).unwrap_or(false) {
		return true;
	}
	match (dunce::canonicalize(left), dunce::canonicalize(right)) {
		(Ok(left), Ok(right)) => left == right,
		_ => left == right,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn write_json(path: &Path, json: Value) {
		fs::create_dir_all(path.parent().unwrap()).unwrap();
		fs::write(path, json.to_string()).unwrap();
	}

	fn vanilla(root: &Path, name: &str) {
		write_json(&root.join("versions").join(name).join(format!("{name}.json")), serde_json::json!({
			"id": "1.21.1", "mainClass": "net.minecraft.client.main.Main", "type": "release"
		}));
	}

	#[test]
	fn probe_contract_and_empty_are_read_only() {
		let root = tempfile::tempdir().unwrap();
		let probe = inspect_library(root.path(), InstanceFormat::Minecraft);
		assert_eq!(probe.kind, "empty");
		let json = serde_json::to_value(probe).unwrap();
		for key in ["canonicalPath", "kind", "validCount", "invalidCount", "suggestedPath", "message"] {
			assert!(json.get(key).is_some());
		}
		assert_eq!(entries(root.path()).unwrap().len(), 0);
	}

	#[test]
	fn only_recognizable_manifests_count_not_cards_or_names() {
		let root = tempfile::tempdir().unwrap();
		vanilla(root.path(), "renamed-pack");
		fs::create_dir_all(root.path().join("versions/1.21.2")).unwrap();
		write_json(&root.path().join("versions/sidecar/instance.json"), serde_json::json!({"game_version": "1.21.1"}));
		write_json(&root.path().join("versions/fake/fake.json"), serde_json::json!({"id": "1.21.1"}));
		let probe = inspect_library(root.path(), InstanceFormat::Minecraft);
		assert_eq!(probe.kind, "existing");
		assert_eq!((probe.valid_count, probe.invalid_count), (1, 3));
	}

	#[test]
	fn nonempty_zero_versions_and_invalid_local_sidecars_warn() {
		let root = tempfile::tempdir().unwrap();
		write_json(&root.path().join("one/instance.json"), serde_json::json!({"game_version": "garbage", "loader": "vanilla"}));
		write_json(&root.path().join("two/instance.json"), serde_json::json!({"game_version": "1.21.1", "loader": "invented"}));
		let probe = inspect_library(root.path(), InstanceFormat::Modrinth);
		assert_eq!(probe.kind, "nonempty_unknown");
		assert_eq!((probe.valid_count, probe.invalid_count), (0, 2));
		write_json(&root.path().join("three/instance.json"), serde_json::json!({"game_version": "1.21.1", "loader": "fabric"}));
		assert_eq!(inspect_library(root.path(), InstanceFormat::Modrinth).valid_count, 1);
	}

	#[test]
	fn missing_file_and_wrong_levels_are_distinct() {
		let root = tempfile::tempdir().unwrap();
		let missing = inspect_library(&root.path().join("missing"), InstanceFormat::Minecraft);
		fs::write(root.path().join("file"), "x").unwrap();
		let file = inspect_library(&root.path().join("file"), InstanceFormat::Minecraft);
		assert_eq!(missing.kind, "inaccessible");
		assert_ne!(missing.message, file.message);
		vanilla(root.path(), "custom");
		let versions = inspect_library(&root.path().join("versions"), InstanceFormat::Minecraft);
		let instance = inspect_library(&root.path().join("versions/custom"), InstanceFormat::Minecraft);
		assert_eq!(versions.kind, "wrong_level");
		assert_eq!(instance.suggested_path, versions.suggested_path);
		fs::create_dir(root.path().join(".minecraft")).unwrap();
		assert_eq!(inspect_library(root.path(), InstanceFormat::Minecraft).kind, "wrong_level");
	}

	#[test]
	fn modrinth_roots_do_not_use_minecraft_level_hints() {
		let root = tempfile::tempdir().unwrap();
		let versions = root.path().join("versions");
		fs::create_dir(&versions).unwrap();
		assert_eq!(inspect_library(&versions, InstanceFormat::Modrinth).kind, "empty");
		assert_eq!(inspect_library(&versions, InstanceFormat::Minecraft).kind, "wrong_level");

		for library in [versions.clone(), versions.join("nested")] {
			write_json(&library.join(".minecraft/instance.json"), serde_json::json!({
				"game_version": "1.21.1", "loader": "vanilla"
			}));
			let name = library.file_name().unwrap().to_str().unwrap();
			write_json(&library.join(format!("{name}.json")), serde_json::json!({
				"id": "1.21.1", "mainClass": "net.minecraft.client.main.Main", "type": "release"
			}));
			let probe = inspect_library(&library, InstanceFormat::Modrinth);
			assert_eq!(probe.kind, "existing");
			assert_eq!(probe.valid_count, 1);
		}
	}

	#[test]
	fn structural_modrinth_hint_never_opens_database() {
		let root = tempfile::tempdir().unwrap();
		fs::write(root.path().join("app.db"), "not a database").unwrap();
		assert_eq!(inspect_library(root.path(), InstanceFormat::Modrinth).kind, "nonempty_unknown");
		fs::create_dir(root.path().join("profiles")).unwrap();
		for format in [InstanceFormat::Minecraft, InstanceFormat::Modrinth] {
			assert_eq!(inspect_library(root.path(), format.clone()).kind, "modrinth_data");
			assert_eq!(inspect_library(&root.path().join("profiles"), format).kind, "modrinth_data");
		}
		write_json(&root.path().join("profiles/local/instance.json"), serde_json::json!({"game_version": "1.21.1", "loader": "vanilla"}));
		assert_eq!(inspect_library(&root.path().join("profiles"), InstanceFormat::Modrinth).kind, "existing");
		assert!(!root.path().join("app.db-shm").exists());
		assert!(!root.path().join("app.db-wal").exists());
	}

	#[test]
	fn profiles_layout_hint_does_not_capture_local_json_library() {
		let root = tempfile::tempdir().unwrap();
		let profiles = root.path().join("profiles");
		fs::create_dir_all(profiles.join("official/mods")).unwrap();
		fs::create_dir_all(profiles.join("official/saves")).unwrap();
		assert_eq!(inspect_library(&profiles, InstanceFormat::Modrinth).kind, "modrinth_data");
		write_json(&profiles.join("official/instance.json"), serde_json::json!({"game_version": "1.21.1", "loader": "vanilla"}));
		assert_eq!(inspect_library(&profiles, InstanceFormat::Modrinth).kind, "existing");
	}

	#[test]
	fn oversized_metadata_is_invalid_and_aliases_deduplicate() {
		let root = tempfile::tempdir().unwrap();
		let instance = root.path().join("pack");
		fs::create_dir(&instance).unwrap();
		let file = File::create(instance.join("instance.json")).unwrap();
		file.set_len(MAX_METADATA_BYTES + 1).unwrap();
		let probe = inspect_library(root.path(), InstanceFormat::Modrinth);
		assert_eq!((probe.valid_count, probe.invalid_count), (0, 1));
		assert!(library_paths_equal(root.path(), &root.path().join("pack/..")));
	}

	#[test]
	fn inheritance_and_hmcl_patches_are_counted_from_base_metadata() {
		let root = tempfile::tempdir().unwrap();
		vanilla(root.path(), "base");
		write_json(&root.path().join("versions/child/child.json"), serde_json::json!({
			"id": "custom-child", "inheritsFrom": "base"
		}));
		write_json(&root.path().join("versions/hmcl/hmcl.json"), serde_json::json!({
			"id": "custom-hmcl", "time": "2026-01-01T00:00:00Z", "patches": [
				{"id": "game", "version": "1.21.1", "mainClass": "net.minecraft.client.main.Main"},
				{"id": "fabric", "priority": 100, "version": "0.16.1", "mainClass": "net.fabricmc.loader.Main"}
			]
		}));
		let probe = inspect_library(root.path(), InstanceFormat::Minecraft);
		assert_eq!((probe.valid_count, probe.invalid_count), (3, 0));
	}

	#[test]
	fn traversal_cycles_missing_parents_and_deep_chains_are_invalid() {
		let root = tempfile::tempdir().unwrap();
		for (name, parent) in [("slash", "../outside"), ("backslash", "..\\outside"),
			("drive", "C:outside"), ("absolute", "/outside"), ("missing", "absent"),
			("cycle-a", "cycle-b"), ("cycle-b", "cycle-a"), ("self", "self")]
		{
			write_json(&root.path().join("versions").join(name).join(format!("{name}.json")), serde_json::json!({
				"id": "1.21.1", "mainClass": "net.minecraft.client.main.Main", "type": "release", "inheritsFrom": parent
			}));
		}
		let probe = inspect_library(root.path(), InstanceFormat::Minecraft);
		assert_eq!((probe.valid_count, probe.invalid_count), (0, 8));
		for index in 0..18 {
			let name = format!("depth-{index}");
			let mut json = serde_json::json!({"id": "1.21.1", "type": "release", "mainClass": "Main"});
			if index < 17 {
				json["inheritsFrom"] = Value::String(format!("depth-{}", index + 1));
			}
			write_json(&root.path().join("versions").join(&name).join(format!("{name}.json")), json);
		}
		let versions = canonical_directory(&root.path().join("versions")).unwrap();
		assert!(!resolve_version_for_inspection(&versions.join("depth-0"), &versions).unwrap());
		assert!(resolve_version_for_inspection(&versions.join("depth-17"), &versions).unwrap());
	}

	#[test]
	fn hmcl_never_uses_synthesized_folder_id_as_base_version() {
		let root = tempfile::tempdir().unwrap();
		write_json(&root.path().join("versions/1.21.1/1.21.1.json"), serde_json::json!({
			"id": "not-a-game-version", "patches": [
				{"id": "loader", "version": "0.16.1", "mainClass": "Main", "type": "release"}
			]
		}));
		let probe = inspect_library(root.path(), InstanceFormat::Minecraft);
		assert_eq!((probe.valid_count, probe.invalid_count), (0, 1));
	}

	#[cfg(unix)]
	#[test]
	fn unreadable_root_has_a_permission_diagnostic() {
		use std::os::unix::fs::PermissionsExt;
		let root = tempfile::tempdir().unwrap();
		let original = fs::metadata(root.path()).unwrap().permissions();
		fs::set_permissions(root.path(), fs::Permissions::from_mode(0)).unwrap();
		// Privileged test runners can still read mode-000 directories.
		let denied = fs::read_dir(root.path()).is_err();
		let probe = inspect_library(root.path(), InstanceFormat::Minecraft);
		fs::set_permissions(root.path(), original).unwrap();
		if denied {
			assert_eq!(probe.kind, "inaccessible");
			assert!(probe.message.unwrap().contains("权限"));
		}
	}

	#[cfg(unix)]
	#[test]
	fn symlinked_version_and_manifest_are_not_followed() {
		use std::os::unix::fs::symlink;
		let root = tempfile::tempdir().unwrap();
		let outside = tempfile::tempdir().unwrap();
		vanilla(outside.path(), "outside");
		fs::create_dir(root.path().join("versions")).unwrap();
		symlink(outside.path().join("versions/outside"), root.path().join("versions/link")).unwrap();
		fs::create_dir(root.path().join("versions/file-link")).unwrap();
		symlink(outside.path().join("versions/outside/outside.json"), root.path().join("versions/file-link/file-link.json")).unwrap();
		let probe = inspect_library(root.path(), InstanceFormat::Minecraft);
		assert_eq!((probe.valid_count, probe.invalid_count), (0, 2));
		symlink(outside.path(), root.path().join("selected-link")).unwrap();
		assert_eq!(inspect_library(&root.path().join("selected-link"), InstanceFormat::Minecraft).kind, "inaccessible");
	}

	#[cfg(windows)]
	#[test]
	fn windows_reparse_attribute_is_rejected() {
		use std::os::windows::fs::{FileTypeExt, symlink_dir};
		let root = tempfile::tempdir().unwrap();
		let outside = tempfile::tempdir().unwrap();
		let link = root.path().join("junction-like");
		// Creating symlinks needs Developer Mode or privileges on Windows.
		if symlink_dir(outside.path(), &link).is_err() {
			return;
		}
		let metadata = fs::symlink_metadata(&link).unwrap();
		assert!(metadata.file_type().is_symlink_dir());
		assert!(is_link(&metadata));
		assert_eq!(inspect_library(&link, InstanceFormat::Minecraft).kind, "inaccessible");
	}
}
