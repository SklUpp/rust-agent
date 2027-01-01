//! Shape-based secret redaction shared by hosts: router error details,
//! memory text injection, NDJSON logs, and session export rendering.
//! Hand-rolled byte scanners (no regex dependency): sensitive
//! `key=value` pairs (bare and JSON), standalone bearer tokens,
//! well-known token prefixes, JWTs, PEM private-key blocks, URL
//! userinfo passwords, and chat webhook URLs. Shape heuristics only —
//! hosts apply this on display/export paths; the working journal is
//! never rewritten at write time (KV/replay parity).

/// Replacement marker emitted for every redacted span.
pub const REDACTED: &str = "<redacted>";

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
	"private_key",
];

/// Whether `name` (a JSON field name or bare key) denotes a credential:
/// normalized (lowercased, `_`/`-`/`.` stripped) exact-set membership
/// or a credential suffix.
#[must_use]
pub fn is_sensitive_key(name: &str) -> bool {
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
			"privatekey",
			"bearer",
			"secretkey",
		]
		.contains(&normalized.as_str())
			|| normalized.ends_with("apikey")
			|| normalized.ends_with("secret")
			|| normalized.ends_with("secretkey")
			|| normalized.ends_with("token")
			|| normalized.ends_with("password")
			|| normalized.ends_with("passwd"))
}

/// Structural redaction for JSON-shaped payloads (session export):
/// values under sensitive keys collapse wholesale, other strings take
/// the shape scanner. The result stays valid JSON.
#[must_use]
pub fn redact_json_value(value: serde_json::Value) -> serde_json::Value {
	match value {
		serde_json::Value::String(text) => serde_json::Value::String(redact_secrets(&text)),
		serde_json::Value::Array(items) => {
			serde_json::Value::Array(items.into_iter().map(redact_json_value).collect())
		},
		serde_json::Value::Object(map) => serde_json::Value::Object(
			map.into_iter()
				.map(|(key, item)| {
					if is_sensitive_key(&key) {
						(key, serde_json::Value::String(REDACTED.to_string()))
					} else {
						(key, redact_json_value(item))
					}
				})
				.collect(),
		),
		other => other,
	}
}

/// Redact secrets from `text` in one unified pass order: sensitive
/// key/value pairs, standalone bearer tokens, PEM blocks, URL
/// userinfo passwords, webhook URLs, then well-known token shapes.
#[must_use]
pub fn redact_secrets(text: &str) -> String {
	let keyed = redact_key_values(text);
	let bearer = redact_standalone_bearer(&keyed);
	let pem = redact_pem_blocks(&bearer);
	let urls = redact_url_userinfo(&pem);
	let webhooks = redact_webhooks(&urls);
	redact_token_shapes(&webhooks)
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
			out.push_str(REDACTED);
			index = value_end;
			copied = value_end;
			continue;
		}
		if is_word_boundary_before(text, index)
			&& let Some((value_start, value_end)) = match_sensitive_key(text, index)
		{
			out.push_str(&text[copied..value_start]);
			out.push_str(REDACTED);
			index = value_end;
			copied = value_end;
			continue;
		}
		let char_len = text[index..].chars().next().map_or(1, char::len_utf8);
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
				if token_end > token_start && !text[token_start..].starts_with(REDACTED) {
					out.push_str(&text[copied..token_start]);
					out.push_str(REDACTED);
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
		let char_len = text[index..].chars().next().map_or(1, char::len_utf8);
		index += char_len;
	}
	out.push_str(&text[copied..]);
	out
}

fn redact_pem_blocks(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	let mut index = 0usize;
	while index < text.len() {
		if text[index..].starts_with("-----BEGIN ")
			&& let Some(header_rel) = text[index + 11..].find("-----")
		{
			let header_end = index + 11 + header_rel;
			let label = &text[index + 11..header_end];
			if label.contains("PRIVATE KEY") {
				let end_marker = format!("-----END {label}-----");
				let tail = &text[header_end..];
				let span_end = match tail.find(&end_marker) {
					Some(rel) => header_end + rel + end_marker.len(),
					None => match tail.find("-----END ") {
						Some(rel) => {
							let after = header_end + rel;
							text[after..]
								.find("-----")
								.map_or(text.len(), |end| after + end + 5)
						},
						None => text.len(),
					},
				};
				out.push_str(REDACTED);
				index = span_end;
				continue;
			}
		}
		let char_len = text[index..].chars().next().map_or(1, char::len_utf8);
		out.push_str(&text[index..index + char_len]);
		index += char_len;
	}
	out
}

