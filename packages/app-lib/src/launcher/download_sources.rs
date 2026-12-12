//! Compatibility facade for Minecraft installs. Policy and transport live in util.
use crate::state::{State, celestial_db::ui_settings};
use crate::util::fetch::{DownloadedFile, FetchProgressFn, FetchSemaphore};
use crate::util::minecraft_download::{Engine, types::{ContentKind, Integrity}};
pub(crate) use crate::util::minecraft_download::types::{Family as FileRole, Preference as DownloadSourcePreference};
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Default)]
struct Statistics {
	choices: HashSet<(FileRole, String, bool)>,
	routes: HashSet<(FileRole, String)>,
	official_files: u64,
	mirror_files: u64,
	network_bytes: u64,
	resumed_bytes: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct MinecraftDownloadSources {
	preference: DownloadSourcePreference,
	statistics: Arc<Mutex<Statistics>>,
	started: Instant,
}

fn read_preference(raw: Option<&str>) -> DownloadSourcePreference {
	raw.and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
		.and_then(|document| document.get("minecraftDownloadSourcePreference").cloned())
		.and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
}

pub(crate) fn content_kind(artifact_path: Option<&str>, original: &str) -> ContentKind {
	let extension = |path: &str| {
		std::path::Path::new(path).extension().map(|value| value.to_string_lossy().to_ascii_lowercase())
	};
	let path = reqwest::Url::parse(original).ok().map(|url| url.path().to_owned());
	let extension = artifact_path.and_then(extension).or_else(|| path.as_deref().and_then(extension));
	match extension.as_deref() {
		Some("jar" | "zip") => ContentKind::Jar,
		Some("json") => ContentKind::Json,
		_ => ContentKind::Binary,
	}
}

fn integrity(kind: ContentKind, sha1: Option<&str>, size: Option<u64>) -> Integrity {
	Integrity { sha1: sha1.map(str::to_string), size, kind }
}

impl MinecraftDownloadSources {
	pub(crate) async fn load(state: &State) -> crate::Result<Self> {
		let raw = ui_settings::get_json(state.celestial.pool(), ui_settings::KEY_UI_PREFERENCES).await?;
		Engine::shared().initialize(&state.directories.store_staging_dir().join("minecraft-health.json")).await;
		let preference = read_preference(raw.as_deref());
		tracing::info!(?preference, "Minecraft source policy loaded; HTTP/2 pooling, verified CDN delegation and resumable transfers enabled");
		Ok(Self { preference, statistics: Arc::default(), started: Instant::now() })
	}

	pub(crate) fn candidate_urls_typed(&self, original: &str, role: FileRole, integrity: &Integrity) -> crate::Result<Vec<String>> {
		Ok(Engine::shared().candidates(original, role, integrity, self.preference)?
			.into_iter().map(|route| route.url.to_string()).collect())
	}

	pub(crate) async fn fetch(&self, state: &State, original: &str, role: FileRole, sha1: Option<&str>, size: Option<u64>,
		progress: Option<&mut FetchProgressFn<'_>>,
	) -> crate::Result<DownloadedFile> {
		self.fetch_typed(state, original, role, &integrity(content_kind(None, original), sha1, size), progress).await
	}

