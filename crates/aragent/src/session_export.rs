//! Portable session export for hosts that ship one session as a file.
//!
//! The Android bridge exposes `exportSessionZip`: it packages the durable
//! session bundle, a plain JSONL transcript, and whichever referenced artifact
//! files and blobs still exist on disk. Nothing is read from the workspace and
//! no recorded tool call is executed.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::session_store::SqliteStore;

/// Blob reference marker used in persisted payloads (`blob:sha256:<hex>`).
const BLOB_PREFIX: &str = "blob:sha256:";

/// Export one durable session to `output` as a zip archive, returning its size.
///
/// `sessions_dir` is the host's sessions root (`<agent dir>/sessions`): the
/// database, artifact directory and blob directory all derive from it.
pub fn export_session_zip(
	sessions_dir: &Path,
	session_id: &str,
	output: &Path,
) -> Result<u64, String> {
	let db_path = crate::durable_session::database_path(sessions_dir);
	let exists = crate::durable_session::session_exists(&db_path, session_id)
		.map_err(|error| format!("cannot inspect {}: {error}", db_path.display()))?;
	if !exists {
		return Err(format!("session {session_id} not found"));
	}
	let store = SqliteStore::open_read_only(&db_path)
		.map_err(|error| format!("cannot open {}: {error}", db_path.display()))?;
	let bundle = store
		.export_session_bundle(session_id)
		.map_err(|error| format!("cannot export session {session_id}: {error}"))?;

	let mut files: Vec<(String, Vec<u8>)> = Vec::new();
	let bundle_json = serde_json::to_string_pretty(&bundle)
		.map_err(|error| format!("cannot serialize session bundle: {error}"))?;
	// Blob references are collected from the exact bundle text that ships, so
	// the archive can never name a blob it did not also scan for.
	let referenced = blob_hashes(&bundle_json);
	files.push(("session.json".to_string(), bundle_json.clone().into_bytes()));

	let mut transcript = String::new();
	for message in &bundle.messages {
		let line = serde_json::to_string(&message.payload)
			.map_err(|error| format!("cannot serialize transcript line: {error}"))?;
		transcript.push_str(&line);
		transcript.push('\n');
	}
	files.push(("transcript.jsonl".to_string(), transcript.into_bytes()));

	let session_file = crate::durable_session::session_path(sessions_dir, session_id);
	if let Some(dir) = crate::session::artifacts_directory_for(&session_file)
		.filter(|dir| dir.is_dir())
	{
		collect_files(&dir, "artifacts", &mut files)?;
	}
	if let Some(blobs) = sessions_dir.parent().map(|parent| parent.join("blobs"))
		&& blobs.is_dir()
	{
		for hash in referenced {
			let path = blobs.join(&hash);
			if let Ok(bytes) = fs::read(&path) {
				files.push((format!("blobs/{hash}"), bytes));
			}
		}
	}

	write_zip(output, &files)?;
	let bytes = fs::metadata(output).map_err(|error| {
		format!("cannot inspect {}: {error}", output.display())
	})?;
	Ok(bytes.len())
}

/// Every 64-hex-character blob hash referenced in `text`, in sorted order.
fn blob_hashes(text: &str) -> BTreeSet<String> {
	let mut hashes = BTreeSet::new();
	let mut rest = text;
	while let Some(position) = rest.find(BLOB_PREFIX) {
		rest = &rest[position + BLOB_PREFIX.len()..];
		let hash: String = rest
			.chars()
			.take_while(char::is_ascii_hexdigit)
			.collect();
		if hash.len() == 64 {
			hashes.insert(hash);
		}
	}
	hashes
}

/// Append every regular file below `dir` under `prefix`, keeping the relative
/// path with forward slashes so the archive is portable.
fn collect_files(
	dir: &Path,
	prefix: &str,
	files: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
	let entries = fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
	for entry in entries {
		let entry = entry.map_err(|error| format!("{}: {error}", dir.display()))?;
		let path = entry.path();
		let name = entry.file_name().to_string_lossy().to_string();
		let name = format!("{prefix}/{name}");
		let metadata = entry
			.metadata()
			.map_err(|error| format!("{}: {error}", path.display()))?;
		if metadata.is_dir() {
			collect_files(&path, &name, files)?;
		} else if metadata.is_file() {
			let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
			files.push((name, bytes));
		}
	}
	Ok(())
}

/// Replace `output` with a zip of `files` only after every entry is written.
fn write_zip(output: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
	let parent: Option<PathBuf> = output
		.parent()
		.filter(|parent| !parent.as_os_str().is_empty())
		.map(Path::to_path_buf);
	if let Some(parent) = parent {
		fs::create_dir_all(&parent)
			.map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
	}
	let file_name = output
		.file_name()
		.and_then(|name| name.to_str())
		.ok_or_else(|| "session export must name a file".to_string())?;
	let temporary = output.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
	{
		let file = fs::File::create(&temporary)
			.map_err(|error| format!("cannot create {}: {error}", temporary.display()))?;
		let mut zip = zip::ZipWriter::new(file);
		let options = zip::write::SimpleFileOptions::default()
			.compression_method(zip::CompressionMethod::Deflated)
			.unix_permissions(0o644);
		for (name, bytes) in files {
			zip.start_file(name.as_str(), options)
				.map_err(|error| format!("cannot write {name}: {error}"))?;
			zip.write_all(bytes)
				.map_err(|error| format!("cannot write {name}: {error}"))?;
		}
		zip.finish()
			.map_err(|error| format!("cannot finish {}: {error}", temporary.display()))?;
	}
	if let Err(error) = fs::rename(&temporary, output) {
		let _ = fs::remove_file(&temporary);
		return Err(format!("cannot replace {}: {error}", output.display()));
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn blob_hashes_only_match_full_references() {
		let hash = "a".repeat(64);
		let text = format!(
			"prefix blob:sha256:{hash} suffix blob:sha256:short blob:sha256:{}",
			"b".repeat(63)
		);
		let hashes = blob_hashes(&text);
		assert_eq!(hashes.len(), 1);
		assert!(hashes.contains(&hash));
	}

	#[test]
	fn zip_archive_contains_every_file() {
		let dir = std::env::temp_dir().join(format!(
			"aragent-export-{}-{:?}",
			std::process::id(),
			std::thread::current().id()
		));
		fs::create_dir_all(&dir).expect("temp dir");
		let output = dir.join("session.zip");
		let files = vec![
			("session.json".to_string(), b"{}".to_vec()),
			("transcript.jsonl".to_string(), b"{}\n".to_vec()),
			("artifacts/a.txt".to_string(), b"a".to_vec()),
		];
		write_zip(&output, &files).expect("zip");
		let mut archive = zip::ZipArchive::new(fs::File::open(&output).expect("open zip"))
			.expect("read zip");
		assert_eq!(archive.len(), 3);
		let mut names: Vec<String> = (0..archive.len())
			.map(|index| archive.by_index(index).expect("entry").name().expect("name").to_string())
			.collect();
		names.sort();
		assert_eq!(names, vec!["artifacts/a.txt", "session.json", "transcript.jsonl"]);
		fs::remove_dir_all(&dir).ok();
	}
}
