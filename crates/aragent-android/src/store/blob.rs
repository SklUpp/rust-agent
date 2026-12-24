use std::{
	fs,
	io::Write,
	path::{Path, PathBuf},
};

use aragent_engine::{EventKind, JournalEvent, Result, decode_base64};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use super::{FILE_MODE, io_error, set_dir_mode, set_file_mode, sync_dir, unique_id};

/// Encoded `data_base64` length at/above which an attachment payload is
/// extracted to the CAS instead of inlined in the journal line. Small
/// payloads stay inline so replay needs no second lookup (OMP blob-store
/// threshold semantics, kept at the byte-length of the stored field).
pub(crate) const BLOB_THRESHOLD_BYTES: usize = 1024;

/// Marker replacing an extracted payload in the journal:
/// `blob:<64 lowercase hex sha256>`. The blob bytes base64-encode back
/// into `data_base64` on load; sibling fields (kind/mime/name) stay.
pub(crate) const BLOB_MARKER_PREFIX: &str = "blob:";

/// Content-addressed store: one file per payload under `<root>/<sha256>`,
/// shared across sessions so fork copies (which carry markers verbatim)
/// resolve in the forked session too. Blobs are infallible to re-put
/// (dedupe by hash) and never deleted with a session — a CAS orphan is
/// harmless, a dangling marker is not.
pub(crate) struct BlobStore {
	root: PathBuf,
}

impl BlobStore {
	pub(crate) fn new(root: PathBuf) -> Result<Self> {
		fs::create_dir_all(&root).map_err(io_error)?;
		set_dir_mode(&root);
		Ok(Self { root })
	}

	fn blob_path(&self, sha256: &str) -> PathBuf {
		self.root.join(sha256)
	}

	/// Stores `bytes` under their sha256 (no rewrite when already present)
	/// via temp file + `sync_data` + atomic rename, and returns the hex
	/// digest. Hash verification on read is skipped for perf: a torn or
	/// tampered blob surfaces as a missing payload, never as corrupt
	/// journal structure.
	pub(crate) fn put(&self, bytes: &[u8]) -> Result<String> {
		let sha256 = sha256_hex(bytes);
		let path = self.blob_path(&sha256);
		if path.exists() {
			return Ok(sha256);
		}
		let tmp = self
			.root
			.join(format!(".tmp-{sha256}-{}", unique_id("blob")));
		let result = (|tmp: &Path| -> std::io::Result<()> {
			let mut options = fs::OpenOptions::new();
			options.write(true).create_new(true);
			#[cfg(unix)]
			options.mode(FILE_MODE);
			let mut file = options.open(tmp)?;
			file.write_all(bytes)?;
			file.sync_data()?;
			drop(file);
			set_file_mode(tmp);
			fs::rename(tmp, &path)?;
			sync_dir(&self.root)?;
			Ok(())
		})(&tmp);
		if let Err(error) = result {
			// A racing put may have landed the same blob first; only a
			// still-absent blob is an error.
			let _ = fs::remove_file(&tmp);
			if !path.exists() {
				return Err(io_error(error));
			}
		}
		Ok(sha256)
	}

	pub(crate) fn get(&self, sha256: &str) -> Option<Vec<u8>> {
		if !is_sha256_hex(sha256) {
			return None;
		}
		fs::read(self.blob_path(sha256)).ok()
	}

	pub(crate) fn exists(&self, sha256: &str) -> bool {
		is_sha256_hex(sha256) && self.blob_path(sha256).exists()
	}

