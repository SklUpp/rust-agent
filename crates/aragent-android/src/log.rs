//! Rust-side diagnostics sink (`server-rs` stream) and log hygiene.
//!
//! Unconditional (not behind the android-only `jni` module) so host
//! builds compile: `store::blob` logs through here on every target.
//!
//! The `tracing` subscriber mirrors engine events into
//! `<filesDir>/logs/current/server-rs.jsonl` in the shared NDJSON shape
//! used by the Kotlin processes (`ui`, `server-kt`, `router-svc`):
//!
//! `{"ts":epoch_ms,"mono":elapsed_ms,"boot":"4hex","lvl":"D|I|W|E|F",`
//! `"proc":"server-rs","mod":"...","sid":"","tid":"","cid":"","ev":"...",`
//! `"msg":"...","kv":{...}}`
//!
//! Every string value is passed through [`redact`] before it reaches the
//! file or logcat. The background writer rotates at 2 MiB, gzips an
//! archive into `logs/archive/server-rs.<N>.jsonl.gz` (keeping the 4
//! newest), prunes the oldest `.gz` archives when `logs/` exceeds
//! 20 MiB, and keeps at most 20 crash dumps.

use std::{
	fmt::Write as _,
	fs::{self, File, OpenOptions},
	io::{self, Write as _},
	path::{Path, PathBuf},
	sync::{
		Arc, LazyLock, Mutex, OnceLock,
		atomic::{AtomicBool, AtomicU64, Ordering},
		mpsc::{self, Receiver, SyncSender, TrySendError},
	},
	time::{Instant, SystemTime, UNIX_EPOCH},
};

use flate2::{Compression, write::GzEncoder};
use tracing::{
	Event, Metadata, Subscriber,
	field::{Field, Visit},
	span,
};

const PROC: &str = "server-rs";
const LOGCAT_TAG: &str = "aragent";
const CHANNEL_CAP: usize = 512;
const CAP_BYTES: u64 = 2 * 1024 * 1024;
const ARCHIVE_KEEP: usize = 4;
const LOGS_QUOTA_BYTES: u64 = 20 * 1024 * 1024;
const CRASHES_KEEP: usize = 20;

/// `filesDir` captured at bridge init (first call wins); `None` before
/// init means panic dumps are skipped and the writer has nothing to
/// write to.
static FILES_DIR: OnceLock<PathBuf> = OnceLock::new();
static START: LazyLock<Instant> = LazyLock::new(Instant::now);
static VERBOSE: AtomicBool = AtomicBool::new(false);
static BOOT: LazyLock<String> = LazyLock::new(|| {
	// Same bucket as Kotlin DiagLog: ((epoch_ms - elapsed_ms) / 1000) & 0xffff,
	// so merged timelines correlate boot segments across processes.
	let boot_sec = now_ms().saturating_sub(boottime_ms()) / 1000;
	format!("{:04x}", boot_sec & 0xffff)
});

/// Log message hygiene: logcat/stderr lines are single-line, so every
/// control character (NUL, CR/LF from a multi-line panic payload, tab,
/// DEL/C1) collapses to a space before the text reaches `CString` or
/// stderr — a forged newline in a panic detail can never spoof extra
/// log lines. Printable characters (including non-ASCII) pass through.
pub(crate) fn sanitize_log_message(message: &str) -> String {
	message
		.chars()
		.map(|c| if c.is_control() { ' ' } else { c })
		.collect()
}

/// Installs the `server-rs` tracing subscriber and remembers `filesDir`
/// (idempotent: first call wins). The writer thread starts lazily on the
/// first event, so init does no disk I/O.
pub(crate) fn init(files_dir: PathBuf) {
	let _ = FILES_DIR.set(files_dir);
	let _ = tracing::subscriber::set_global_default(LogSubscriber);
}

/// Log one error line: Android logcat (`__android_log_write`, tag
/// `aragent`, `ANDROID_LOG_ERROR`) on Android, stderr elsewhere. Mirrors
/// the `emit_platform` shim in `aragent-jni`'s logcat module.
pub(crate) fn log_error(message: &str) {
	let sanitized = sanitize_log_message(message);
	let files_dir = FILES_DIR.get().map(PathBuf::as_path);
	emit_logcat(6, &redact(&sanitized, files_dir));
}

#[cfg(target_os = "android")]
fn emit_logcat(priority: i32, message: &str) {
	use std::ffi::{CString, c_char, c_int};

	#[link(name = "log")]
	unsafe extern "C" {
		// SAFETY: `__android_log_write` is part of Android NDK `liblog`
		// (API >= 3) and takes valid NUL-terminated C strings.
		fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
	}

	let safe_text = sanitize_log_message(message);
	let Ok(tag) = CString::new(LOGCAT_TAG) else {
		return;
	};
	let Ok(text) = CString::new(safe_text) else {
		return;
	};
	// SAFETY: `tag` and `text` are valid NUL-terminated `CString`s alive
	// across the synchronous `__android_log_write` call.
	unsafe {
		let _ = __android_log_write(priority, tag.as_ptr(), text.as_ptr());
	}
}

#[cfg(not(target_os = "android"))]
fn emit_logcat(priority: i32, message: &str) {
	if priority >= 6 {
		eprintln!("[aragent-android] {message}");
	} else if priority == 5 {
		eprintln!("[aragent-android] WARN {message}");
	}
}

fn now_ms() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
		.unwrap_or(0)
}

fn boottime_ms() -> u64 {
	let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
	// SAFETY: `ts` is a valid writable timespec. CLOCK_BOOTTIME includes
	// suspend time, matching Android `elapsedRealtime` (Kotlin `mono`).
	if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } == 0 {
		let sec = u64::try_from(ts.tv_sec).unwrap_or(0);
		let nsec = u64::try_from(ts.tv_nsec).unwrap_or(0);
		return sec.saturating_mul(1000).saturating_add(nsec / 1_000_000);
	}
	u64::try_from(START.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn elapsed_ms() -> u64 {
	boottime_ms()
}

/// Enables DEBUG-tier records from this crate's targets (default off:
/// disk gets INFO+ unless verbose). Wired from JNI when the Kotlin
/// diagnostics verbose window is active.
#[allow(dead_code)]
pub(crate) fn set_verbose(on: bool) {
	VERBOSE.store(on, Ordering::Relaxed);
}

fn boot_id() -> &'static str {
	BOOT.as_str()
}

