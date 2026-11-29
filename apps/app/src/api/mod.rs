use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};
use theseus::error_code;

pub mod announcements;
pub mod auth;
pub mod import;
pub mod install;
pub mod instance;
pub mod jre;
pub mod logs;
pub mod metadata;
pub mod minecraft_skins;
pub mod mr_auth;
pub mod onboarding_checklist;
pub mod plugins;
pub mod process;
pub mod reports;
pub mod settings;
pub mod shortcuts;
pub mod tags;
mod thumbnails;
pub mod users;
pub mod utils;

pub mod ads;
#[cfg(target_os = "macos")]
mod ads_occlusion_macos;
#[cfg(windows)]
mod ads_occlusion_windows;
pub mod cache;
pub mod content_sources;
pub mod files;
pub mod friends;
pub mod worlds;

mod oauth_utils;

pub type Result<T> = std::result::Result<T, CommandError>;

#[derive(Debug)]
pub struct CommandError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for CommandError {
	fn from(error: E) -> Self {
		Self(error.into())
	}
}

impl Serialize for CommandError {
	fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		tracing::warn!("{:?}", self.0);
		let reason = theseus::error_kinds(&self.0).find_map(|kind| match kind {
			theseus::ErrorKind::SharedInstanceUnavailable(reason) => Some(reason),
			_ => None,
		});
		let code = if reason.is_some() {
			"shared_instance_unavailable"
		} else if theseus::error_kinds(&self.0).any(|kind| matches!(kind, theseus::ErrorKind::SharedInstancesApiError)) {
			"shared_instances_api_error"
		} else {
			error_code(&self.0)
		};
		let mut state = serializer.serialize_struct("CommandError", 2 + usize::from(reason.is_some()))?;
		state.serialize_field("message", &format!("{:#}", self.0))?;
		state.serialize_field("code", code)?;
		if let Some(reason) = reason {
			state.serialize_field("reason", &reason.to_string())?;
		}
		state.end()
	}
}