fn redact_url_userinfo(text: &str) -> String {
	let bytes = text.as_bytes();
	let mut out = String::with_capacity(text.len());
	let mut index = 0usize;
	let mut copied = 0usize;
	while index < text.len() {
		if text[index..].starts_with("://") {
			let auth_start = index + 3;
			let mut auth_end = auth_start;
			while auth_end < text.len() {
				let byte = bytes[auth_end];
				if byte.is_ascii_whitespace()
					|| matches!(byte, b'/' | b'?' | b'#' | b'"' | b'\'' | b'<' | b'>' | b']' | b')')
				{
					break;
				}
				auth_end += 1;
			}
			if let Some(at_rel) = text[auth_start..auth_end].rfind('@') {
				let at = auth_start + at_rel;
				if let Some(colon_rel) = text[auth_start..at].find(':') {
					let password_start = auth_start + colon_rel + 1;
					if password_start < at {
						out.push_str(&text[copied..password_start]);
						out.push_str(REDACTED);
						copied = at;
						index = at;
						continue;
					}
				}
			}
		}
		let char_len = text[index..].chars().next().map_or(1, char::len_utf8);
		index += char_len;
	}
	out.push_str(&text[copied..]);
	out
}

fn redact_webhooks(text: &str) -> String {
	let slack = redact_with(text, slack_webhook_at);
	redact_with(&slack, discord_webhook_at)
}

fn slack_webhook_at(text: &str, i: usize) -> Option<usize> {
	if !is_word_boundary_before(text, i) {
		return None;
	}
	let prefix = "hooks.slack.com/services/";
	let rest = text.get(i..)?.strip_prefix(prefix)?;
	let run = run_len(rest.as_bytes(), 0, &|b| {
		b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-')
	});
	(run >= 20).then_some(prefix.len() + run)
}