/// Synchronous panic dump writer called from the JNI panic hook: writes
/// `<filesDir>/logs/crashes/crash-<ts>-server-rs.json` with timestamp,
/// boot id, redacted location/payload/backtrace, then prunes crashes to
/// the newest 20. Best-effort: every failure is ignored.
pub(crate) fn write_panic_dump(info: &std::panic::PanicHookInfo<'_>) {
	let Some(files_dir) = FILES_DIR.get() else {
		return;
	};
	let ts = now_ms();
	let location = info
		.location()
		.map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
		.unwrap_or_default();
	let payload = info
		.payload()
		.downcast_ref::<&str>()
		.map(|text| (*text).to_string())
		.or_else(|| info.payload().downcast_ref::<String>().cloned())
		.unwrap_or_else(|| "unknown panic payload".to_string());
	let backtrace = std::backtrace::Backtrace::force_capture().to_string();
	let crashes_dir = files_dir.join("logs").join("crashes");
	if fs::create_dir_all(&crashes_dir).is_err() {
		return;
	}
	let files_dir = files_dir.as_path();
	let record = serde_json::json!({
		"ts": ts,
		"boot": boot_id(),
		"proc": PROC,
		"location": redact(&location, Some(files_dir)),
		"payload": redact(&payload, Some(files_dir)),
		"backtrace": redact(&backtrace, Some(files_dir)),
	});
	let Ok(text) = serde_json::to_string(&record) else {
		return;
	};
	let path = crashes_dir.join(format!("crash-{ts}-{PROC}.json"));
	if fs::write(&path, text).is_ok() {
		prune_crashes(&crashes_dir, CRASHES_KEEP);
	}
}

// ──────────────────────────────────────────────────────────────────────
// Redaction
// ──────────────────────────────────────────────────────────────────────

/// Case-insensitive key list shared with the Kotlin `LogRedactor`.
const SENSITIVE_KEYS: &[&str] = &[
	"http.extraheader",
	"managementsecret",
	"authorization",
	"x-api-key",
	"api_key",
	"api-key",
	"management_secret",
	"apikey",
	"access_token",
	"refresh_token",
	"id_token",
	"password",
	"passwd",
	"secret",
	"bearer",
	"token",
];

/// Redacts secrets from `text`: sensitive `key=value` / `key: value`
/// pairs (case-insensitive keys), standalone `Bearer <token>`,
/// `sk-…` / `ghp_…` / `gho_…` token shapes, and the absolute
/// `filesDir` path (replaced with `<app>`). Pure and JVM/host testable.
pub(crate) fn redact(text: &str, files_dir: Option<&Path>) -> String {
	let keyed = redact_key_values(text);
	let bearer = redact_standalone_bearer(&keyed);
	let tokens = redact_token_shapes(&bearer);
	match files_dir {
		Some(dir) if !dir.as_os_str().is_empty() => {
			let dir_text = dir.to_string_lossy().trim_end_matches('/').to_string();
			if dir_text.is_empty() {
				tokens
			} else {
				tokens.replace(&dir_text, "<app>")
			}
		},
		_ => tokens,
	}
}

fn is_sensitive_key(name: &str) -> bool {
	// Mirror of Kotlin LogRedactor.isSensitiveKey: strip `_`/`-`/`.`,
	// then exact-set membership or credential suffixes.
	let normalized: String = name
		.to_ascii_lowercase()
		.chars()
		.filter(|c| *c != '_' && *c != '-' && *c != '.')
		.collect();
	!normalized.is_empty()
		&& ([
			"authorization",
			"xapikey",
			"httpextraheader",
			"apikey",
			"managementsecret",
			"password",
			"passwd",
		]
		.contains(&normalized.as_str())
			|| normalized.ends_with("apikey")
			|| normalized.ends_with("secret")
			|| normalized.ends_with("token")
			|| normalized.ends_with("password")
			|| normalized.ends_with("passwd"))
}

fn is_word_boundary_before(text: &str, index: usize) -> bool {
	if index == 0 {
		return true;
	}
	let Some(previous) = text[..index].chars().next_back() else {
		return true;
	};
	!(previous.is_ascii_alphanumeric() || previous == '_')
}

fn is_value_delimiter(byte: u8) -> bool {
	matches!(byte, b',' | b';' | b'&' | b'"' | b'\'' | b'}' | b']' | b')')
}

fn consume_quoted(text: &str, start: usize, quote: u8) -> usize {
	let bytes = text.as_bytes();
	let mut index = start + 1;
	while index < text.len() {
		if bytes[index] == b'\\' && index + 1 < text.len() {
			index += 2;
			continue;
		}
		if bytes[index] == quote {
			return index + 1;
		}
		index += 1;
	}
	text.len()
}

fn consume_plain(text: &str, start: usize) -> usize {
	let bytes = text.as_bytes();
	let mut index = start;
	while index < text.len() {
		let byte = bytes[index];
		if byte.is_ascii_whitespace() || byte == b'\r' || byte == b'\n' || is_value_delimiter(byte) {
			break;
		}
		index += 1;
	}
	index
}

fn consume_to_line_end(text: &str, start: usize) -> usize {
	let bytes = text.as_bytes();
	let mut index = start;
	while index < text.len() {
		let byte = bytes[index];
		if byte == b'\n' || byte == b'\r' || byte == b'"' || byte == b'\'' {
			break;
		}
		index += 1;
	}
	index
}

fn consume_secret_value(text: &str, start: usize, header_key: bool) -> usize {
	if start >= text.len() {
		return start;
	}
	let bytes = text.as_bytes();
	let first = bytes[start];
	if first == b'"' || first == b'\'' {
		return consume_quoted(text, start, first);
	}
	if header_key {
		return consume_to_line_end(text, start);
	}
	let word_end = consume_plain(text, start);
	let word = &text[start..word_end];
	if matches!(word.to_ascii_lowercase().as_str(), "bearer" | "basic" | "token" | "digest")
		&& word_end < text.len()
		&& bytes[word_end].is_ascii_whitespace()
	{
		let mut next = word_end;
		while next < text.len()
			&& bytes[next] != b'\r'
			&& bytes[next] != b'\n'
			&& bytes[next].is_ascii_whitespace()
		{
			next += 1;
		}
		let token_end = consume_plain(text, next);
		if token_end > next {
			return token_end;
		}
	}
	word_end.max(start)
}

