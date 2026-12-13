//! Local appearance document and managed background media. No account sync.
use std::{collections::HashSet, io::{Cursor, Read, Write}, path::{Path, PathBuf}};
use super::appearance_palette::{self as palette, Palette};
use image::{ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Manager;

const KEY: &str = "appearance_v1";
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_PIXELS: u64 = 40_000_000;
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum HueSource { Follow, Fixed, Custom }

fn read_hue_source<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<HueSource, D::Error> {
	#[derive(Deserialize)]
	#[serde(untagged)]
	enum Source { Current(HueSource), Legacy(bool) }
	Ok(match Source::deserialize(deserializer)? {
		Source::Current(source) => source,
		Source::Legacy(true) => HueSource::Follow,
		Source::Legacy(false) => HueSource::Custom,
	})
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum HueMode {
	#[default]
	Smart,
	Dominant,
	Vibrant,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct AutoHue { enabled: bool, mode: HueMode }

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Media {
	id: String,
	name: String,
	kind: String,
	extension: String,
	#[serde(alias = "inheritHue", deserialize_with = "read_hue_source")]
	hue_source: HueSource,
	#[serde(default)]
	custom_hue_set: bool,
	hue: u16,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageEffects {
	blur: f64,
	opacity: f64,
	contrast: f64,
	brightness: f64,
	noise: f64,
	noise_scale: f64,
}
impl Default for ImageEffects {
	fn default() -> Self {
		Self { blur: 5., opacity: 85., contrast: 100., brightness: 100., noise: 0., noise_scale: 1. }
	}
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowEffects {
	enabled: bool,
	opacity: f64,
	noise: f64,
	#[serde(default = "default_window_noise_scale")]
	noise_scale: f64,
	#[serde(default)]
	tint: f64,
}
fn default_window_noise_scale() -> f64 { 1. }
impl Default for WindowEffects {
	fn default() -> Self { Self { enabled: false, opacity: 45., noise: 0., noise_scale: default_window_noise_scale(), tint: 0. } }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceEffects { chrome: f64, page: f64, controls: f64, tint: f64 }
impl Default for SurfaceEffects {
	fn default() -> Self { Self { chrome: 45., page: 60., controls: 60., tint: 30. } }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Parallax { enabled: bool, amount: f64 }
impl Default for Parallax {
	fn default() -> Self { Self { enabled: false, amount: 4. } }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Appearance {
	version: u32,
	revision: u64,
	enabled: bool,
	current_id: Option<String>,
	media: Vec<Media>,
	hue: u16,
	#[serde(default)]
	auto_hue: AutoHue,
	rotate: bool,
	interval_minutes: u32,
	#[serde(default)]
	parallax: Parallax,
	image: ImageEffects,
	window: WindowEffects,
	surfaces: SurfaceEffects,
}
impl Default for Appearance {
	fn default() -> Self {
		Self { version: 1, revision: 0, enabled: false, current_id: None, media: vec![], hue: 38,
			auto_hue: AutoHue::default(), rotate: false, interval_minutes: 15,
			parallax: Parallax::default(), image: ImageEffects::default(),
			window: WindowEffects::default(), surfaces: SurfaceEffects::default() }
	}
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset { id: String, original: String, thumbnail: String }
#[derive(Serialize)]
pub struct Imported { media: Media, asset: Asset }

fn valid_id(id: &str) -> bool {
	id.len() == 64 && id.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn validate_media(media: &Media) -> Result<()> {
	if !valid_id(&media.id) || media.kind != "image" || !["jpg", "png", "webp"].contains(&media.extension.as_str())
		|| media.hue > 360 || media.name.len() > 1024 {
		return Err("无效的背景图片记录".into());
	}
	Ok(())
}
fn range(value: f64, min: f64, max: f64) -> Result<()> {
	if !value.is_finite() || value < min || value > max { return Err("外观参数超出允许范围".into()); }
	Ok(())
}
fn validate(config: &Appearance) -> Result<()> {
	if config.version != 1 || config.hue > 360 || !(1..=1440).contains(&config.interval_minutes) {
		return Err("外观配置版本、色相或轮换间隔无效".into());
	}
	let mut ids = HashSet::new();
	for media in &config.media {
		validate_media(media)?;
		if !ids.insert(&media.id) { return Err("背景列表中包含重复图片".into()); }
	}
	if config.current_id.as_ref().is_some_and(|id| !ids.contains(id)) { return Err("当前背景不在图片列表内".into()); }
	range(config.parallax.amount, 0., 20.)?;
	range(config.image.blur, 0., 64.)?;
	range(config.image.opacity, 0., 100.)?;
	range(config.image.contrast, 50., 200.)?;
	range(config.image.brightness, 50., 200.)?;
	range(config.image.noise, 0., 20.)?;
	range(config.image.noise_scale, 0.25, 4.)?;
	range(config.window.opacity, 0., 100.)?;
	range(config.window.noise, 0., 20.)?;
	range(config.window.noise_scale, 0.25, 4.)?;
	range(config.window.tint, 0., 100.)?;
	for v in [config.surfaces.chrome, config.surfaces.page, config.surfaces.controls, config.surfaces.tint] { range(v, 0., 100.)?; }
	Ok(())
}
async fn root() -> Result<PathBuf> {
	let backgrounds = super::settings_dir().await?.join("custom_backgrounds");
	std::fs::create_dir_all(&backgrounds).map_err(|e| e.to_string())?;
	if std::fs::symlink_metadata(&backgrounds).map_err(|e| e.to_string())?.file_type().is_symlink() {
		return Err("背景存储目录不能是符号链接".into());
	}
	let path = backgrounds.join("media");
	std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
	if std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?.file_type().is_symlink() {
		return Err("背景存储目录不能是符号链接".into());
	}
	Ok(path)
}
fn media_dir(root: &Path, id: &str) -> Result<PathBuf> {
	if !valid_id(id) { return Err("无效的背景标识".into()); }
	let dir = root.join(id);
	if let Ok(meta) = std::fs::symlink_metadata(&dir) {
		if meta.file_type().is_symlink() || !meta.is_dir() { return Err("背景目录类型无效".into()); }
	}
	Ok(dir)
}
fn asset(root: &Path, media: &Media) -> Result<Asset> {
	validate_media(media)?;
	let dir = media_dir(root, &media.id)?;
	let original = dir.join(format!("original.{}", media.extension));
	let thumbnail = dir.join("thumbnail.png");
	for path in [&original, &thumbnail] {
		let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
		if !meta.is_file() || meta.file_type().is_symlink() { return Err("背景文件类型无效".into()); }
	}
	Ok(Asset { id: media.id.clone(), original: original.to_string_lossy().into_owned(), thumbnail: thumbnail.to_string_lossy().into_owned() })
}
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
	let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("缺少背景目录")?).map_err(|e| e.to_string())?;
	temp.write_all(bytes).map_err(|e| e.to_string())?;
	temp.as_file().sync_all().map_err(|e| e.to_string())?;
	temp.persist(path).map_err(|e| e.to_string())?;
	Ok(())
}
// Inspect structured chunk headers, not arbitrary byte substrings in image data.
fn animated(bytes: &[u8], format: ImageFormat) -> bool {
	let (mut offset, little) = match format { ImageFormat::Png => (8usize, false), ImageFormat::WebP => (12usize, true), _ => return false };
	while offset + 8 <= bytes.len() {
		let length_bytes: [u8; 4] = if little { bytes[offset + 4..offset + 8].try_into().unwrap() } else { bytes[offset..offset + 4].try_into().unwrap() };
		let len = if little { u32::from_le_bytes(length_bytes) } else { u32::from_be_bytes(length_bytes) } as usize;
		let tag = if little { &bytes[offset..offset + 4] } else { &bytes[offset + 4..offset + 8] };
		if (little && tag == b"ANIM") || (!little && tag == b"acTL") { return true; }
		let padding = if little { len % 2 } else { 4 };
		let Some(next) = offset.checked_add(8).and_then(|v| v.checked_add(len)).and_then(|v| v.checked_add(padding)) else { break; };
		if next > bytes.len() { break; }
		offset = next;
	}
	false
}
const THUMBNAIL_WIDTH: u32 = 480;
const THUMBNAIL_HEIGHT: u32 = 320;
const MAX_THUMBNAIL_BYTES: usize = 2 * 1024 * 1024;
const MAX_PALETTE_BYTES: usize = 8 * 1024;

#[derive(Deserialize, Serialize)]
struct PaletteCache {
	version: u32,
	palette: Palette,
}

fn read_bounded_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
	let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
	if !metadata.is_file() || metadata.len() > limit as u64 {
		return Err("背景文件类型或大小无效".into());
	}
	let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
	let mut bytes = Vec::new();
	file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
	if bytes.len() > limit { return Err("背景文件过大".into()); }
	Ok(bytes)
}

fn read_palette(path: &Path) -> Option<Palette> {
	let bytes = read_bounded_file(path, MAX_PALETTE_BYTES).ok()?;
	let cache: PaletteCache = serde_json::from_slice(&bytes).ok()?;
	(cache.version == palette::VERSION && cache.palette.valid()).then_some(cache.palette)
}

fn read_thumbnail(path: &Path) -> Result<image::DynamicImage> {
	let bytes = read_bounded_file(path, MAX_THUMBNAIL_BYTES)?;
	let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
	let mut limits = image::Limits::default();
	limits.max_image_width = Some(THUMBNAIL_WIDTH);
	limits.max_image_height = Some(THUMBNAIL_HEIGHT);
	limits.max_alloc = Some(8 * 1024 * 1024);
	reader.limits(limits);
	reader.decode().map_err(|e| format!("背景缩略图解码失败：{e}"))
}

fn palette_for_media(root: &Path, id: &str, thumbnail: Option<&image::DynamicImage>) -> Result<Palette> {
	let dir = media_dir(root, id)?;
	let thumbnail_path = dir.join("thumbnail.png");
	let regular = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
	if !regular(&thumbnail_path) || !["jpg", "png", "webp"].iter().any(|ext| regular(&dir.join(format!("original.{ext}")))) {
		return Err("背景图片或缩略图不可用".into());
	}
	let path = dir.join("palette.json");
	if let Some(cached) = read_palette(&path) { return Ok(cached); }
	let extracted = match thumbnail {
		Some(image) => palette::extract(image),
		None => palette::extract(&read_thumbnail(&thumbnail_path)?),
	};
	let cache = PaletteCache { version: palette::VERSION, palette: extracted };
	let writable = match std::fs::symlink_metadata(&path) {
		Ok(meta) => meta.is_file(),
		Err(error) => error.kind() == std::io::ErrorKind::NotFound,
	};
	if writable {
		if let Ok(bytes) = serde_json::to_vec(&cache) {
			let _ = atomic_write(&path, &bytes);
		}
	}
	Ok(cache.palette)
}

fn import_bytes(root: &Path, bytes: &[u8], name: String) -> Result<Imported> {
	if bytes.is_empty() || bytes.len() > MAX_BYTES { return Err("图片必须小于或等于 32 MiB".into()); }
	let format = image::guess_format(bytes).map_err(|_| "无法识别图片格式")?;
	let extension = match format { ImageFormat::Jpeg => "jpg", ImageFormat::Png => "png", ImageFormat::WebP => "webp", _ => return Err("仅支持静态 JPG、PNG、WebP 图片".into()) };
	if animated(bytes, format) { return Err("暂不支持动画图片，请选择静态图片".into()); }
	let (width, height) = ImageReader::with_format(Cursor::new(bytes), format).into_dimensions().map_err(|e| e.to_string())?;
	if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS { return Err("图片不得超过 4000 万像素".into()); }
	let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
	let mut limits = image::Limits::default();
	limits.max_alloc = Some(256 * 1024 * 1024);
	reader.limits(limits);
	let decoded = reader.decode().map_err(|e| format!("图片解码失败：{e}"))?;
	let id: String = Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect();
	let media = Media { id, name: name.chars().take(200).collect(), kind: "image".into(), extension: extension.into(), hue_source: HueSource::Follow, custom_hue_set: false, hue: 38 };
	let dir = media_dir(root, &media.id)?;
	std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
	let thumbnail = decoded.thumbnail(THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT);
	let mut encoded = Cursor::new(Vec::new());
	thumbnail.write_to(&mut encoded, ImageFormat::Png).map_err(|e| e.to_string())?;
	atomic_write(&dir.join("thumbnail.png"), encoded.get_ref())?;
	atomic_write(&dir.join(format!("original.{extension}")), bytes)?;
	let asset = asset(root, &media)?;
	let _ = palette_for_media(root, &media.id, Some(&thumbnail));
	Ok(Imported { asset, media })
}
async fn load_unlocked() -> Result<Appearance> {
	if let Some(raw) = super::ui_settings_get(KEY).await? {
		let config: Appearance = serde_json::from_str(&raw).map_err(|e| format!("外观配置损坏，未覆盖原配置：{e}"))?;
		validate(&config)?;
		return Ok(config);
	}
	let mut config = Appearance::default();
	if let Some(raw) = super::ui_settings_get("hue_value").await? { config.hue = raw.parse::<u16>().unwrap_or(38).min(360); }
	config.image.blur = if super::get_bool_setting("blur_enabled", true).await? { 5. } else { 0. };
	let legacy = super::settings_dir().await?.join("custom_backgrounds");
	if legacy.is_dir() {
		let mut paths = std::fs::read_dir(&legacy).map_err(|e| e.to_string())?.filter_map(|e| e.ok())
			.filter(|e| e.file_name().to_string_lossy().starts_with("current_background."))
			.map(|e| e.path()).collect::<Vec<_>>();
		paths.sort();
		for path in paths {
			let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
			if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_BYTES as u64 { return Err("旧背景文件无法安全迁移，已保留原文件".into()); }
			let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
			let dir = root().await?;
			let imported = import_bytes(&dir, &bytes, "原有背景".into())?;
			config.current_id = Some(imported.media.id.clone());
			config.media.push(imported.media);
			config.enabled = true;
			config.image.opacity = 100.;
			break;
		}
	}
	super::ui_settings_set(KEY, serde_json::to_string(&config).map_err(|e| e.to_string())?).await?;
	Ok(config)
}

#[tauri::command]
pub async fn appearance_load(app: tauri::AppHandle, legacy_hue: Option<u16>) -> Result<Appearance> {
	let _lock = LOCK.lock().await;
	let root = root().await?;
	app.asset_protocol_scope().allow_directory(&root, true).map_err(|e| e.to_string())?;
	let first_load = super::ui_settings_get(KEY).await?.is_none();
	let mut config = load_unlocked().await?;
	if first_load {
		if let Some(hue) = legacy_hue.filter(|h| *h <= 360) {
			config.hue = hue;
			super::ui_settings_set(KEY, serde_json::to_string(&config).map_err(|e| e.to_string())?).await?;
		}
	}
	Ok(config)
}
#[tauri::command]
pub async fn appearance_assets() -> Result<Vec<Asset>> {
	let _lock = LOCK.lock().await;
	let config = load_unlocked().await?;
	let root = root().await?;
	// Missing files remain in the document; the UI renders removable error tiles.
	Ok(config.media.iter().filter_map(|media| asset(&root, media).ok()).collect())
}
#[tauri::command]
pub async fn appearance_palette(id: String) -> Result<Palette> {
	let _lock = LOCK.lock().await;
	let root = root().await?;
	tauri::async_runtime::spawn_blocking(move || palette_for_media(&root, &id, None))
		.await.map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn appearance_import(bytes: Vec<u8>, name: String) -> Result<Imported> {
	let _lock = LOCK.lock().await;
	let root = root().await?;
	tauri::async_runtime::spawn_blocking(move || import_bytes(&root, &bytes, name)).await.map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn appearance_save(mut config: Appearance) -> Result<Appearance> {
	let _lock = LOCK.lock().await;
	validate(&config)?;
	let old = load_unlocked().await?;
	if old.revision != config.revision { return Err("外观配置已被更新，请重新打开设置后再保存".into()); }
	let root = root().await?;
	for media in &config.media {
		if !old.media.iter().any(|m| m.id == media.id && m.extension == media.extension) { asset(&root, media)?; }
	}
	config.revision += 1;
	super::ui_settings_set(KEY, serde_json::to_string(&config).map_err(|e| e.to_string())?).await?;
	// Delete only formerly committed media, after the document was saved.
	for media in &old.media {
		if !config.media.iter().any(|m| m.id == media.id) {
			if let Err(error) = remove_media(&root, &media.id) { tracing::warn!("背景副本清理失败：{error}"); }
		}
	}
	Ok(config)
}
fn remove_media(root: &Path, id: &str) -> Result<()> {
	let path = media_dir(root, id)?;
	if path.exists() { std::fs::remove_dir_all(path).map_err(|e| e.to_string())?; }
	Ok(())
}
#[tauri::command]
pub async fn appearance_discard(ids: Vec<String>) -> Result<()> {
	let _lock = LOCK.lock().await;
	let config = load_unlocked().await?;
	let root = root().await?;
	for id in ids {
		if !config.media.iter().any(|m| m.id == id) { remove_media(&root, &id)?; }
	}
	Ok(())
}
#[tauri::command]
pub async fn appearance_set_current(id: String, revision: u64) -> Result<()> {
	let _lock = LOCK.lock().await;
	let mut config = load_unlocked().await?;
	if config.revision != revision || !config.media.iter().any(|m| m.id == id) { return Err("背景列表已改变".into()); }
	config.current_id = Some(id);
	// Current selection is runtime state: persist without incrementing the
	// preferences revision, so rotation does not create a settings edit.
	super::ui_settings_set(KEY, serde_json::to_string(&config).map_err(|e| e.to_string())?).await
}

#[tauri::command]
pub async fn appearance_window_effect(window: tauri::Window, enabled: bool) -> Result<bool> {
	#[cfg(target_os = "windows")]
	{
		if enabled {
			window.set_effects(tauri::window::EffectsBuilder::new().effect(tauri::window::Effect::Acrylic).build()).map_err(|e| e.to_string())?;
			Ok(true)
		} else {
			window.set_effects(None::<tauri::utils::config::WindowEffectsConfig>).map_err(|e| e.to_string())?;
			Ok(false)
		}
	}
	#[cfg(not(target_os = "windows"))]
	{ let _ = (window, enabled); Ok(false) }
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn legacy_hue_settings_keep_their_source_and_manual_value() {
		let mut document = serde_json::to_value(Appearance::default()).unwrap();
		document.as_object_mut().unwrap().remove("autoHue");
		for (inherit, source) in [(true, "follow"), (false, "custom")] {
			document["media"] = serde_json::json!([{
				"id": "a".repeat(64), "name": "test", "kind": "image", "extension": "png",
				"inheritHue": inherit, "hue": 0
			}]);
			let loaded: Appearance = serde_json::from_value(document.clone()).unwrap();
			let saved = serde_json::to_value(loaded).unwrap();
			assert_eq!(saved["autoHue"], serde_json::json!({ "enabled": false, "mode": "smart" }));
			assert_eq!(saved["media"][0]["hueSource"], source);
			assert_eq!(saved["media"][0]["hue"], 0);
		}
	}
	#[test]
	fn rejects_traversal_and_invalid_settings() {
		assert!(!valid_id("../original.png"));
		let mut config = Appearance::default();
		assert!(validate(&config).is_ok());
		config.image.blur = f64::NAN;
		assert!(validate(&config).is_err());
		config.image.blur = 5.;
		config.interval_minutes = 0;
		assert!(validate(&config).is_err());
	}
	#[test]
	fn loads_older_window_effects_with_defaults() {
		let mut document = serde_json::to_value(Appearance::default()).unwrap();
		document["window"] = serde_json::json!({ "enabled": true, "opacity": 45., "noise": 12. });
		let config: Appearance = serde_json::from_value(document).unwrap();
		assert!(config.window.enabled);
		assert_eq!(config.window.opacity, 45.);
		assert_eq!(config.window.noise, 12.);
		assert_eq!(config.window.noise_scale, 1.);
		assert_eq!(config.window.tint, 0.);
		assert!(validate(&config).is_ok());
	}
	#[test]
	fn validates_window_noise_scale_and_tint() {
		let mut config = Appearance::default();
		for value in [0.25, 1., 4.] {
			config.window.noise_scale = value;
			assert!(validate(&config).is_ok());
		}
		for value in [0., 4.05, f64::NAN, f64::INFINITY] {
			config.window.noise_scale = value;
			assert!(validate(&config).is_err());
		}
		config.window.noise_scale = 1.;
		for value in [0., 50., 100.] {
			config.window.tint = value;
			assert!(validate(&config).is_ok());
		}
		for value in [-1., 101., f64::NAN, f64::INFINITY] {
			config.window.tint = value;
			assert!(validate(&config).is_err());
		}
	}
	#[test]
	fn loads_older_appearance_with_parallax_defaults() {
		let mut document = serde_json::to_value(Appearance::default()).unwrap();
		document.as_object_mut().unwrap().remove("parallax");
		document["revision"] = serde_json::json!(8);
		document["enabled"] = serde_json::json!(true);
		document["hue"] = serde_json::json!(212);
		document["rotate"] = serde_json::json!(true);
		document["image"]["opacity"] = serde_json::json!(73.);
		let config: Appearance = serde_json::from_value(document.clone()).unwrap();
		assert!(!config.parallax.enabled);
		assert_eq!(config.parallax.amount, 4.);
		assert!(validate(&config).is_ok());
		let mut saved = serde_json::to_value(config).unwrap();
		saved.as_object_mut().unwrap().remove("parallax");
		assert_eq!(saved, document);
	}
	#[test]
	fn parallax_round_trips_with_integer_and_fractional_amounts() {
		for amount in [serde_json::json!(7), serde_json::json!(7.5)] {
			let mut config = Appearance::default();
			config.parallax = serde_json::from_value(serde_json::json!({
				"enabled": true, "amount": amount,
			})).unwrap();
			assert!(validate(&config).is_ok());
			let saved = serde_json::to_string(&config).unwrap();
			let document: serde_json::Value = serde_json::from_str(&saved).unwrap();
			assert_eq!(document["parallax"]["enabled"], true);
			assert_eq!(document["parallax"]["amount"].as_f64(), Some(config.parallax.amount));
			let loaded: Appearance = serde_json::from_str(&saved).unwrap();
			assert!(loaded.parallax.enabled);
			assert_eq!(loaded.parallax.amount, config.parallax.amount);
			assert!(!loaded.rotate);
			assert!(validate(&loaded).is_ok());
		}
	}
	#[test]
	fn validates_parallax_amount_even_when_disabled() {
		let mut config = Appearance::default();
		for enabled in [false, true] {
			config.parallax.enabled = enabled;
			for value in [0., 4., 7.5, 20.] {
				config.parallax.amount = value;
				assert!(validate(&config).is_ok());
			}
			for value in [-0.1, 20.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
				config.parallax.amount = value;
				assert!(validate(&config).is_err());
			}
		}
	}
	#[test]
	fn hue_modes_and_overrides_round_trip() {
		let mut document = serde_json::to_value(Appearance::default()).unwrap();
		for (mode, source) in [("smart", "follow"), ("dominant", "fixed"), ("vibrant", "custom")] {
			document["autoHue"] = serde_json::json!({ "enabled": true, "mode": mode });
			document["media"] = serde_json::json!([{
				"id": "b".repeat(64), "name": "test", "kind": "image", "extension": "png",
				"hueSource": source, "customHueSet": true, "hue": 0
			}]);
			let loaded: Appearance = serde_json::from_value(document.clone()).unwrap();
			validate(&loaded).unwrap();
			assert_eq!(serde_json::to_value(loaded).unwrap(), document);
		}
	}

	#[test]
	fn imports_cache_palettes_and_rebuild_invalid_entries_from_the_thumbnail() {
		let root = tempfile::tempdir().unwrap();
		let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 16, image::Rgb([255, 0, 0])));
		let mut bytes = Cursor::new(Vec::new());
		image.write_to(&mut bytes, ImageFormat::Png).unwrap();
		let imported = import_bytes(root.path(), bytes.get_ref(), "red.png".into()).unwrap();
		let id = &imported.media.id;
		let path = media_dir(root.path(), id).unwrap().join("palette.json");
		let expected = read_palette(&path).unwrap();
		assert_ne!(expected, Palette::default());
		let other = image::DynamicImage::new_rgb8(1, 1);
		assert_eq!(palette_for_media(root.path(), id, Some(&other)).unwrap(), expected);
		std::fs::remove_file(&path).unwrap();
		assert_eq!(palette_for_media(root.path(), id, None).unwrap(), expected);
		let stale = PaletteCache { version: palette::VERSION + 1, palette: Palette::default() };
		let mut invalid = serde_json::to_value(PaletteCache { version: palette::VERSION, palette: Palette::default() }).unwrap();
		invalid["palette"]["colors"] = serde_json::json!([{ "hex": "#FF0000", "hue": 999 }]);
		for broken in [b"{".to_vec(), serde_json::to_vec(&stale).unwrap(), serde_json::to_vec(&invalid).unwrap(), vec![0; MAX_PALETTE_BYTES + 1]] {
			atomic_write(&path, &broken).unwrap();
			assert!(read_palette(&path).is_none());
			assert_eq!(palette_for_media(root.path(), id, None).unwrap(), expected);
			assert_eq!(read_palette(&path).unwrap(), expected);
		}
		assert_eq!(std::fs::read(imported.asset.original).unwrap(), *bytes.get_ref());
	}

	#[test]
	fn palette_requires_managed_media_and_bounded_thumbnails() {
		let root = tempfile::tempdir().unwrap();
		assert!(palette_for_media(root.path(), "../thumbnail.png", None).is_err());
		let id = "c".repeat(64);
		let dir = media_dir(root.path(), &id).unwrap();
		std::fs::create_dir(&dir).unwrap();
		assert!(palette_for_media(root.path(), &id, None).is_err());
		atomic_write(&dir.join("original.png"), b"original").unwrap();
		let thumbnail = dir.join("thumbnail.png");
		let mut wide = Cursor::new(Vec::new());
		image::DynamicImage::new_rgb8(THUMBNAIL_WIDTH + 1, 1).write_to(&mut wide, ImageFormat::Png).unwrap();
		for invalid in [b"invalid".to_vec(), wide.into_inner(), vec![0; MAX_THUMBNAIL_BYTES + 1]] {
			atomic_write(&thumbnail, &invalid).unwrap();
			assert!(palette_for_media(root.path(), &id, None).is_err());
			assert!(!dir.join("palette.json").exists());
		}
	}

	#[test]
	fn imports_are_deduplicated_and_preserve_bytes() {
		let root = tempfile::tempdir().unwrap();
		let mut bytes = Cursor::new(Vec::new());
		image::DynamicImage::new_rgb8(8, 8).write_to(&mut bytes, ImageFormat::Png).unwrap();
		let first = import_bytes(root.path(), bytes.get_ref(), "a.png".into()).unwrap();
		let cache = media_dir(root.path(), &first.media.id).unwrap().join("palette.json");
		assert_eq!(read_palette(&cache), Some(Palette::default()));
		let second = import_bytes(root.path(), bytes.get_ref(), "b.png".into()).unwrap();
		assert_eq!(first.media.id, second.media.id);
		assert_eq!(std::fs::read(first.asset.original).unwrap(), *bytes.get_ref());
	}
}
