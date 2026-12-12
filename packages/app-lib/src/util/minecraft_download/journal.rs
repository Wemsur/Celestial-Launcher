//! A journal is a hint, never proof of content. Only synced, rehashed prefixes survive restart.
use super::types::{Failure, FailureKind, Integrity};
use fs4::tokio::AsyncFileExt;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::{Path, PathBuf}, sync::{LazyLock, Mutex}, time::{Duration, SystemTime}};
use tokio::{fs::{self, File, OpenOptions}, io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt}};

const VERSION: u32 = 1;
const MAX_SIDECAR: u64 = 16 * 1024;
const MAX_FILE: u64 = 16 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 32;
const MAX_TOTAL: u64 = 32 * 1024 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
static LIVE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

pub(super) fn local(error: impl Into<crate::Error>) -> Failure {
	Failure::local(error.into())
}

struct Live(PathBuf);
impl Live {
	fn acquire(path: PathBuf) -> Option<Self> {
		let inserted = LIVE.lock().unwrap_or_else(|e| e.into_inner()).insert(path.clone());
		// then_some would drop a rejected guard while holding this same mutex.
		if inserted { Some(Self(path)) } else { None }
	}
}
impl Drop for Live {
	fn drop(&mut self) {
		LIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
	}
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Range {
	pub start: u64,
	pub end: u64,
	pub committed: u64,
	pub digest: String,
}
impl Range {
	pub fn cursor(&self) -> u64 { self.start + self.committed }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
	version: u32,
	size: u64,
	sha1: String,
	ranges: Vec<Range>,
}
impl Record {
	fn valid(&self, size: u64, hash: &str) -> bool {
		if self.version != VERSION || self.size != size || self.sha1 != hash || !(1..=4).contains(&self.ranges.len()) {
			return false;
		}
		let mut cursor = 0;
		for range in &self.ranges {
			if range.start != cursor || range.end <= range.start || range.end > size
				|| range.committed > range.end - range.start || !hex_hash(&range.digest) {
				return false;
			}
			cursor = range.end;
		}
		cursor == size
	}
}
fn hex_hash(hash: &str) -> bool {
	hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Locks are held through verification and publication. Lock *files* are never unlinked:
/// unlinking a locked inode would let another process acquire a different lock at the same name.
pub(super) struct Journal {
	pub path: PathBuf,
	pub ranges: Vec<Range>,
	sidecar: PathBuf,
	size: u64,
	hash: String,
	_lock: File,
	_live: Live,
}
impl Journal {
	pub async fn open(staging: &Path, integrity: &Integrity) -> Result<Option<Self>, Failure> {
		let Some(size) = integrity.size.filter(|size| *size > 0 && *size <= MAX_FILE) else { return Ok(None) };
		if !integrity.resumable() { return Ok(None); }
		let hash = integrity.sha1.as_ref().expect("resumable hash").to_ascii_lowercase();
		let directory = staging.join("minecraft-resume");
		fs::create_dir_all(&directory).await.map_err(local)?;
		let directory = fs::canonicalize(directory).await.map_err(local)?;
		cleanup(&directory, size).await?;
		let key = format!("{hash}-{size}");
		let lock_path = directory.join(format!("{key}.lock"));
		// A competing in-process download uses an isolated temporary file instead.
		let Some(live) = Live::acquire(lock_path.clone()) else { return Ok(None) };
		let lock = open_regular(&lock_path, true).await?;
		match AsyncFileExt::try_lock(&lock) {
			Ok(()) => {}
			Err(fs4::TryLockError::WouldBlock) => return Ok(None),
			Err(fs4::TryLockError::Error(error)) => return Err(local(error)),
		}
		let mut journal = Self {
			path: directory.join(format!("{key}.part")),
			sidecar: directory.join(format!("{key}.json")),
			ranges: partition(size, 2), size, hash, _lock: lock, _live: live,
		};
		let restored = journal.restore().await?;
		if !restored { journal.reset().await?; }
		Ok(Some(journal))
	}

	async fn restore(&mut self) -> Result<bool, Failure> {
		let Some(bytes) = read_bounded(&self.sidecar, MAX_SIDECAR).await? else { return Ok(false) };
		let Ok(record) = serde_json::from_slice::<Record>(&bytes) else { return Ok(false) };
		if !record.valid(self.size, &self.hash) { return Ok(false); }
		let metadata = match fs::symlink_metadata(&self.path).await {
			Ok(value) => value,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
			Err(error) => return Err(local(error)),
		};
		if !metadata.is_file() || metadata.len() != self.size { return Ok(false); }
		for range in &record.ranges {
			if prefix_hasher(&self.path, range.start, range.committed).await?.hexdigest() != range.digest {
				return Ok(false);
			}
		}
		self.ranges = record.ranges;
		Ok(true)
	}

	pub async fn reset(&mut self) -> Result<(), Failure> {
		self.clear().await?;
		self.ranges = partition(self.size, 2);
		let file = OpenOptions::new().write(true).create_new(true).open(&self.path).await.map_err(local)?;
		file.set_len(self.size).await.map_err(local)?;
		file.sync_data().await.map_err(local)?;
		self.save().await
	}

	/// Call only after the data handle has sync_data'd the corresponding prefix.
	pub async fn save(&self) -> Result<(), Failure> {
		let record = Record { version: VERSION, size: self.size, sha1: self.hash.clone(), ranges: self.ranges.clone() };
		if !record.valid(self.size, &self.hash) { return Err(Failure::new(FailureKind::Local, "invalid resume coverage")); }
		let bytes = serde_json::to_vec(&record).map_err(local)?;
		let directory = self.sidecar.parent().expect("journal parent");
		let (mut file, temporary) = crate::util::content_hash::temporary_file(Some(directory)).await.map_err(Failure::local)?;
		file.write_all(&bytes).await.map_err(local)?;
		file.sync_data().await.map_err(local)?;
		drop(file);
		// Commit the short atomic rename synchronously. A detached blocking rename
		// could outlive cancellation/the content lock and overwrite a newer generation.
		temporary.persist(&self.sidecar).map_err(local)?;
		Ok(())
	}

	pub async fn clear(&self) -> Result<(), Failure> {
		remove(&self.sidecar).await?;
		remove(&self.path).await
	}
}

pub(super) fn partition(size: u64, count: u64) -> Vec<Range> {
	let count = count.min(size);
	(0..count).map(|index| Range {
		start: (size / count) * index,
		end: if index + 1 == count { size } else { (size / count) * (index + 1) },
		committed: 0,
		digest: sha1_smol::Sha1::new().hexdigest(),
	}).collect()
}

pub(super) async fn prefix_hasher(path: &Path, start: u64, length: u64) -> Result<sha1_smol::Sha1, Failure> {
	let mut file = File::open(path).await.map_err(local)?;
	file.seek(std::io::SeekFrom::Start(start)).await.map_err(local)?;
	let mut left = length;
	let mut buffer = vec![0; 256 * 1024];
	let mut hash = sha1_smol::Sha1::new();
	while left > 0 {
		let limit = left.min(buffer.len() as u64) as usize;
		let read = file.read(&mut buffer[..limit]).await.map_err(local)?;
		if read == 0 { return Err(Failure::new(FailureKind::Local, "truncated resume prefix")); }
		hash.update(&buffer[..read]);
		left -= read as u64;
	}
	Ok(hash)
}

async fn open_regular(path: &Path, create: bool) -> Result<File, Failure> {
	match fs::symlink_metadata(path).await {
		Ok(metadata) if !metadata.is_file() => return Err(Failure::new(FailureKind::Local, "resume path is not a regular file")),
		Ok(_) => {}
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
		Err(error) => return Err(local(error)),
	}
	OpenOptions::new().read(true).write(true).create(create).truncate(false).open(path).await.map_err(local)
}
async fn read_bounded(path: &Path, bound: u64) -> Result<Option<Vec<u8>>, Failure> {
	let metadata = match fs::symlink_metadata(path).await {
		Ok(value) => value,
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
		Err(error) => return Err(local(error)),
	};
	if !metadata.is_file() || metadata.len() > bound { return Ok(None); }
	let mut bytes = Vec::new();
	File::open(path).await.map_err(local)?.take(bound + 1).read_to_end(&mut bytes).await.map_err(local)?;
	Ok((bytes.len() as u64 <= bound).then_some(bytes))
}
async fn remove(path: &Path) -> Result<(), Failure> {
	match fs::remove_file(path).await {
		Ok(()) => Ok(()),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
		Err(error) => Err(local(error)),
	}
}

/// Consider only our exact hash-size names and never delete a live generation.
/// Retained data is bounded by count, logical size (including sparse files), and age.
async fn cleanup(directory: &Path, reserve: u64) -> Result<(), Failure> {
	let mut entries = fs::read_dir(directory).await.map_err(local)?;
	let mut candidates = Vec::new();
	while let Some(entry) = entries.next_entry().await.map_err(local)? {
		let name = entry.file_name();
		let Some(name) = name.to_str() else { continue };
		let Some(key) = name.strip_suffix(".part").or_else(|| name.strip_suffix(".json")) else { continue };
		let Some((hash, size)) = key.split_once('-') else { continue };
		if !hex_hash(hash) || size.parse::<u64>().is_err() { continue; }
		let metadata = entry.metadata().await.map_err(local)?;
		candidates.push((metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH), key.to_owned()));
	}
	candidates.sort_by(|left, right| right.0.cmp(&left.0));
	let mut seen = HashSet::new();
	// Reserve one incoming generation before admitting a new partial file.
	let mut count = usize::from(reserve > 0);
	let mut total = reserve;
	for (modified, key) in candidates {
		if !seen.insert(key.clone()) { continue; }
		let lock_path = directory.join(format!("{key}.lock"));
		let Some(_live) = Live::acquire(lock_path.clone()) else { continue };
		let lock = open_regular(&lock_path, true).await?;
		match AsyncFileExt::try_lock(&lock) {
			Ok(()) => {}
			Err(fs4::TryLockError::WouldBlock) => continue,
			Err(fs4::TryLockError::Error(error)) => return Err(local(error)),
		}
		let part = directory.join(format!("{key}.part"));
		let size = fs::symlink_metadata(&part).await.map(|m| m.len()).unwrap_or(0);
		count += 1;
		total = total.saturating_add(size);
		if count > MAX_ENTRIES || total > MAX_TOTAL || size > MAX_FILE
			|| SystemTime::now().duration_since(modified).unwrap_or_default() > MAX_AGE {
			remove(&directory.join(format!("{key}.json"))).await?;
			remove(&part).await?;
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	fn integrity() -> Integrity {
		Integrity { sha1: Some(sha1_smol::Sha1::from(b"abcdefgh").hexdigest()), size: Some(8), kind: super::super::types::ContentKind::Binary }
	}
	#[test]
	fn duplicate_live_acquisition_preserves_the_original_owner() {
		let path = PathBuf::from(format!("minecraft-resume-live-{}", uuid::Uuid::new_v4()));
		let first = Live::acquire(path.clone()).expect("first owner");
		assert!(Live::acquire(path.clone()).is_none());
		assert!(Live::acquire(path.clone()).is_none());
		drop(first);
		let next = Live::acquire(path).expect("released reservation can be acquired again");
		drop(next);
	}

	#[test]
	fn rejects_overlap_overflow_and_unknown_version() {
		let mut record = Record { version: VERSION, size: 8, sha1: "a".repeat(40), ranges: partition(8, 2) };
		assert!(record.valid(8, &"a".repeat(40)));
		record.ranges[1].start = 3;
		assert!(!record.valid(8, &"a".repeat(40)));
		record.ranges = partition(8, 2);
		record.ranges[0].committed = u64::MAX;
		assert!(!record.valid(8, &"a".repeat(40)));
		record.ranges = partition(8, 2);
		record.version += 1;
		assert!(!record.valid(8, &"a".repeat(40)));
	}
	#[tokio::test]
	async fn corrupt_sidecar_and_prefix_restart_without_trusting_bytes() {
		let directory = tempfile::tempdir().unwrap();
		let mut journal = Journal::open(directory.path(), &integrity()).await.unwrap().unwrap();
		fs::write(&journal.sidecar, b"{broken").await.unwrap();
		assert!(!journal.restore().await.unwrap());
		journal.reset().await.unwrap();
		fs::write(&journal.path, b"abcdefgh").await.unwrap();
		journal.ranges[0].committed = 4;
		journal.ranges[0].digest = sha1_smol::Sha1::from(b"abcd").hexdigest();
		journal.save().await.unwrap();
		assert!(journal.restore().await.unwrap());
		fs::write(&journal.path, b"Xbcdefgh").await.unwrap();
		assert!(!journal.restore().await.unwrap());
	}
	#[tokio::test]
	async fn opening_another_journal_skips_the_active_generation() {
		let directory = tempfile::tempdir().unwrap();
		let first = Journal::open(directory.path(), &integrity()).await.unwrap().unwrap();
		let mut other = integrity();
		other.sha1 = Some(sha1_smol::Sha1::from(b"ijklmnop").hexdigest());
		let second = Journal::open(directory.path(), &other).await.unwrap().unwrap();
		assert_ne!(first.path, second.path);
		assert!(first.path.exists());
		assert!(second.path.exists());
		assert!(Journal::open(directory.path(), &integrity()).await.unwrap().is_none());
	}

	#[tokio::test]
	async fn live_journal_is_not_reopened_or_cleaned() {
		let directory = tempfile::tempdir().unwrap();
		let first = Journal::open(directory.path(), &integrity()).await.unwrap().unwrap();
		assert!(Journal::open(directory.path(), &integrity()).await.unwrap().is_none());
		cleanup(first.path.parent().unwrap(), 0).await.unwrap();
		assert!(first.path.exists());
	}
}