fn discord_webhook_at(text: &str, i: usize) -> Option<usize> {
	if !is_word_boundary_before(text, i) {
		return None;
	}
	for prefix in ["discord.com/api/webhooks/", "discordapp.com/api/webhooks/"] {
		let Some(rest) = text.get(i..).and_then(|tail| tail.strip_prefix(prefix)) else {
			continue;
		};
		let bytes = rest.as_bytes();
		let digits = run_len(bytes, 0, &|b| b.is_ascii_digit());
		if digits < 5 || bytes.get(digits) != Some(&b'/') {
			continue;
		}
		let token =
			run_len(bytes, digits + 1, &|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
		if token >= 20 {
			return Some(prefix.len() + digits + 1 + token);
		}
	}
	None
}

fn redact_token_shapes(text: &str) -> String {
	let mut out = redact_with(text, |s, i| {
		prefixed_run(s, i, &["sk-", "sk_", "pk-", "pk_", "rk-", "rk_", "tok-", "tok_"], 11, is_ident)
	});
	out = redact_with(&out, jwt_at);
	out = redact_with(&out, |s, i| {
		prefixed_run(s, i, &["AKIA", "ASIA"], 16, |b| b.is_ascii_uppercase() || b.is_ascii_digit())
	});
	out = redact_with(&out, |s, i| {
		prefixed_run(s, i, &["ghp_", "gho_", "ghu_", "ghs_", "ghr_"], 20, is_alnum)
	});
	out = redact_with(&out, |s, i| prefixed_run(s, i, &["github_pat_"], 20, is_alnum_or_underscore));
	out = redact_with(&out, |s, i| prefixed_run(s, i, &["npm_"], 30, is_alnum));
	out = redact_with(&out, |s, i| {
		prefixed_run(s, i, &["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"], 10, is_alnum_or_dash)
	});
	out =
		redact_with(&out, |s, i| prefixed_run(s, i, &["glpat-"], 20, is_alnum_or_dash_or_underscore));
	out = redact_with(&out, |s, i| prefixed_run(s, i, &["dop_v1_"], 20, is_alnum));
	out = redact_with(&out, |s, i| prefixed_run(s, i, &["hf_", "r8_", "sbp_"], 20, is_alnum));
	out = redact_with(&out, |s, i| prefixed_run(s, i, &["gsk_"], 20, is_alnum));
	redact_with(&out, |s, i| {
		prefixed_run(s, i, &["xai-", "pplx-", "pypi-", "ya29."], 20, is_alnum_or_dash_or_underscore)
	})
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

fn sensitive_value_span(text: &str, key_end: usize, header_key: bool) -> Option<(usize, usize)> {
	let bytes = text.as_bytes();
	let mut sep = key_end;
	while sep < text.len() && (bytes[sep] == b' ' || bytes[sep] == b'\t') {
		sep += 1;
	}
	if sep >= text.len() || (bytes[sep] != b':' && bytes[sep] != b'=') {
		return None;
	}
	sep += 1;
	while sep < text.len() && (bytes[sep] == b' ' || bytes[sep] == b'\t') {
		sep += 1;
	}
	Some((sep, consume_secret_value(text, sep, header_key)))
}

fn match_sensitive_key(text: &str, start: usize) -> Option<(usize, usize)> {
	let bytes = text.as_bytes();
	// Listed keys first (exact spellings incl. dotted ones).
	let listed = SENSITIVE_KEYS.iter().find_map(|key| {
		let key_len = key.len();
		(start + key_len <= text.len()
			&& bytes[start..start + key_len].eq_ignore_ascii_case(key.as_bytes()))
		.then_some(key_len)
	});
	if let Some(key_len) = listed {
		let key = &text[start..start + key_len];
		let header_key =
			key.eq_ignore_ascii_case("authorization") || key.eq_ignore_ascii_case("http.extraheader");
		if let Some(span) = sensitive_value_span(text, start + key_len, header_key) {
			return Some(span);
		}
		// Listed prefix but no delimiter (`secret_key:`, `token_secret:`):
		// fall through to the bare classifier on the full identifier run.
	}
	let mut end = start;
	while end < text.len()
		&& (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'-' | b'.' | b'*'))
	{
		end += 1;
	}
	if !is_sensitive_key(&text[start..end]) {
		return None;
	}
	sensitive_value_span(text, end, false)
}

fn consume_container(text: &str, start: usize) -> usize {
	let bytes = text.as_bytes();
	let mut depth = 0usize;
	let mut index = start;
	while index < text.len() {
		match bytes[index] {
			b'"' | b'\'' => {
				index = consume_quoted(text, index, bytes[index]);
			},
			b'{' | b'[' => {
				depth += 1;
				index += 1;
			},
			b'}' | b']' => {
				depth = depth.saturating_sub(1);
				index += 1;
				if depth == 0 {
					return index;
				}
			},
			_ => index += 1,
		}
	}
	// Unterminated container: redact to the end of text.
	text.len()
}

fn match_json_sensitive_value(text: &str, start: usize) -> Option<(usize, usize)> {
	let bytes = text.as_bytes();
	let key_end = consume_quoted(text, start, b'"');
	// Require a real closing quote: an unterminated key must never be
	// sliced at `key_end - 1` (may split a multi-byte char at EOF).
	if key_end < start + 2 || key_end > text.len() || bytes[key_end - 1] != b'"' {
		return None;
	}
	let raw_key = &text[start + 1..key_end - 1];
	let Some(key) = decode_json_key(raw_key) else {
		return None;
	};
	if !is_sensitive_key(&key) {
		return None;
	}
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
	if sep >= text.len() {
		return None;
	}
	if bytes[sep] == b'"' {
		let value_end = consume_quoted(text, sep, b'"');
		if value_end > text.len() || value_end < sep + 2 {
			return None;
		}
		if bytes[value_end - 1] != b'"' {
			// Unterminated string: redact everything to the end.
			return Some((sep + 1, text.len()));
		}
		return Some((sep + 1, value_end - 1));
	}
	if matches!(bytes[sep], b'{' | b'[') {
		// Container value: redact the whole balanced span.
		return Some((sep, consume_container(text, sep)));
	}
	// Non-string scalar (`{"password": 12345678}`, booleans, null):
	// redact the token itself.
	let value_end = consume_secret_value(text, sep, false);
	(value_end > sep).then_some((sep, value_end))
}

/// Decode JSON string escapes in a quoted object key so `\u0074oken`
/// and similar spellings are classified like their literal forms.
fn decode_json_key(raw: &str) -> Option<String> {
	let mut out = String::with_capacity(raw.len());
	let mut chars = raw.chars().peekable();
	while let Some(ch) = chars.next() {
		if ch != '\\' {
			out.push(ch);
			continue;
		}
		match chars.next()? {
			'"' => out.push('"'),
			'\\' => out.push('\\'),
			'/' => out.push('/'),
			'b' => out.push('\u{0008}'),
			'f' => out.push('\u{000c}'),
			'n' => out.push('\n'),
			'r' => out.push('\r'),
			't' => out.push('\t'),
			'u' => {
				let code = read_hex4(&mut chars)?;
				if (0xd800..=0xdbff).contains(&code) {
					if chars.next()? != '\\' || chars.next()? != 'u' {
						return None;
					}
					let low = read_hex4(&mut chars)?;
					if !(0xdc00..=0xdfff).contains(&low) {
						return None;
					}
					let scalar = 0x10000 + (((code - 0xd800) as u32) << 10) + (low - 0xdc00) as u32;
					out.push(char::from_u32(scalar)?);
				} else {
					out.push(char::from_u32(code as u32)?);
				}
			},
			_ => return None,
		}
	}
	Some(out)
}

fn read_hex4(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<u16> {
	let mut value = 0u16;
	for _ in 0..4 {
		value = (value << 4) | chars.next()?.to_digit(16)? as u16;
	}
	Some(value)
}

fn is_ident(b: u8) -> bool {
	is_alnum(b) || matches!(b, b'-' | b'_')
}

fn is_alnum(b: u8) -> bool {
	b.is_ascii_alphanumeric()
}

fn is_alnum_or_underscore(b: u8) -> bool {
	is_alnum(b) || b == b'_'
}

fn is_alnum_or_dash(b: u8) -> bool {
	is_alnum(b) || b == b'-'
}

fn is_alnum_or_dash_or_underscore(b: u8) -> bool {
	is_alnum(b) || matches!(b, b'-' | b'_')
}

fn prefixed_run(
	text: &str,
	i: usize,
	prefixes: &[&str],
	min: usize,
	class: impl Fn(u8) -> bool,
) -> Option<usize> {
	if !is_word_boundary_before(text, i) {
		return None;
	}
	let bytes = text.as_bytes();
	for prefix in prefixes {
		if !text[i..].starts_with(prefix) {
			continue;
		}
		let start = i + prefix.len();
		let run = run_len(bytes, start, &class);
		if run >= min {
			return Some(prefix.len() + run);
		}
	}
	None
}

fn jwt_at(text: &str, i: usize) -> Option<usize> {
	if !is_word_boundary_before(text, i) {
		return None;
	}
	let bytes = text.as_bytes();
	let first = run_len(bytes, i, &is_ident);
	if first < 8 || !text[i..].starts_with("eyJ") || bytes.get(i + first) != Some(&b'.') {
		return None;
	}
	let second_start = i + first + 1;
	let second = run_len(bytes, second_start, &is_ident);
	if second < 8 || bytes.get(second_start + second) != Some(&b'.') {
		return None;
	}
	let third_start = second_start + second + 1;
	let third = run_len(bytes, third_start, &is_ident);
	if third < 8 {
		return None;
	}
	Some(third_start + third - i)
}

fn run_len(bytes: &[u8], start: usize, class: &impl Fn(u8) -> bool) -> usize {
	let mut len = 0;
	while let Some(&byte) = bytes.get(start + len) {
		if !class(byte) {
			break;
		}
		len += 1;
	}
	len
}

fn redact_with(text: &str, find: impl Fn(&str, usize) -> Option<usize>) -> String {
	let mut out = String::with_capacity(text.len());
	let mut i = 0;
	while i < text.len() {
		if let Some(len) = find(text, i) {
			out.push_str(REDACTED);
			i += len;
			continue;
		}
		let ch = text[i..].chars().next().unwrap_or(' ');
		out.push(ch);
		i += ch.len_utf8();
	}
	out
}

#[cfg(test)]
mod tests {
	use super::{REDACTED, redact_secrets};

	fn assert_redacted(input: &str, needle: &str) {
		let out = redact_secrets(input);
		assert!(out.contains(REDACTED), "expected marker in {out:?} for {input:?}");
		assert!(!out.contains(needle), "secret leaked in {out:?} for {input:?}");
	}

	#[test]
	fn key_value_and_json_secrets_are_redacted() {
		assert_redacted("api_key=supersecretvalue123", "supersecretvalue123");
		assert_redacted(r#"{"password":"hunter2hunter2"}"#, "hunter2hunter2");
		assert_redacted(
			&format!("{{\"private_key\":\"-----BEGIN PRIVATE {}KEY-----\"}}", ""),
			"BEGIN PRIVATE KEY",
		);
		assert_redacted("Authorization: Bearer abcdefghijklmnop", "abcdefghijklmnop");
	}

	#[test]
	fn token_shapes_are_redacted() {
		assert_redacted("key sk-1234567890abcdefXYZ end", "1234567890abcdefXYZ");
		assert_redacted("ghp_1234567890abcdefghij", "1234567890abcdefghij");
		assert_redacted("AKIAIOSFODNN7EXAMPLE", "IOSFODNN7EXAMPLE");
		assert_redacted("glpat-1234567890abcdefghij", "1234567890abcdefghij");
		assert_redacted(
			"eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.\
			 SflKxwRJSMeKKF2QT4fwpMeJf3fXy",
			"SflKxwRJSMeKKF2QT4fwpMeJf3fXy",
		);
		// Minimal-claims HS256: 15-char payload segment still counts.
		assert_redacted(
			"eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.SflKxwRJSMeKKF2QT4fwpMeJf3fXy",
			"SflKxwRJSMeKKF2QT4fwpMeJf3fXy",
		);
	}

	#[test]
	fn pem_url_and_webhook_secrets_are_redacted() {
		// Assembled at runtime so push protection does not flag the
		// fictional fixture as a real private key.
		let pem = format!(
			"-----BEGIN PRIVATE {}KEY-----\nMIISECRETBODY\n-----END PRIVATE {}KEY-----",
			"", ""
		);
		assert_redacted(&pem, "MIISECRETBODY");
		let url = redact_secrets("postgres://user:s3cr3tpass@db.internal:5432/app");
		assert_eq!(url, "postgres://user:<redacted>@db.internal:5432/app");
		// Assembled at runtime so push protection does not flag the
		// fictional fixture as a real webhook credential.
		let slack_url = format!(
			"https://hooks.slack.com/services/{}/{}/{}",
			"T00000000", "B00000000", "XXXXXXXXXXXXXXXXXXXXXXXX"
		);
		assert_redacted(&slack_url, "XXXXXXXXXXXXXXXXXXXXXXXX");
		assert_redacted(
			"https://discord.com/api/webhooks/123456789012345678/abcDEF1234567890abcDEF1234",
			"abcDEF1234567890abcDEF1234",
		);
	}

	#[test]
	fn benign_text_is_unchanged() {
		let benign = "the token bucket algorithm is documented at https://example.com/docs";
		assert_eq!(redact_secrets(benign), benign);
		assert_eq!(
			redact_secrets("https://user@host.internal/path"),
			"https://user@host.internal/path"
		);
		assert_eq!(redact_secrets("short sk-abc stays"), "short sk-abc stays");
	}

	#[test]
	fn bare_suffix_keys_are_redacted_but_benign_suffixes_stay() {
		for text in [
			"my_token = abcdefghij1234 rest",
			"client-secret: abcdefghij1234",
			"user.api_key=abcdefghij1234",
		] {
			let redacted = redact_secrets(text);
			assert!(redacted.contains("<redacted>"), "not redacted: {text} -> {redacted}");
			assert!(!redacted.contains("abcdefghij1234"), "value leaked: {redacted}");
		}
		for benign in [
			"token_count: 42",
			"token_type = bearer",
			"secretary = note",
			// Natural-language credential mentions are intentionally
			// not matched (no key separator / known token shape).
			"the password is supersecretvalue123 ok",
			"{\"token_count\": 42}",
			"{\"token_type\": \"read\"}",
		] {
			assert_eq!(redact_secrets(benign), benign);
		}
	}

	#[test]
	fn json_non_string_sensitive_values_are_redacted() {
		let numeric = redact_secrets("{\"password\": 12345678}");
		assert!(numeric.contains("<redacted>"), "numeric password kept: {numeric}");
		assert!(!numeric.contains("12345678"), "numeric password leaked: {numeric}");
		let boolean = redact_secrets("{\"api_key\": true}");
		assert!(!boolean.contains("true"), "boolean api_key kept: {boolean}");
	}

	#[test]
	fn unterminated_quoted_json_never_panics() {
		assert_eq!(redact_secrets("\"é"), "\"é");
		let value = redact_secrets("{\"password\":\"abcé");
		assert!(!value.contains("abcé"), "unterminated password leaked: {value}");
		let tail = redact_secrets("{\"password\":\"x\"}é");
		assert!(tail.contains("<redacted>"), "terminated password kept: {tail}");
		assert!(tail.ends_with('é'), "tail char lost: {tail}");
	}

	#[test]
	fn compound_sensitive_keys_and_json_containers_redact() {
		for text in [
			"secret_key=abcdefghij",
			"token_secret: abcdefghij",
			"authorization_token=abcdefghij",
			"api_key_secret: abcdefghij",
		] {
			let redacted = redact_secrets(text);
			assert!(!redacted.contains("abcdefghij"), "leaked: {text} -> {redacted}");
		}
		let bearer = redact_secrets("{\"bearer\":\"xyz12345678\"}");
		assert!(!bearer.contains("xyz12345678"), "bearer leaked: {bearer}");
		for text in ["{\"api_key\":[\"s1secret99\",\"s2\"]}", "{\"token\":{\"v\":\"xsecret99\"}}"] {
			let redacted = redact_secrets(text);
			assert!(redacted.contains("<redacted>"), "container not redacted: {redacted}");
			assert!(
				!redacted.contains("s1secret99") && !redacted.contains("xsecret99"),
				"container leaked: {redacted}"
			);
		}
	}

	#[test]
	fn plain_identifiers_are_not_redacted() {
		for identifier in [
			"workspace_manager",
			"task_presentation",
			"ask_coordinator",
			"markdown_table_row",
			"network_timeout_ms",
		] {
			assert_eq!(redact_secrets(identifier), identifier);
			let sentence = format!("use {identifier} here");
			assert_eq!(redact_secrets(&sentence), sentence);
		}
		for bare in [
			"key_abcdefghijklmnop",
			"token_abcdefghijklmnop",
			"secret_abcdefghijklmnop",
			"password_abcdefghijklmnop",
		] {
			assert_eq!(redact_secrets(bare), bare);
		}
	}

	#[test]
	fn token_shapes_require_word_boundary_and_separator() {
		for prefix in ["sk-", "sk_", "pk-", "pk_", "rk-", "rk_", "tok-", "tok_"] {
			let token = format!("{prefix}1234567890abcdef");
			let input = format!("{token} tail");
			let out = redact_secrets(&input);
			assert!(out.starts_with("<redacted>"), "not redacted: {input} -> {out}");
			assert!(!out.contains("1234567890abcdef"), "leaked: {out}");
		}
		for untouched in ["xsk-1234567890abcdef", "xtok_1234567890abcdef"] {
			assert_eq!(redact_secrets(untouched), untouched);
		}
		let body10 = "sk-1234567890";
		assert_eq!(redact_secrets(body10), body10);
		let body11 = "sk-12345678901 tail";
		let out11 = redact_secrets(body11);
		assert!(out11.starts_with("<redacted>"), "body11 not redacted: {body11} -> {out11}");
		let jwt = "xeyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.SflKxwRJSMeKKF2QT4fwpMeJf3fXy";
		assert_eq!(redact_secrets(jwt), jwt);
		let slack = format!(
			"xhooks.slack.com/services/{}/{}/{}",
			"T00000000", "B00000000", "XXXXXXXXXXXXXXXXXXXXXXXX"
		);
		assert_eq!(redact_secrets(&slack), slack);
		let discord = "xdiscord.com/api/webhooks/123456789012345678/abcDEF1234567890abcDEF1234";
		assert_eq!(redact_secrets(discord), discord);
	}

	#[test]
	fn escaped_json_keys_and_new_token_prefixes_are_redacted() {
		// JSON keys may spell sensitive names with \uXXXX escapes.
		assert_redacted(r#"{"\u0074oken":"hunter2hunter2"}"#, "hunter2hunter2");
		assert_redacted(r#"{"pass\u0077ord":"hunter2hunter2"}"#, "hunter2hunter2");
		assert_redacted(r#"{"\u0061pi_key":"hunter2hunter2"}"#, "hunter2hunter2");
		// Non-sensitive escaped keys stay untouched.
		assert_eq!(redact_secrets(r#"{"\u006eame":"value"}"#), r#"{"\u006eame":"value"}"#);
		for (token, secret) in [
			("hf_1234567890abcdefghijklmnop", "1234567890abcdefghijklmnop"),
			("gsk_1234567890abcdefghijklmnop", "1234567890abcdefghijklmnop"),
			("xai-1234567890abcdefghijklmnop", "1234567890abcdefghijklmnop"),
			("pplx-1234567890abcdefghijklmnop", "1234567890abcdefghijklmnop"),
			("r8_1234567890abcdefghijklmnop", "1234567890abcdefghijklmnop"),
			("ya29.1234567890abcdefghijklmnop", "1234567890abcdefghijklmnop"),
			("sbp_1234567890abcdefghijklmnop", "1234567890abcdefghijklmnop"),
			("pypi-1234567890abcdefghijklmnop", "1234567890abcdefghijklmnop"),
		] {
			assert_redacted(&format!("prefix {token} suffix"), secret);
		}
	}
}