	/// Persistence intercept over a serialized event line: a large
	/// `data_base64` on an attachment-shaped object sitting directly in
	/// an `attachments` array is decoded, put into the CAS, and replaced
	/// in place by `blob:<sha256>`. The in-memory event keeps its inline
	/// payload; only the journal line carries the marker. Undecodable
	/// values stay inline (the truncate guard still bounds the line).
	///
	/// Extraction is deliberately scoped to exactly the shape the
	/// load path resolves ([`BlobStore::resolve_events`]: user-message
	/// attachment `data_base64`s): a `data_base64` key anywhere else —
	/// tool-call arguments, `ToolResultData.details`, … — is caller
	/// payload, not an attachment, and must roundtrip byte-identical.
	/// Generic anywhere-extraction paired with attachment-only resolve
	/// silently corrupted such payloads into unresolved markers.
	pub(crate) fn extract_value(&self, value: &mut serde_json::Value) -> Result<()> {
		self.extract_inner(value, false)
	}

	fn extract_inner(&self, value: &mut serde_json::Value, in_attachments: bool) -> Result<()> {
		match value {
			serde_json::Value::Object(map) => {
				if in_attachments && is_attachment_shaped(map) {
					if let Some(serde_json::Value::String(payload)) = map.get_mut("data_base64") {
						if payload.len() >= BLOB_THRESHOLD_BYTES
							&& !payload.starts_with(BLOB_MARKER_PREFIX)
						{
							if let Ok(bytes) = decode_base64(payload) {
								let sha256 = self.put(&bytes)?;
								*payload = format!("{BLOB_MARKER_PREFIX}{sha256}");
							}
						}
					}
				}
				for (key, child) in map.iter_mut() {
					self.extract_inner(child, key == "attachments")?;
				}
				Ok(())
			},
			serde_json::Value::Array(items) => {
				for child in items {
					self.extract_inner(child, in_attachments)?;
				}
				Ok(())
			},
			_ => Ok(()),
		}
	}

	/// Load-path inverse of [`BlobStore::extract_value`]: `blob:<sha256>`
	/// markers in user-message attachments are replaced with the stored
	/// payload re-encoded as base64. A missing blob clears the payload
	/// (attachment shell kept) — opening a session must never fail over a
	/// lost blob. `UserMessage` is the only journaled kind carrying
	/// attachments today.
	pub(crate) fn resolve_events(&self, events: &mut [JournalEvent]) {
		for event in events {
			let EventKind::UserMessage { data, .. } = &mut event.kind else {
				continue;
			};
			for attachment in &mut data.attachments {
				let Some(sha256) = attachment.data_base64.strip_prefix(BLOB_MARKER_PREFIX) else {
					continue;
				};
				match self.get(sha256) {
					Some(bytes) => attachment.data_base64 = encode_base64(&bytes),
					None => {
						eprintln!(
							"[aragent-android] blob {sha256} missing for session attachment; payload dropped on load"
						);
						attachment.data_base64.clear();
					},
				}
			}
		}
	}
}