	pub(crate) async fn fetch_typed(&self, state: &State, original: &str, role: FileRole, integrity: &Integrity,
		progress: Option<&mut FetchProgressFn<'_>>,
	) -> crate::Result<DownloadedFile> {
		let routes = Engine::shared().candidates(original, role, integrity, self.preference)?;
		if let Some(first) = routes.first() {
			if self.statistics.lock().choices.insert((role, first.authority(), first.mirror)) {
				tracing::info!(?role, preference = ?self.preference, selected_host = first.authority(), mirror = first.mirror,
					candidates = routes.len(), "Minecraft source selected (first occurrence)");
			}
		}
		let receipt = Engine::shared().file(original, role, integrity, self.preference,
			&state.fetch_semaphore, &state.directories.store_staging_dir(), progress).await?;
		let mut stats = self.statistics.lock();
		if receipt.mirror { stats.mirror_files += 1; } else { stats.official_files += 1; }
		stats.network_bytes += receipt.network_bytes;
		stats.resumed_bytes += receipt.resumed_bytes;
		let first = stats.routes.insert((role, receipt.authority.clone()));
		drop(stats);
		if first || role == FileRole::Launcher || receipt.file.size >= 8 * 1024 * 1024 {
			tracing::info!(?role, actual_host = receipt.authority, mirror = receipt.mirror,
				bytes = receipt.file.size, network_bytes = receipt.network_bytes, resumed_bytes = receipt.resumed_bytes,
				elapsed_ms = receipt.elapsed.as_millis() as u64,
				"Minecraft file verified and downloaded");
		}
		Ok(receipt.file)
	}

	pub(crate) async fn log_summary(&self, state: &State, succeeded: bool) {
		{
			let stats = self.statistics.lock();
			tracing::info!(succeeded, preference = ?self.preference, official_files = stats.official_files,
				mirror_files = stats.mirror_files, network_bytes = stats.network_bytes,
				resumed_bytes = stats.resumed_bytes, elapsed_seconds = self.started.elapsed().as_secs(),
				"Minecraft download summary (excludes local cache hits)");
		}
		Engine::shared().save(&state.directories.store_staging_dir().join("minecraft-health.json")).await;
	}
}

/// Does not initialize State, so startup cache refreshes cannot recurse into startup.
pub(crate) async fn fetch_metadata<T: DeserializeOwned + Send>(
	_pool: &sqlx::SqlitePool, semaphore: &FetchSemaphore, original: &str, family: FileRole,
	sha1: Option<&str>, validator: &(dyn Fn(&T) -> bool + Send + Sync),
) -> crate::Result<T> {
	let raw = if let Some(state) = State::get_if_initialized() {
		ui_settings::get_json(state.celestial.pool(), ui_settings::KEY_UI_PREFERENCES).await?
	} else { None };
	Engine::shared().json(original, family, sha1, read_preference(raw.as_deref()), semaphore, validator).await
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn preference_remains_backward_compatible() {
		for raw in [None, Some("{"), Some("{}"), Some(r#"{"minecraftDownloadSourcePreference":"invalid"}"#)] {
			assert_eq!(read_preference(raw), DownloadSourcePreference::Auto);
		}
		assert_eq!(read_preference(Some(r#"{"minecraftDownloadSourcePreference":"mirror_first"}"#)), DownloadSourcePreference::MirrorFirst);
	}
	#[test]
	fn content_kind_uses_url_path_not_query() {
		assert_eq!(content_kind(None, "https://example.test/a.json?signature=a.jar"), ContentKind::Json);
		assert_eq!(content_kind(None, "https://example.test/a"), ContentKind::Binary);
		assert_eq!(content_kind(None, "https://example.test/a.zip"), ContentKind::Jar);
	}

	#[test]
	fn artifact_path_overrides_url_extension() {
		assert_eq!(content_kind(Some("net/forge/data.lzma"), "https://example.test/a.jar"), ContentKind::Binary);
		assert_eq!(content_kind(Some("net/forge/data.json"), "https://example.test/download"), ContentKind::Json);
		assert_eq!(content_kind(Some("net/forge/data.JAR"), "https://example.test/a.json"), ContentKind::Jar);
		assert_eq!(content_kind(Some("net/forge/download"), "https://example.test/a.zip"), ContentKind::Jar);
	}

	#[test]
	fn explicit_kind_keeps_known_integrity() {
		let hash = "0123456789abcdef0123456789abcdef01234567";
		let value = integrity(ContentKind::Binary, Some(hash), Some(41));
		assert_eq!(value.kind, ContentKind::Binary);
		assert_eq!(value.sha1.as_deref(), Some(hash));
		assert_eq!(value.size, Some(41));
	}
}