fn match_sensitive_key(text: &str, start: usize) -> Option<(usize, usize)> {
	let bytes = text.as_bytes();
	for key in SENSITIVE_KEYS {
		let key_len = key.len();
		if start + key_len > text.len() {
			continue;
		}
		if !bytes[start..start + key_len].eq_ignore_ascii_case(key.as_bytes()) {
			continue;
		}
		let mut sep = start + key_len;
		while sep < text.len() && (bytes[sep] == b' ' || bytes[sep] == b'\t') {
			sep += 1;
		}
		if sep >= text.len() || (bytes[sep] != b':' && bytes[sep] != b'=') {
			continue;
		}
		sep += 1;
		while sep < text.len() && (bytes[sep] == b' ' || bytes[sep] == b'\t') {
			sep += 1;
		}
		let header_key =
			key.eq_ignore_ascii_case("authorization") || key.eq_ignore_ascii_case("http.extraheader");
		let value_end = consume_secret_value(text, sep, header_key);
		return Some((sep, value_end));
	}
	None
}

fn match_json_sensitive_value(text: &str, start: usize) -> Option<(usize, usize)> {
	let key_end = consume_quoted(text, start, b'"');
	if key_end < start + 2 || key_end > text.len() {
		return None;
	}
	let key = &text[start + 1..key_end - 1];
	if key.contains('\\') || !is_sensitive_key(key) {
		return None;
	}
	let bytes = text.as_bytes();
	let mut sep = key_end;
	while sep < text.len() && (bytes[sep] == b' ' || bytes[sep] == b'\t') {
		sep += 1;
	}
	if sep >= text.len() || bytes[sep] != b':' {
		return None;
	}
	sep += 1;
	while sep < text.len() && (bytes[sep] == b' ' || bytes[sep] == b'\t') {
		sep += 1;
	}
	if sep >= text.len() || bytes[sep] != b'"' {
		return None;
	}
	let value_end = consume_quoted(text, sep, b'"');
	if value_end > text.len() || value_end < sep + 2 {
		return None;
	}
	Some((sep + 1, value_end - 1))
}

fn redact_key_values(text: &str) -> String {
	let bytes_all = text.as_bytes();
	let mut out = String::with_capacity(text.len());
	let mut index = 0usize;
	let mut copied = 0usize;
	while index < text.len() {
		if bytes_all[index] == b'"'
			&& let Some((value_start, value_end)) = match_json_sensitive_value(text, index)
		{
			out.push_str(&text[copied..value_start]);
			out.push_str("<redacted>");
			index = value_end;
			copied = value_end;
			continue;
		}
		if is_word_boundary_before(text, index)
			&& let Some((value_start, value_end)) = match_sensitive_key(text, index)
		{
			out.push_str(&text[copied..value_start]);
			out.push_str("<redacted>");
			index = value_end;
			copied = value_end;
			continue;
		}
		let char_len = text[index..]
			.chars()
			.next()
			.map(char::len_utf8)
			.unwrap_or(1);
		index += char_len;
	}
	out.push_str(&text[copied..]);
	out
}

fn redact_standalone_bearer(text: &str) -> String {
	let bytes = text.as_bytes();
	let mut out = String::with_capacity(text.len());
	let mut index = 0usize;
	let mut copied = 0usize;
	while index < text.len() {
		if is_word_boundary_before(text, index)
			&& index + 6 <= text.len()
			&& bytes[index..index + 6].eq_ignore_ascii_case(b"bearer")
		{
			let after = index + 6;
			let boundary_after =
				after == text.len() || (!bytes[after].is_ascii_alphanumeric() && bytes[after] != b'_');
			if boundary_after && after < text.len() && (bytes[after] == b' ' || bytes[after] == b'\t')
			{
				let mut token_start = after;
				while token_start < text.len()
					&& (bytes[token_start] == b' ' || bytes[token_start] == b'\t')
				{
					token_start += 1;
				}
				let token_end = consume_plain(text, token_start);
				if token_end > token_start && !text[token_start..].starts_with("<redacted>") {
					out.push_str(&text[copied..token_start]);
					out.push_str("<redacted>");
					index = token_end;
					copied = token_end;
					continue;
				}
				if token_end > token_start {
					index = token_end;
					continue;
				}
			}
		}
		let char_len = text[index..]
			.chars()
			.next()
			.map(char::len_utf8)
			.unwrap_or(1);
		index += char_len;
	}
	out.push_str(&text[copied..]);
	out
}

fn redact_token_shapes(text: &str) -> String {
	// Mirror Kotlin LogRedactor shapes: `sk-` body [A-Za-z0-9._-]{8,},
	// `ghp_`/`gho_` body [A-Za-z0-9]{8,}; prefix kept, body replaced.
	let bytes = text.as_bytes();
	let mut out = String::with_capacity(text.len());
	let mut index = 0usize;
	let mut copied = 0usize;
	while index < text.len() {
		let prefix: Option<(usize, bool)> = if text[index..].starts_with("sk-") {
			Some((3usize, true))
		} else if text[index..].starts_with("ghp_") || text[index..].starts_with("gho_") {
			Some((4usize, false))
		} else {
			None
		};
		if let Some((prefix_len, allow_punct)) = prefix
			&& is_word_boundary_before(text, index)
		{
			let mut end = index + prefix_len;
			while end < text.len()
				&& (bytes[end].is_ascii_alphanumeric()
					|| (allow_punct && (bytes[end] == b'_' || bytes[end] == b'-' || bytes[end] == b'.')))
			{
				end += 1;
			}
			if end.saturating_sub(index + prefix_len) >= 8 {
				out.push_str(&text[copied..index + prefix_len]);
				out.push_str("<redacted>");
				index = end;
				copied = end;
				continue;
			}
		}
		let char_len = text[index..]
			.chars()
			.next()
			.map(char::len_utf8)
			.unwrap_or(1);
		index += char_len;
	}
	out.push_str(&text[copied..]);
	out
}

// ──────────────────────────────────────────────────────────────────────
// NDJSON formatting + subscriber
// ──────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum FieldValue {
	Str(String),
	Bool(bool),
	I64(i64),
	U64(u64),
	F64(f64),
}

impl FieldValue {
	fn as_plain_string(&self) -> String {
		match self {
			Self::Str(text) => text.clone(),
			Self::Bool(value) => value.to_string(),
			Self::I64(value) => value.to_string(),
			Self::U64(value) => value.to_string(),
			Self::F64(value) => value.to_string(),
		}
	}

