//! Kernel display rendering.
//!
//! Trimmed from `crates/pi-agent/src/eval/output.rs`: rich MIME bundles
//! split into text plus structured outputs. The `html-to-markdown-rs`
//! conversion is replaced by the file's own fallback converter (no extra
//! dependency on the Android build), and the artifact `OutputSink` the
//! pi-agent tool layer owned is dropped.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::types::{EvalDisplayOutput, EvalStatusEvent};

/// Per-`display()` JSON text cap.
pub const MAX_DISPLAY_TEXT_BYTES: usize = 8000;

#[derive(Debug, Clone, Default)]
pub struct RenderedDisplay {
	pub text:    String,
	pub outputs: Vec<EvalDisplayOutput>,
}

fn normalize_display_text(text: &str) -> String {
	if text.ends_with('\n') {
		text.to_string()
	} else {
		format!("{text}\n")
	}
}

pub(crate) fn html_to_markdown(html: &str) -> String {
	fallback_html_to_markdown(html)
}

/// Best-effort conversion: scripts/styles dropped, headings kept as
/// `#`-prefixes, links kept as `[text](href)`, tags stripped.
fn fallback_html_to_markdown(html: &str) -> String {
	static SCRIPT: LazyLock<Regex> = LazyLock::new(|| {
		Regex::new(r"(?is)<(?:script|style)[^>]*>.*?</(?:script|style)>").expect("script regex")
	});
	static HEADING: LazyLock<Regex> =
		LazyLock::new(|| Regex::new(r"(?is)<h([1-6])[^>]*>(.*?)</h[1-6]>").expect("heading regex"));
	static LINK: LazyLock<Regex> = LazyLock::new(|| {
		Regex::new(r#"(?is)<a\s[^>]*href=["']([^"']*)["'][^>]*>(.*?)</a>"#).expect("link regex")
	});
	static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]+>").expect("tag regex"));
	let without_scripts = SCRIPT.replace_all(html, "");
	let mut text = HEADING
		.replace_all(&without_scripts, |caps: &regex::Captures<'_>| {
			let level = caps[1].as_bytes().first().copied().unwrap_or(b'1') - b'0';
			let prefix = "#".repeat(usize::from(level));
			format!("\n{prefix} {}\n", caps[2].trim())
		})
		.into_owned();
	text = LINK.replace_all(&text, "[$2]($1)").into_owned();
	text = TAG.replace_all(&text, "").into_owned();
	text = text
		.replace("&nbsp;", " ")
		.replace("&lt;", "<")
		.replace("&gt;", ">")
		.replace("&quot;", "\"")
		.replace("&#39;", "'")
		.replace("&amp;", "&");
	text
		.lines()
		.map(str::trim_end)
		.collect::<Vec<_>>()
		.join("\n")
		.trim()
		.to_string()
}

/// Render one MIME bundle into text plus structured outputs.
pub fn render_display_bundle(bundle: &Map<String, Value>) -> RenderedDisplay {
	let data = match bundle.get("data").and_then(Value::as_object) {
		Some(data) => data,
		None => bundle,
	};
	let mut outputs = Vec::new();

	if let Some(status) = data.get("application/x-omp-status")
		&& let Some(event) = EvalStatusEvent::from_bundle(status)
	{
		outputs.push(EvalDisplayOutput::Status(event));
		return RenderedDisplay { text: String::new(), outputs };
	}

	if let Some(data) = data.get("image/png").and_then(Value::as_str) {
		outputs.push(EvalDisplayOutput::Image {
			data:      data.to_string(),
			mime_type: "image/png".to_string(),
		});
	}
	if let Some(data) = data.get("image/jpeg").and_then(Value::as_str) {
		outputs.push(EvalDisplayOutput::Image {
			data:      data.to_string(),
			mime_type: "image/jpeg".to_string(),
		});
	}
	if let Some(json) = data.get("application/json") {
		outputs.push(EvalDisplayOutput::Json(json.clone()));
	}

	if let Some(markdown) = data.get("text/markdown").and_then(Value::as_str) {
		outputs.push(EvalDisplayOutput::Markdown { text: Some(markdown.to_string()) });
		return RenderedDisplay { text: normalize_display_text(markdown), outputs };
	}
	if let Some(plain) = data.get("text/plain").and_then(Value::as_str) {
		return RenderedDisplay { text: normalize_display_text(plain), outputs };
	}
	if let Some(html) = data.get("text/html").and_then(Value::as_str) {
		let markdown = html_to_markdown(html);
		if !markdown.is_empty() {
			outputs.push(EvalDisplayOutput::Markdown { text: Some(markdown.clone()) });
		}
		return RenderedDisplay {
			text: if markdown.is_empty() {
				String::new()
			} else {
				normalize_display_text(&markdown)
			},
			outputs,
		};
	}
	RenderedDisplay { text: String::new(), outputs }
}

/// Format one JSON display value for model-visible text.
pub fn format_display_json_for_text(value: &Value) -> String {
	let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
	let chars = text.chars().count();
	if chars > MAX_DISPLAY_TEXT_BYTES {
		let cut: String = text.chars().take(MAX_DISPLAY_TEXT_BYTES).collect();
		format!("{cut}\n[…{n}ch elided…]", n = chars - MAX_DISPLAY_TEXT_BYTES)
	} else {
		text
	}
}