fn is_sha256_hex(value: &str) -> bool {
	value.len() == 64
		&& value
			.bytes()
			.all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Attachment shape (`aragent_engine::Attachment`): a string `kind` of
/// `image`/`file` beside a string `mime` sibling. Both gates together
/// (shape + `attachments` parent) keep tool payloads that merely carry
/// a `data_base64` key out of the CAS.
fn is_attachment_shaped(map: &serde_json::Map<String, serde_json::Value>) -> bool {
	let kind_is_attachment =
		matches!(map.get("kind").and_then(serde_json::Value::as_str), Some("image" | "file"));
	kind_is_attachment && map.get("mime").is_some_and(serde_json::Value::is_string)
}

fn sha256_hex(bytes: &[u8]) -> String {
	let digest = Sha256::digest(bytes);
	let mut hex = String::with_capacity(64);
	for byte in digest {
		hex.push_str(&format!("{byte:02x}"));
	}
	hex
}

/// Standard-alphabet base64 with padding (inverse of
/// `aragent_engine::decode_base64`); the engine exposes no encoder.
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
	const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
	let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
	for chunk in bytes.chunks(3) {
		let mut acc = u32::from(chunk[0]) << 16;
		if chunk.len() > 1 {
			acc |= u32::from(chunk[1]) << 8;
		}
		if chunk.len() > 2 {
			acc |= u32::from(chunk[2]);
		}
		out.push(ALPHABET[(acc >> 18) as usize & 63] as char);
		out.push(ALPHABET[(acc >> 12) as usize & 63] as char);
		out.push(if chunk.len() > 1 {
			ALPHABET[(acc >> 6) as usize & 63] as char
		} else {
			'='
		});
		out.push(if chunk.len() > 2 {
			ALPHABET[acc as usize & 63] as char
		} else {
			'='
		});
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	fn temp_root(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("{name}-{}", unique_id("test")));
		fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	#[test]
	fn put_get_roundtrip_dedupes_and_rejects_bad_refs() {
		let dir = temp_root("aragent-blob");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let payload = vec![7u8; 2048];
		let sha = store.put(&payload).expect("put");
		assert_eq!(sha.len(), 64);
		assert!(store.exists(&sha));
		assert_eq!(store.get(&sha).expect("get"), payload);
		// Re-put of identical bytes returns the same ref without error.
		assert_eq!(store.put(&payload).expect("re-put"), sha);
		// Unknown-but-wellformed and traversal refs both miss cleanly.
		assert!(!store.exists(&"0".repeat(64)));
		assert!(store.get(&"0".repeat(64)).is_none());
		assert!(store.get("../../etc/passwd").is_none());
		assert!(store.get("blob:xyz").is_none());
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn base64_encode_roundtrips_through_engine_decoder() {
		for payload in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
			let encoded = encode_base64(payload);
			assert_eq!(decode_base64(&encoded).expect("decode"), payload, "payload {payload:?}");
		}
		let binary: Vec<u8> = (0u8..=255).collect();
		assert_eq!(decode_base64(&encode_base64(&binary)).expect("decode"), binary);
	}

	#[test]
	fn extract_replaces_only_large_payloads() {
		let dir = temp_root("aragent-blob-extract");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let large = encode_base64(&vec![42u8; 2048]);
		let small = encode_base64(b"tiny");
		let mut value = serde_json::json!({
			"kind": {"UserMessage": {"data": {"attachments": [
				{"kind": "image", "mime": "image/png", "data_base64": large},
				{"kind": "file", "mime": "text/plain", "data_base64": small},
			]}}}
		});
		store.extract_value(&mut value).expect("extract");
		let text = value.to_string();
		assert!(text.contains("blob:"), "large payload extracted: {text}");
		assert!(!text.contains(&encode_base64(&vec![42u8; 2048])), "inline payload gone");
		assert!(text.contains("tiny"), "small payload stays inline");
		// No temp litter left behind by put.
		let leftovers: Vec<_> = fs::read_dir(dir.join("blobs"))
			.expect("blobs dir")
			.flatten()
			.filter(|entry| entry.file_name().to_string_lossy().starts_with(".tmp-"))
			.collect();
		assert!(leftovers.is_empty(), "no temp blob files: {leftovers:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn extract_leaves_non_attachment_data_base64_inline() {
		let dir = temp_root("aragent-blob-nonattachment");
		let store = BlobStore::new(dir.join("blobs")).expect("blob store");
		let large = encode_base64(&vec![42u8; 2048]);
		// Tool-call arguments / result details carrying a `data_base64`
		// key (even nested, even attachment-shaped siblings) are caller
		// payload: resolve never rewrites them, so extraction must not
		// either — otherwise the marker silently corrupts the value.
		let mut value = serde_json::json!({
			"kind": {"AssistantMessage": {"data": {"tool_calls": [
				{"id": "c1", "name": "inspect", "arguments": {"data_base64": large, "kind": "image", "mime": "image/png"}},
			]}}},
			"details": {"data_base64": large},
		});
		let before = value.clone();
		store.extract_value(&mut value).expect("extract");
		assert_eq!(value, before, "non-attachment payloads roundtrip untouched");
		assert!(!value.to_string().contains(BLOB_MARKER_PREFIX), "no marker minted");
		let _ = fs::remove_dir_all(&dir);
	}
}