	fn redacted(&self, files_dir: Option<&Path>, sensitive_key: bool) -> Self {
		if sensitive_key {
			return Self::Str("<redacted>".to_string());
		}
		match self {
			Self::Str(text) => Self::Str(redact(text, files_dir)),
			Self::Bool(value) => Self::Bool(*value),
			Self::I64(value) => Self::I64(*value),
			Self::U64(value) => Self::U64(*value),
			Self::F64(value) => Self::F64(*value),
		}
	}
}

#[derive(Default)]
struct FieldCollector {
	fields: Vec<(String, FieldValue)>,
}

impl Visit for FieldCollector {
	fn record_f64(&mut self, field: &Field, value: f64) {
		self
			.fields
			.push((field.name().to_string(), FieldValue::F64(value)));
	}

	fn record_i64(&mut self, field: &Field, value: i64) {
		self
			.fields
			.push((field.name().to_string(), FieldValue::I64(value)));
	}

	fn record_u64(&mut self, field: &Field, value: u64) {
		self
			.fields
			.push((field.name().to_string(), FieldValue::U64(value)));
	}

	fn record_bool(&mut self, field: &Field, value: bool) {
		self
			.fields
			.push((field.name().to_string(), FieldValue::Bool(value)));
	}

	fn record_str(&mut self, field: &Field, value: &str) {
		self
			.fields
			.push((field.name().to_string(), FieldValue::Str(value.to_string())));
	}

	fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
		self
			.fields
			.push((field.name().to_string(), FieldValue::Str(format!("{value:?}"))));
	}
}

struct NdjsonEvent<'a> {
	ts:       u64,
	mono:     u64,
	boot:     &'a str,
	lvl:      &'a str,
	proc:     &'a str,
	mod_name: &'a str,
	sid:      &'a str,
	tid:      &'a str,
	cid:      &'a str,
	ev:       &'a str,
	msg:      &'a str,
	kv:       &'a [(String, FieldValue)],
}

fn push_json_string(out: &mut String, value: &str) {
	out.push('"');
	for character in value.chars() {
		match character {
			'"' => out.push_str("\\\""),
			'\\' => out.push_str("\\\\"),
			'\n' => out.push_str("\\n"),
			'\r' => out.push_str("\\r"),
			'\t' => out.push_str("\\t"),
			control if (control as u32) < 0x20 => {
				let _ = write!(out, "\\u{:04x}", control as u32);
			},
			other => out.push(other),
		}
	}
	out.push('"');
}

fn push_json_value(out: &mut String, value: &FieldValue) {
	match value {
		FieldValue::Str(text) => push_json_string(out, text),
		FieldValue::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
		FieldValue::I64(value) => {
			let _ = write!(out, "{value}");
		},
		FieldValue::U64(value) => {
			let _ = write!(out, "{value}");
		},
		FieldValue::F64(value) => {
			if value.is_finite() {
				let _ = write!(out, "{value}");
			} else {
				push_json_string(out, &value.to_string());
			}
		},
	}
}

fn format_event_line(event: &NdjsonEvent<'_>) -> String {
	let mut out = String::with_capacity(256);
	out.push_str("{\"ts\":");
	let _ = write!(out, "{}", event.ts);
	out.push_str(",\"mono\":");
	let _ = write!(out, "{}", event.mono);
	out.push_str(",\"boot\":");
	push_json_string(&mut out, event.boot);
	out.push_str(",\"lvl\":");
	push_json_string(&mut out, event.lvl);
	out.push_str(",\"proc\":");
	push_json_string(&mut out, event.proc);
	out.push_str(",\"mod\":");
	push_json_string(&mut out, event.mod_name);
	out.push_str(",\"sid\":");
	push_json_string(&mut out, event.sid);
	out.push_str(",\"tid\":");
	push_json_string(&mut out, event.tid);
	out.push_str(",\"cid\":");
	push_json_string(&mut out, event.cid);
	out.push_str(",\"ev\":");
	push_json_string(&mut out, event.ev);
	out.push_str(",\"msg\":");
	push_json_string(&mut out, event.msg);
	out.push_str(",\"kv\":{");
	for (index, (key, value)) in event.kv.iter().enumerate() {
		if index > 0 {
			out.push(',');
		}
		push_json_string(&mut out, key);
		out.push(':');
		push_json_value(&mut out, value);
	}
	out.push_str("}}");
	out
}

fn level_char(level: &tracing::Level) -> &'static str {
	match level.as_str() {
		"ERROR" => "E",
		"WARN" => "W",
		"INFO" => "I",
		_ => "D",
	}
}

#[derive(Clone, Copy, Default)]
struct LogSubscriber;

impl LogSubscriber {
	fn record_event(&self, event: &Event<'_>) {
		let metadata = event.metadata();
		let mut collector = FieldCollector::default();
		event.record(&mut collector);
		let files_dir = FILES_DIR.get().map(PathBuf::as_path);
		let lvl = level_char(metadata.level());

		let mut mod_name = metadata.target().to_string();
		let mut sid = String::new();
		let mut tid = String::new();
		let mut cid = String::new();
		let mut ev = String::new();
		let mut msg = String::new();
		let mut kv: Vec<(String, FieldValue)> = Vec::new();
		for (name, value) in collector.fields {
			match name.as_str() {
				"mod" => mod_name = value.as_plain_string(),
				"sid" => sid = value.as_plain_string(),
				"tid" => tid = value.as_plain_string(),
				"cid" => cid = value.as_plain_string(),
				"ev" => ev = value.as_plain_string(),
				"message" => msg = value.as_plain_string(),
				other => {
					kv.push((other.to_string(), value.redacted(files_dir, is_sensitive_key(other))))
				},
			}
		}
		let mod_name = redact(&mod_name, files_dir);
		let sid = redact(&sid, files_dir);
		let tid = redact(&tid, files_dir);
		let cid = redact(&cid, files_dir);
		let ev = redact(&ev, files_dir);
		let msg = redact(&msg, files_dir);
		let line = format_event_line(&NdjsonEvent {
			ts: now_ms(),
			mono: elapsed_ms(),
			boot: boot_id(),
			lvl,
			proc: PROC,
			mod_name: &mod_name,
			sid: &sid,
			tid: &tid,
			cid: &cid,
			ev: &ev,
			msg: &msg,
			kv: &kv,
		});
		log_sink().try_push(line);
		if lvl == "W" || lvl == "E" {
			let priority = if lvl == "E" { 6 } else { 5 };
			let mirror = format!("{mod_name} {ev} {msg}");
			emit_logcat(priority, &sanitize_log_message(&redact(&mirror, files_dir)));
		}
	}
}