/// `display[1]:\n{...}` chunks for every JSON output.
pub fn format_display_outputs_for_text(outputs: &[EvalDisplayOutput]) -> String {
	let mut chunks = Vec::new();
	let mut index = 0;
	for output in outputs {
		if let EvalDisplayOutput::Json(value) = output {
			index += 1;
			chunks.push(format!("display[{index}]:\n{}", format_display_json_for_text(value)));
		}
	}
	chunks.join("\n\n")
}

/// Pixel dimensions for PNG/JPEG payloads (no decode of the whole image).
pub fn image_dimensions(data_base64: &str) -> Option<(u32, u32)> {
	let bytes = super::util::base64_decode(data_base64)?;
	if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) && bytes.len() >= 24 {
		let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
		let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
		return Some((width, height));
	}
	if bytes.starts_with(&[0xff, 0xd8]) {
		let mut index = 2;
		while index + 9 < bytes.len() {
			if bytes[index] != 0xff {
				index += 1;
				continue;
			}
			let length = usize::from(u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]));
			let is_sof = matches!(
				bytes[index + 1],
				0xc0
					| 0xc1 | 0xc2
					| 0xc3 | 0xc5
					| 0xc6 | 0xc7
					| 0xc9 | 0xca
					| 0xcb | 0xcd
					| 0xce | 0xcf
			);
			if is_sof && index + 9 <= bytes.len() {
				let height = u32::from(u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]));
				let width = u32::from(u16::from_be_bytes([bytes[index + 7], bytes[index + 8]]));
				return Some((width, height));
			}
			if length < 2 {
				return None;
			}
			index += 2 + length;
		}
	}
	None
}

/// `display image N: WxH pixels` note, when dimensions are recoverable.
pub fn dimension_note(index: usize, mime_type: &str, data: &str) -> Option<String> {
	let (width, height) = image_dimensions(data)?;
	Some(format!("display image {index}: {width}x{height}px {mime_type}"))
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn status_bundle_bypasses_text() {
		let mut bundle = Map::new();
		bundle.insert("application/x-omp-status".to_string(), json!({"op": "read", "path": "a.txt"}));
		let rendered = render_display_bundle(&bundle);
		assert_eq!(rendered.text, "");
		assert_eq!(rendered.outputs.len(), 1);
		let EvalDisplayOutput::Status(event) = &rendered.outputs[0] else {
			panic!("status")
		};
		assert_eq!(event.op, "read");
		assert_eq!(event.fields.get("path").and_then(Value::as_str), Some("a.txt"));
	}

	#[test]
	fn html_fallback_strips_markup_and_scripts() {
		let text = fallback_html_to_markdown("<p>a &amp; b</p><script>x()</script>");
		assert_eq!(text, "a & b");
		let rendered = render_display_bundle(&{
			let mut bundle = Map::new();
			bundle.insert("text/html".to_string(), json!("<h1>Title</h1><script>alert(1)</script>"));
			bundle
		});
		assert!(rendered.text.contains("Title"), "{}", rendered.text);
		assert!(!rendered.text.contains("alert"), "{}", rendered.text);
	}

	#[test]
	fn html_headings_become_markdown_prefixes() {
		let text = fallback_html_to_markdown(
			"<h1>One</h1><p>body</p><h2>Two</h2><h3>Three</h3><h4>Four</h4><h5>Five</h5><h6>Six</h6>",
		);
		assert!(text.starts_with("# One\n"), "{text}");
		for expected in ["## Two", "### Three", "#### Four", "##### Five", "###### Six"] {
			assert!(text.contains(expected), "{expected} missing from {text}");
		}
		// Heading links still convert, and non-heading markup stays identical.
		assert_eq!(fallback_html_to_markdown("<h2><a href=\"u\">Link</a></h2>"), "## [Link](u)");
		assert_eq!(fallback_html_to_markdown("<p>a &amp; b</p><script>x()</script>"), "a & b");
	}

	#[test]
	fn markdown_wins_over_plain_and_json_is_separate() {
		let mut bundle = Map::new();
		bundle.insert("text/plain".to_string(), json!("plain"));
		bundle.insert("text/markdown".to_string(), json!("# title"));
		bundle.insert("application/json".to_string(), json!({"a": 1}));
		let rendered = render_display_bundle(&bundle);
		assert_eq!(rendered.text, "# title\n");
		assert!(
			rendered
				.outputs
				.iter()
				.any(|output| matches!(output, EvalDisplayOutput::Json(_)))
		);
		assert!(
			rendered
				.outputs
				.iter()
				.any(|output| matches!(output, EvalDisplayOutput::Markdown { .. }))
		);
	}

	#[test]
	fn json_text_cap_is_measured_in_chars() {
		let text = format_display_json_for_text(&json!("é".repeat(MAX_DISPLAY_TEXT_BYTES + 10)));
		assert!(text.contains("ch elided"));
		assert!(text.chars().count() <= MAX_DISPLAY_TEXT_BYTES + 30);
	}

	#[test]
	fn png_dimensions_are_read_from_ihdr() {
		let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
		png.extend_from_slice(&[0, 0, 0, 13]);
		png.extend_from_slice(b"IHDR");
		png.extend_from_slice(&7u32.to_be_bytes());
		png.extend_from_slice(&9u32.to_be_bytes());
		let encoded = super::super::util::base64_encode(&png);
		assert_eq!(image_dimensions(&encoded), Some((7, 9)));
	}
}
