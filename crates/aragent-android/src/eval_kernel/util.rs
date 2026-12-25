//! Small helpers shared by eval backends. Base64 and token primitives
//! delegate to the engine wrappers (`encode_base64` / `decode_base64` /
//! `unique_id`) so they stay single-homed.

use std::borrow::Cow;

/// Standard base64 with `=` padding (engine encoder).
pub fn base64_encode(bytes: &[u8]) -> String {
	aragent_engine::encode_base64(bytes)
}

/// Lenient standard base64 decode for kernel/tool payloads: whitespace
/// is stripped and missing padding is restored, then the engine's strict
/// decoder validates the result.
///
/// Drifts from the previous hand-rolled decoder, accepted deliberately:
/// embedded `=` is no longer silently dropped (only trailing padding is
/// normalized away, so an interior `=` now rejects), nonzero trailing
/// bits in the final symbol now reject, and a lone trailing symbol
/// (data length ≡ 1 mod 4) now rejects instead of yielding a short vec.
pub fn base64_decode(data: &str) -> Option<Vec<u8>> {
	let normalized: Cow<'_, str> = if data.len() % 4 == 0
		&& data.is_ascii()
		&& data.bytes().all(|byte| !byte.is_ascii_whitespace())
		&& data.bytes().rev().take_while(|byte| *byte == b'=').count() <= 2
	{
		Cow::Borrowed(data)
	} else {
		let mut buf: String = data.chars().filter(|c| !c.is_whitespace()).collect();
		while buf.ends_with('=') {
			buf.pop();
		}
		while buf.len() % 4 != 0 {
			buf.push('=');
		}
		Cow::Owned(buf)
	};
	aragent_engine::decode_base64(&normalized).ok()
}

/// Random opaque token for kernel run ids via the engine's uuid-backed
/// `unique_id` (`tok-<uuid-v4>`). Previously 32 hex chars from
/// `/dev/urandom` with a time/pid/counter fallback; callers treat the
/// token as opaque, and uuid v4 panics if the OS RNG fails instead of
/// falling back to predictable bytes.
pub fn random_token() -> String {
	aragent_engine::unique_id("tok")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn base64_round_trip_pads_correctly() {
		for input in [b"".as_slice(), b"a", b"ab", b"abc", b"hello world"] {
			let encoded = base64_encode(input);
			assert_eq!(encoded.len() % 4, 0);
			assert_eq!(base64_decode(&encoded).unwrap(), input);
		}
	}

	#[test]
	fn lenient_decode_strips_whitespace_and_restores_padding() {
		assert_eq!(base64_decode("aGVs bG8=").unwrap(), b"hello");
		assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
		assert_eq!(base64_decode("aGk").unwrap(), b"hi");
		assert!(base64_decode("aG=k").is_none(), "embedded padding rejects");
		assert!(base64_decode("a").is_none(), "lone symbol rejects");
		assert!(base64_decode("aGl=").is_none(), "nonzero trailing bits reject");
		// Over-padded / non-ASCII-whitespace inputs take the normalize
		// path (fast path would strict-reject inconsistently).
		assert_eq!(base64_decode("aGk=====").unwrap(), b"hi");
		assert_eq!(base64_decode("aGVs\u{00A0}\u{00A0}bG8=").unwrap(), b"hello");
	}

	#[test]
	fn tokens_are_opaque_and_unique() {
		let a = random_token();
		let b = random_token();
		assert_ne!(a, b);
		assert!(!a.is_empty());
		assert!(!a.contains(':') && !a.contains('/'));
	}
}