impl Subscriber for LogSubscriber {
	fn enabled(&self, metadata: &Metadata<'_>) -> bool {
		if !metadata.is_event() {
			return false;
		}
		let target = metadata.target();
		if !target.starts_with("aragent_engine") && !target.starts_with("aragent_android") {
			return false;
		}
		*metadata.level() <= tracing::Level::INFO || VERBOSE.load(Ordering::Relaxed)
	}

	fn new_span(&self, _span: &span::Attributes<'_>) -> span::Id {
		span::Id::from_u64(1)
	}

	fn record(&self, _span: &span::Id, _values: &span::Record<'_>) {}

	fn record_follows_from(&self, _span: &span::Id, _follows: &span::Id) {}

	fn event(&self, event: &Event<'_>) {
		self.record_event(event);
	}

	fn enter(&self, _span: &span::Id) {}

	fn exit(&self, _span: &span::Id) {}
}

// ──────────────────────────────────────────────────────────────────────
// Bounded channel + background writer
// ──────────────────────────────────────────────────────────────────────

struct LogSink {
	tx:      Mutex<SyncSender<String>>,
	dropped: Arc<AtomicU64>,
}

impl LogSink {
	fn try_push(&self, line: String) {
		let tx = self
			.tx
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		let _ = try_send_line(&tx, &self.dropped, line);
	}
}

fn try_send_line(tx: &SyncSender<String>, dropped: &AtomicU64, line: String) -> bool {
	match tx.try_send(line) {
		Ok(()) => true,
		Err(TrySendError::Full(_)) => {
			dropped.fetch_add(1, Ordering::Relaxed);
			false
		},
		Err(TrySendError::Disconnected(_)) => {
			dropped.fetch_add(1, Ordering::Relaxed);
			false
		},
	}
}

fn log_sink() -> &'static LogSink {
	static SINK: OnceLock<LogSink> = OnceLock::new();
	SINK.get_or_init(|| {
		let (tx, rx) = mpsc::sync_channel::<String>(CHANNEL_CAP);
		let files_dir = FILES_DIR.get().cloned();
		let dropped = Arc::new(AtomicU64::new(0));
		let counter = Arc::clone(&dropped);
		let spawned = std::thread::Builder::new()
			.name("aragent-log-rs".to_string())
			.spawn(move || writer_loop(rx, files_dir, WriterConfig::default(), counter));
		if spawned.is_err() {
			dropped.fetch_add(1, Ordering::Relaxed);
			log_error("aragent log writer spawn failed");
		}
		LogSink { tx: Mutex::new(tx), dropped }
	})
}

/// Total lines dropped by the Rust sink (queue full, disconnected, or
/// writer unavailable); exported for future JNI/meta surfacing.
pub(crate) fn dropped_count() -> u64 {
	log_sink().dropped.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy)]
struct WriterConfig {
	cap_bytes:        u64,
	archive_keep:     usize,
	logs_quota_bytes: u64,
	crashes_keep:     usize,
}

impl Default for WriterConfig {
	fn default() -> Self {
		Self {
			cap_bytes:        CAP_BYTES,
			archive_keep:     ARCHIVE_KEEP,
			logs_quota_bytes: LOGS_QUOTA_BYTES,
			crashes_keep:     CRASHES_KEEP,
		}
	}
}

fn writer_loop(
	rx: Receiver<String>,
	files_dir: Option<PathBuf>,
	config: WriterConfig,
	dropped: Arc<AtomicU64>,
) {
	let Some(files_dir) = files_dir else {
		while rx.recv().is_ok() {
			dropped.fetch_add(1, Ordering::Relaxed);
		}
		return;
	};
	let logs_dir = files_dir.join("logs");
	let mut writer = match LogWriter::open(&logs_dir, config) {
		Ok(writer) => writer,
		Err(error) => {
			log_error(&format!("aragent log writer open failed: {error}"));
			while rx.recv().is_ok() {
				dropped.fetch_add(1, Ordering::Relaxed);
			}
			return;
		},
	};
	while let Ok(line) = rx.recv() {
		let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
			writer.write_line(&line);
		}));
	}
	if let Some(mut file) = writer.file.take() {
		let _ = file.flush();
	}
}

struct LogWriter {
	logs_dir:     PathBuf,
	current_path: PathBuf,
	archive_dir:  PathBuf,
	config:       WriterConfig,
	file:         Option<File>,
	len:          u64,
}

impl LogWriter {
	fn open(logs_dir: &Path, config: WriterConfig) -> io::Result<Self> {
		let current_dir = logs_dir.join("current");
		let archive_dir = logs_dir.join("archive");
		let crashes_dir = logs_dir.join("crashes");
		fs::create_dir_all(&current_dir)?;
		let _ = fs::create_dir_all(&archive_dir);
		let _ = fs::create_dir_all(&crashes_dir);
		prune_archive(&archive_dir, PROC, config.archive_keep);
		prune_crashes(&crashes_dir, config.crashes_keep);
		prune_logs_quota(
			logs_dir,
			&archive_dir,
			config.logs_quota_bytes.saturating_sub(config.cap_bytes),
		);
		let current_path = current_dir.join(format!("{PROC}.jsonl"));
		let file = OpenOptions::new()
			.create(true)
			.append(true)
			.open(&current_path)?;
		let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
		Ok(Self {
			logs_dir: logs_dir.to_path_buf(),
			current_path,
			archive_dir,
			config,
			file: Some(file),
			len,
		})
	}

	fn write_line(&mut self, line: &str) {
		// External clear (clearLogs) may have unlinked the
		// open current file; reopen append instead of writing to a
		// deleted inode.
		if self.file.is_some() && !self.current_path.exists() {
			self.file = None;
			self.len = 0;
			if let Ok(file) = OpenOptions::new()
				.create(true)
				.write(true)
				.append(true)
				.open(&self.current_path)
			{
				self.file = Some(file);
			}
		}
		let bytes = line.len() as u64 + 1;
		if self.len > 0 && self.len.saturating_add(bytes) > self.config.cap_bytes {
			self.rotate();
		}
		let Some(file) = self.file.as_mut() else {
			return;
		};
		if file
			.write_all(line.as_bytes())
			.and_then(|_| file.write_all(b"\n"))
			.and_then(|_| file.flush())
			.is_ok()
		{
			self.len = self.len.saturating_add(bytes);
		} else {
			self.file = None;
		}
	}

