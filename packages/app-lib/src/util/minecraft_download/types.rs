use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Preference {
	#[default]
	Auto,
	OfficialFirst,
	MirrorFirst,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub(crate) enum Family {
	Launcher,
	Asset,
	Library,
	Metadata,
	Loader,
	Java,
}

#[derive(Clone, Debug)]
pub(crate) struct Route {
	pub url: Url,
	pub mirror: bool,
	/// Delegation is granted by candidate construction, never by a user URL.
	pub delegate: bool,
}

impl Route {
	pub fn authority(&self) -> String {
		self.url.host_str().unwrap_or_default().to_ascii_lowercase()
	}
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContentKind {
	Binary,
	Json,
	Jar,
}

#[derive(Clone, Debug)]
pub(crate) struct Integrity {
	pub sha1: Option<String>,
	pub size: Option<u64>,
	pub kind: ContentKind,
}

impl Integrity {
	pub fn trusted(&self) -> bool {
		self.sha1.as_ref().is_some_and(|hash| hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
	}

	pub fn resumable(&self) -> bool {
		self.trusted() && self.size.is_some_and(|size| size > 0)
	}
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum FailureKind {
	Network,
	RateLimited,
	NotFound,
	Protocol,
	RangeUnsupported,
	Integrity,
	Policy,
	Rejected,
	Local,
	Cancelled,
	Slow,
	NodeCooling,
}

#[derive(Debug)]
pub(crate) struct Failure {
	pub kind: FailureKind,
	pub error: crate::Error,
	pub retry_after: Option<Duration>,
	pub authority: Option<String>,
	pub network_bytes: u64,
	pub prior_kind: Option<FailureKind>,
}

impl Failure {
	pub fn new(kind: FailureKind, message: impl Into<String>) -> Self {
		let message = message.into();
		let error = match kind {
			FailureKind::Local => crate::ErrorKind::FSError(message),
			FailureKind::Cancelled => crate::ErrorKind::InputError(message),
			_ => crate::ErrorKind::Download(crate::error::DownloadError { kind: kind.error_kind(), message }),
		};
		Self { kind, error: error.into(), retry_after: None, authority: None, network_bytes: 0, prior_kind: None }
	}

	pub fn local(error: crate::Error) -> Self {
		Self { kind: FailureKind::Local, error, retry_after: None, authority: None, network_bytes: 0, prior_kind: None }
	}

	pub fn cancelled(error: crate::Error) -> Self {
		Self { kind: FailureKind::Cancelled, error, retry_after: None, authority: None, network_bytes: 0, prior_kind: None }
	}

	pub fn retryable(&self) -> bool {
		(self.prior_kind != Some(FailureKind::Integrity) || self.kind == FailureKind::NodeCooling)
			&& matches!(self.kind, FailureKind::Network | FailureKind::RateLimited | FailureKind::Protocol | FailureKind::Slow | FailureKind::NodeCooling)
	}
}

impl FailureKind {
	pub fn error_kind(self) -> crate::error::DownloadErrorKind {
		use crate::error::DownloadErrorKind as Kind;
		match self {
			Self::Network | Self::RateLimited | Self::Slow | Self::NodeCooling => Kind::Network,
			Self::Protocol | Self::RangeUnsupported => Kind::Protocol,
			Self::Integrity => Kind::Integrity,
			Self::Policy | Self::Rejected => Kind::Policy,
			Self::NotFound => Kind::NotFound,
			Self::Local | Self::Cancelled => unreachable!("local errors retain their original kind"),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn recovery_failure_is_terminal_except_for_unattempted_cooling_nodes() {
		for kind in [FailureKind::Network, FailureKind::Protocol, FailureKind::Integrity, FailureKind::Policy, FailureKind::NotFound, FailureKind::NodeCooling] {
			let mut failure = Failure::new(kind, "recovery failed");
			failure.prior_kind = Some(FailureKind::Integrity);
			assert_eq!(failure.retryable(), kind == FailureKind::NodeCooling);
		}
	}

	#[test]
	fn failures_keep_download_classification_instead_of_filesystem_errors() {
		for (kind, code) in [
			(FailureKind::Network, "network_error"),
			(FailureKind::Protocol, "download_protocol_error"),
			(FailureKind::RangeUnsupported, "download_protocol_error"),
			(FailureKind::Integrity, "download_integrity_error"),
			(FailureKind::Policy, "download_policy_error"),
			(FailureKind::NotFound, "download_not_found"),
			(FailureKind::NodeCooling, "network_error"),
		] {
			assert_eq!(crate::error::error_code(&Failure::new(kind, "safe reason").error), code);
		}
		let local = Failure::local(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
		assert_eq!(crate::error::error_code(&local.error), "permission_denied");
	}
}
