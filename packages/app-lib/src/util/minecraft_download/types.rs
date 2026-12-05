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
	Integrity,
	Policy,
	Rejected,
	Local,
	Cancelled,
	Slow,
}

#[derive(Debug)]
pub(crate) struct Failure {
	pub kind: FailureKind,
	pub error: crate::Error,
	pub retry_after: Option<Duration>,
	pub authority: Option<String>,
	pub network_bytes: u64,
}

impl Failure {
	pub fn new(kind: FailureKind, message: impl Into<String>) -> Self {
		Self { kind, error: crate::ErrorKind::FSError(message.into()).into(), retry_after: None, authority: None, network_bytes: 0 }
	}

	pub fn local(error: crate::Error) -> Self {
		Self { kind: FailureKind::Local, error, retry_after: None, authority: None, network_bytes: 0 }
	}

	pub fn cancelled(error: crate::Error) -> Self {
		Self { kind: FailureKind::Cancelled, error, retry_after: None, authority: None, network_bytes: 0 }
	}

	pub fn retryable(&self) -> bool {
		matches!(self.kind, FailureKind::Network | FailureKind::RateLimited | FailureKind::Protocol | FailureKind::Slow)
	}
}