	fn rotate(&mut self) {
		if let Some(mut file) = self.file.take() {
			let _ = file.flush();
		}
		let next = next_archive_seq(&self.archive_dir, PROC);
		let raw_path = self.archive_dir.join(format!("{PROC}.{next}.jsonl.raw"));
		let gz_path = self.archive_dir.join(format!("{PROC}.{next}.jsonl.gz"));
		// Never lose the rotated segment: if the rename to raw fails, the
		// live file stays current (append-reopen below); if gzip fails, the
		// raw bytes are renamed back (or left in the archive on double
		// failure — visible to prune, never silently deleted).
		let renamed = fs::rename(&self.current_path, &raw_path).is_ok();
		let mut restored = !renamed;
		if renamed {
			if gzip_file(&raw_path, &gz_path).is_err() {
				let _ = fs::rename(&gz_path, &raw_path);
				restored = fs::rename(&raw_path, &self.current_path).is_ok();
			} else {
				let _ = fs::remove_file(&raw_path);
			}
		}
		if restored {
			self.len = fs::metadata(&self.current_path)
				.map(|m| m.len())
				.unwrap_or(0);
		}
		let open_result = if restored {
			OpenOptions::new()
				.create(true)
				.write(true)
				.append(true)
				.open(&self.current_path)
		} else {
			OpenOptions::new()
				.create(true)
				.write(true)
				.truncate(true)
				.open(&self.current_path)
		};
		if let Ok(file) = open_result {
			self.file = Some(file);
			if !restored {
				self.len = 0;
			}
		} else {
			self.file = None;
			self.len = 0;
		}
		prune_archive(&self.archive_dir, PROC, self.config.archive_keep);
		prune_logs_quota(
			&self.logs_dir,
			&self.archive_dir,
			self
				.config
				.logs_quota_bytes
				.saturating_sub(self.config.cap_bytes),
		);
	}
}

fn gzip_file(raw: &Path, gz: &Path) -> io::Result<()> {
	// Atomic publish: write sibling .tmp, fsync-free finish, rename.
	let tmp = gz.with_extension("gz.tmp");
	let _ = fs::remove_file(&tmp);
	let result = (|| {
		let mut input = File::open(raw)?;
		let output = File::create(&tmp)?;
		let mut encoder = GzEncoder::new(output, Compression::default());
		io::copy(&mut input, &mut encoder)?;
		encoder.finish()?;
		Ok::<(), io::Error>(())
	})();
	match result {
		Ok(()) => {
			fs::rename(&tmp, gz)?;
			Ok(())
		},
		Err(error) => {
			let _ = fs::remove_file(&tmp);
			Err(error)
		},
	}
}

fn parse_stream_seq(name: &str, proc: &str) -> Option<u64> {
	let rest = name.strip_prefix(proc)?.strip_prefix('.')?;
	let digits = rest.split('.').next()?;
	digits.parse::<u64>().ok()
}

fn next_archive_seq(archive_dir: &Path, proc: &str) -> u64 {
	let Ok(entries) = fs::read_dir(archive_dir) else {
		return 1;
	};
	let mut max = 0u64;
	for entry in entries.flatten() {
		let Some(name) = entry.file_name().to_str().map(str::to_string) else {
			continue;
		};
		if !name.ends_with(".jsonl.gz") && !name.ends_with(".jsonl.raw") {
			continue;
		}
		if let Some(seq) = parse_stream_seq(&name, proc) {
			max = max.max(seq);
		}
	}
	max.saturating_add(1)
}

fn prune_archive(archive_dir: &Path, proc: &str, keep: usize) {
	let Ok(entries) = fs::read_dir(archive_dir) else {
		return;
	};
	let mut archives: Vec<(u64, PathBuf)> = Vec::new();
	for entry in entries.flatten() {
		let Some(name) = entry.file_name().to_str().map(str::to_string) else {
			continue;
		};
		if !name.ends_with(".jsonl.gz") {
			continue;
		}
		if let Some(seq) = parse_stream_seq(&name, proc) {
			archives.push((seq, entry.path()));
		}
	}
	archives.sort_by(|left, right| right.0.cmp(&left.0));
	for (_, path) in archives.into_iter().skip(keep) {
		let _ = fs::remove_file(path);
	}
}

fn dir_total_bytes(dir: &Path) -> u64 {
	let Ok(entries) = fs::read_dir(dir) else {
		return 0;
	};
	let mut total = 0u64;
	for entry in entries.flatten() {
		let Ok(file_type) = entry.file_type() else {
			continue;
		};
		if file_type.is_dir() {
			total = total.saturating_add(dir_total_bytes(&entry.path()));
		} else if file_type.is_file()
			&& let Ok(meta) = entry.metadata()
		{
			total = total.saturating_add(meta.len());
		}
	}
	total
}

fn prune_logs_quota(logs_dir: &Path, archive_dir: &Path, quota_bytes: u64) {
	let mut total = dir_total_bytes(logs_dir);
	if total <= quota_bytes {
		return;
	}
	let Ok(entries) = fs::read_dir(archive_dir) else {
		return;
	};
	let mut archives: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
	for entry in entries.flatten() {
		let Some(name) = entry.file_name().to_str().map(str::to_string) else {
			continue;
		};
		if !name.ends_with(".jsonl.gz") {
			continue;
		}
		let Ok(meta) = entry.metadata() else {
			continue;
		};
		let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
		archives.push((modified, meta.len(), entry.path()));
	}
	archives.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.2.cmp(&right.2)));
	for (_, size, path) in archives {
		if total <= quota_bytes {
			break;
		}
		if fs::remove_file(&path).is_ok() {
			total = total.saturating_sub(size);
		}
	}
}

fn prune_crashes(crashes_dir: &Path, keep: usize) {
	let Ok(entries) = fs::read_dir(crashes_dir) else {
		return;
	};
	let mut crashes: Vec<(SystemTime, String, PathBuf)> = Vec::new();
	for entry in entries.flatten() {
		let Ok(file_type) = entry.file_type() else {
			continue;
		};
		if !file_type.is_file() {
			continue;
		}
		let name = entry.file_name().to_string_lossy().into_owned();
		let modified = entry
			.metadata()
			.ok()
			.and_then(|meta| meta.modified().ok())
			.unwrap_or(SystemTime::UNIX_EPOCH);
		crashes.push((modified, name, entry.path()));
	}
	crashes.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
	let remove_count = crashes.len().saturating_sub(keep);
	for (_, _, path) in crashes.into_iter().take(remove_count) {
		let _ = fs::remove_file(path);
	}
}

#[cfg(test)]
mod tests {
	use std::{
		fs,
		io::Read as _,
		path::{Path, PathBuf},
		sync::atomic::{AtomicU64, Ordering},
		time::{SystemTime, UNIX_EPOCH},
	};

	use flate2::read::GzDecoder;

	use super::*;

	fn temp_dir(tag: &str) -> PathBuf {
		static COUNTER: AtomicU64 = AtomicU64::new(0);
		let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
		let nanos = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.map(|elapsed| elapsed.as_nanos())
			.unwrap_or(0);
		let dir = std::env::temp_dir()
			.join(format!("aragent-log-test-{tag}-{}-{unique}-{nanos}", std::process::id()));
		fs::create_dir_all(&dir).expect("create temp dir");
		dir
	}

	#[test]
	fn sanitize_replaces_control_chars_with_spaces() {
		assert_eq!(sanitize_log_message("a\nb\rc\u{0}d\te\u{7f}f"), "a b c d e f");
		assert_eq!(sanitize_log_message("plain text 123"), "plain text 123");
		assert_eq!(sanitize_log_message("café"), "café");
	}

	#[test]
	fn redact_masks_all_sensitive_key_families_case_insensitively() {
		let cases = [
			"Authorization: Bearer super-secret-value",
			"authorization=Bearer super-secret-value",
			"x-api-key: XSECRET123",
			"X-API-KEY=XSECRET123",
			"api_key=K_SECRET",
			"apiKey: K_SECRET",
			"managementSecret=MGMT_SECRET",
			"secret=TOP_SECRET",
			"token=TOKEN_SECRET",
			"password=PASS_SECRET",
			"http.extraHeader=Authorization: Bearer extra-secret",
			"Authorization: Basic dXNlcjpwYXNz",
		];
		for case in cases {
			let redacted = redact(case, None);
			assert!(redacted.contains("<redacted>"), "expected redaction in {redacted:?}");
			for secret in [
				"super-secret-value",
				"XSECRET123",
				"K_SECRET",
				"MGMT_SECRET",
				"TOP_SECRET",
				"TOKEN_SECRET",
				"PASS_SECRET",
				"extra-secret",
				"dXNlcjpwYXNz",
			] {
				assert!(!redacted.contains(secret), "secret {secret:?} leaked in {redacted:?}");
			}
		}
		let standalone = redact("call failed with Bearer abc.def-123 after retry", None);
		assert!(standalone.contains("<redacted>"), "{standalone:?}");
		assert!(!standalone.contains("abc.def-123"), "{standalone:?}");
		assert!(standalone.starts_with("call failed with Bearer "), "{standalone:?}");
	}

	#[test]
	fn redact_masks_token_shapes_and_files_dir() {
		let text = "keys sk-live_abcdef123 ghp_abcdef1234567890 gho_abcdef1234567890 end";
		let redacted = redact(text, None);
		assert!(!redacted.contains("sk-live_abcdef123"), "{redacted:?}");
		assert!(!redacted.contains("ghp_abcdef1234567890"), "{redacted:?}");
		assert!(!redacted.contains("gho_abcdef1234567890"), "{redacted:?}");
		assert_eq!(redacted.matches("<redacted>").count(), 3, "{redacted:?}");
		assert!(redacted.contains("sk-<redacted>"), "{redacted:?}");
		assert!(redacted.contains("ghp_<redacted>"), "{redacted:?}");
		let short = redact("sk-ab1 ghp_abc12", None);
		assert!(short.contains("sk-ab1"), "{short:?}");
		assert!(short.contains("ghp_abc12"), "{short:?}");
		let json = redact("{\"apiKey\":\"abc123\",\"other\":\"keep\"}", None);
		assert!(json.contains("\"apiKey\":\"<redacted>\""), "{json:?}");
		assert!(json.contains("\"other\":\"keep\""), "{json:?}");

		let files_dir = Path::new("/data/user/0/dev.aragent/files");
		let path_text = "read /data/user/0/dev.aragent/files/logs/current/ui.jsonl failed";
		let redacted_path = redact(path_text, Some(files_dir));
		assert_eq!(
			redacted_path, "read <app>/logs/current/ui.jsonl failed",
			"filesDir must be replaced with <app>"
		);
	}

	#[test]
	fn redact_keeps_safe_text_and_kv_sensitive_keys() {
		assert_eq!(
			redact("step=3 turn_id=t-1 tool=bash ok=true", None),
			"step=3 turn_id=t-1 tool=bash ok=true"
		);
		assert!(is_sensitive_key("apiKey"));
		assert!(is_sensitive_key("X-API-KEY"));
		assert!(is_sensitive_key("managementSecret"));
		assert!(is_sensitive_key("http.extraHeader"));
		assert!(!is_sensitive_key("turn_id"));
		let value = FieldValue::Str("plain-secret".to_string()).redacted(None, true);
		assert_eq!(value, FieldValue::Str("<redacted>".to_string()));
	}

	#[test]
	fn ndjson_format_and_escaping_are_valid_json() {
		let kv = vec![
			("step".to_string(), FieldValue::U64(2)),
			("ok".to_string(), FieldValue::Bool(true)),
			("ratio".to_string(), FieldValue::F64(0.5)),
			("note".to_string(), FieldValue::Str("line1\nline2\t\"quoted\"\\".to_string())),
		];
		let event = NdjsonEvent {
			ts:       1_700_000_000_123,
			mono:     42,
			boot:     "ab12",
			lvl:      "W",
			proc:     PROC,
			mod_name: "aragent_engine::engine",
			sid:      "s-1",
			tid:      "t-1",
			cid:      "c-1",
			ev:       "model.retry",
			msg:      "control \u{1} café",
			kv:       &kv,
		};
		let line = format_event_line(&event);
		assert!(
			line.starts_with(
				r#"{"ts":1700000000123,"mono":42,"boot":"ab12","lvl":"W","proc":"server-rs","mod":"aragent_engine::engine","sid":"s-1","tid":"t-1","cid":"c-1","ev":"model.retry","msg":"#,
			),
			"{line}"
		);
		assert!(
			line.contains(
				r#""kv":{"step":2,"ok":true,"ratio":0.5,"note":"line1\nline2\t\"quoted\"\\"}}"#
			),
			"{line}"
		);
		assert!(!line.contains('\n'), "line must be single-line: {line}");
		let parsed: serde_json::Value = serde_json::from_str(&line).expect("valid JSON line");
		assert_eq!(parsed["ts"].as_u64(), Some(1_700_000_000_123u64));
		assert_eq!(parsed["msg"].as_str(), Some("control \u{1} café"));
		assert_eq!(parsed["kv"]["step"].as_u64(), Some(2));
		assert_eq!(parsed["kv"]["ok"].as_bool(), Some(true));
		assert_eq!(parsed["kv"]["note"].as_str(), Some("line1\nline2\t\"quoted\"\\"));
	}

	#[test]
	fn drop_counter_increments_when_channel_is_full() {
		let (tx, _rx) = mpsc::sync_channel::<String>(2);
		let dropped = AtomicU64::new(0);
		assert!(try_send_line(&tx, &dropped, "one".to_string()));
		assert!(try_send_line(&tx, &dropped, "two".to_string()));
		assert!(!try_send_line(&tx, &dropped, "three".to_string()));
		assert_eq!(dropped.load(Ordering::Relaxed), 1);
	}

	fn run_writer(dir: &Path, config: WriterConfig, lines: &[String]) {
		let (tx, rx) = mpsc::sync_channel::<String>(64);
		let files_dir = dir.to_path_buf();
		let handle = std::thread::spawn(move || {
			writer_loop(rx, Some(files_dir), config, std::sync::Arc::new(AtomicU64::new(0)))
		});
		for line in lines {
			tx.send(line.clone()).expect("send line");
		}
		drop(tx);
		handle.join().expect("writer join");
	}

	#[test]
	fn rotation_keeps_four_newest_archives_and_reopens_current() {
		let dir = temp_dir("rotation");
		let config = WriterConfig {
			cap_bytes:        64,
			archive_keep:     4,
			logs_quota_bytes: 64 * 1024 * 1024,
			crashes_keep:     20,
		};
		let lines: Vec<String> = (1..=20)
			.map(|index| format!(r#"{{"n":{index},"pad":"xxxxxxxxxxxxxxxxxxxx"}}"#))
			.collect();
		run_writer(&dir, config, &lines);
		let archive_dir = dir.join("logs").join("archive");
		let mut seqs: Vec<u64> = fs::read_dir(&archive_dir)
			.expect("archive dir")
			.flatten()
			.filter_map(|entry| {
				let name = entry.file_name().to_str().map(str::to_string)?;
				parse_stream_seq(&name, PROC)
			})
			.collect();
		seqs.sort_unstable();
		assert_eq!(seqs.len(), 4, "keep 4 archives: {seqs:?}");
		assert_eq!(seqs, vec![16, 17, 18, 19], "newest 4 retained: {seqs:?}");
		let current = fs::read_to_string(dir.join("logs").join("current").join("server-rs.jsonl"))
			.expect("current file");
		assert!(current.contains(r#""n":20"#), "current holds last line: {current}");
		// Every archive is a readable gzip stream.
		for entry in fs::read_dir(&archive_dir).expect("archive dir").flatten() {
			let file = fs::File::open(entry.path()).expect("open gz");
			let mut decoder = GzDecoder::new(file);
			let mut text = String::new();
			decoder.read_to_string(&mut text).expect("gunzip archive");
			assert!(text.contains("\"n\":"), "archive content: {text}");
		}
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn rotation_rename_failure_keeps_live_segment() {
		let dir = temp_dir("rotation-rename-fail");
		let config = WriterConfig {
			cap_bytes:        64,
			archive_keep:     4,
			logs_quota_bytes: 64 * 1024 * 1024,
			crashes_keep:     20,
		};
		let mut writer = LogWriter::open(dir.join("logs").as_path(), config).expect("writer");
		writer.write_line(r#"{"n":1,"pad":"xxxxxxxxxxxxxxxxxxxx"}"#);
		// Sabotage the archive dir: rename(current -> archive/raw) must fail.
		let archive_dir = dir.join("logs").join("archive");
		fs::remove_dir_all(&archive_dir).expect("remove archive dir");
		fs::write(&archive_dir, b"not a dir").expect("archive path as file");
		// Next line crosses the cap and triggers rotate().
		writer.write_line(r#"{"n":2,"pad":"yyyyyyyyyyyyyyyyyyyy"}"#);
		assert!(writer.file.is_some(), "writer reopens current after failed rename");
		let current = fs::read_to_string(dir.join("logs").join("current").join("server-rs.jsonl"))
			.expect("current file survives");
		assert!(current.contains(r#""n":1"#), "pre-rotation line kept: {current}");
		assert!(current.contains(r#""n":2"#), "post-rotation line appended: {current}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn quota_prune_removes_oldest_gz_archives() {
		let dir = temp_dir("quota");
		let quota = 260u64;
		let config = WriterConfig {
			cap_bytes:        64,
			archive_keep:     4,
			logs_quota_bytes: quota,
			crashes_keep:     20,
		};
		let lines: Vec<String> = (1..=30)
			.map(|index| format!(r#"{{"n":{index},"pad":"yyyyyyyyyyyyyyyyyyyy"}}"#))
			.collect();
		run_writer(&dir, config, &lines);
		let total = dir_total_bytes(&dir.join("logs"));
		assert!(total <= quota, "logs quota exceeded: {total} > {quota}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn crash_prune_keeps_newest_n_files() {
		let dir = temp_dir("crashes");
		for index in 0..5u64 {
			fs::write(dir.join(format!("crash-{index}-server-rs.json")), "{}").expect("write crash");
		}
		prune_crashes(&dir, 3);
		let remaining = fs::read_dir(&dir).expect("crash dir").flatten().count();
		assert_eq!(remaining, 3, "keep newest 3 crash dumps");
		let _ = fs::remove_dir_all(&dir);
	}
}
