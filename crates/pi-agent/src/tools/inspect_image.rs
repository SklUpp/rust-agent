//! `inspect_image`: load a local image and ask a vision model about it.
//!
//! TS upstream (`packages/coding-agent/src/tools/inspect-image.ts`) loads the
//! file through `loadImageInput`, then sends it plus `question` to a *separate*
//! vision model (`completeSimple`) and returns only that model's text. This
//! crate has no model registry, so the completion half is injected via
//! [`VisionModelCaller`]. Hosts wire it with
//! [`InspectImageTool::with_vision_caller`]; without a caller the tool rejects
//! with a clear configuration error (no attachment-only success path).
//!
//! Shared decode/resize lives in [`prepare_image`] (20 MiB gate, 2048 px
//! Triangle downscale, BMP/ICO → PNG) and is reused by `read` for raster
//! image attachments via `details.images`.
//!
//! Build boundaries, reported instead of faked:
//! - `:img` on `.svg`/`.svgz` needs `resvg` rasterization; `resvg` lives only in
//!   `pi-natives` (a `cdylib`), so the call fails with the build-boundary text
//!   `read` uses.
//! - `Image #N` / `attachment://N` index per-turn attachments, which
//!   [`AgentContext`] does not carry, so they fail with the TS message for an
//!   empty attachment list.
//!
//! Decoding uses `image` with bounded `Limits`. A dimension over 2048 px
//! triggers a Triangle-filter resize; an encoding over 4 MiB triggers
//! re-encoding. For PNG/JPEG/GIF/WEBP the original bytes stay when re-encoding
//! fails or is not smaller. BMP/ICO always re-encode to PNG because the
//! provider layer accepts only PNG/JPEG/GIF/WEBP MIME types, and an encode
//! failure is an error.

use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use image::imageops::FilterType;
use image::{ColorType, DynamicImage, ImageFormat};
use regex::Regex;
use serde_json::{Value, json};

use crate::state::{AgentContext, ToolResult};
use crate::tool::{Tool, ToolError};

/// TS `MAX_IMAGE_INPUT_BYTES` (`utils/image-loading.ts`).
pub(super) const MAX_IMAGE_INPUT_BYTES: usize = 20 * 1024 * 1024;
/// Largest attached side after downscaling.
const MAX_DIMENSION: u32 = 2048;
/// Encoded attachments above this are candidates for re-encoding.
const MAX_ENCODED_BYTES: usize = 4 * 1024 * 1024;
/// Hard source-dimension gate before pixel decode.
const MAX_DECODE_DIMENSION: u32 = 16_384;
/// Hard decoded-pixel allocation gate.
const MAX_DECODE_ALLOC: u64 = 512 * 1024 * 1024;
const UNSUPPORTED_FORMAT: &str =
	"inspect_image only supports PNG, JPEG, GIF, WEBP, BMP, and ICO files detected by file content.";

/// TS `IMAGE_ATTACHMENT_REFERENCE_REGEX` (`tools/inspect-image.ts`).
static IMAGE_ATTACHMENT_REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"(?i)^\s*(?:\[?Image #([1-9]\d*)(?:,[^\]\n]*)?\]?|(?:attachment|image)://([1-9]\d*))\s*$")
		.expect("attachment reference pattern is valid")
});

/// Decoded attachment bytes plus the facts derived from them.
pub(super) struct PreparedImage {
	pub(super) bytes: Vec<u8>,
	pub(super) mime: &'static str,
	pub(super) width: u32,
	pub(super) height: u32,
	pub(super) channels: u8,
	pub(super) has_alpha: bool,
}

/// Base64 image payload handed to a [`VisionModelCaller`].
#[derive(Clone, Debug)]
pub struct VisionImage {
	pub data_base64: String,
	pub mime_type: String,
}

/// Text (+ optional model/usage metadata) returned by a vision completion.
#[derive(Clone, Debug)]
pub struct VisionResponse {
	pub text: String,
	pub model: Option<String>,
	pub usage: Option<Value>,
}

/// Host-supplied vision completion seam (`completeSimple` in TS).
#[async_trait]
pub trait VisionModelCaller: Send + Sync {
	async fn inspect(&self, prompt: &str, images: &[VisionImage]) -> Result<VisionResponse, ToolError>;
}

/// Local `inspect_image` tool.
pub struct InspectImageTool {
	vision: Option<Arc<dyn VisionModelCaller>>,
}

impl InspectImageTool {
	#[must_use]
	pub fn new() -> Self {
		Self { vision: None }
	}

	/// Wire a vision completion backend. Required for successful execute.
	#[must_use]
	pub fn with_vision_caller(caller: Arc<dyn VisionModelCaller>) -> Self {
		Self { vision: Some(caller) }
	}
}

impl Default for InspectImageTool {
	fn default() -> Self {
		Self::new()
	}
}

#[async_trait]
impl Tool for InspectImageTool {
	fn name(&self) -> &str {
		"inspect_image"
	}

	fn description(&self) -> &str {
		"Ask a vision model about a local PNG/JPEG/GIF/WEBP/BMP/ICO image; downscales oversized images and rejects unsupported formats and files over 20 MiB."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"path": {
					"type": "string",
					"description": "image file path, local .svg/.svgz path with :img, Image #N label, or attachment://N URI"
				},
				"question": { "type": "string", "description": "question about image" }
			},
			"required": ["path", "question"],
			"additionalProperties": false
		})
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		let obj = args
			.as_object()
			.ok_or_else(|| ToolError::InvalidArguments("Arguments must be an object".to_string()))?;
		let path = obj
			.get("path")
			.and_then(Value::as_str)
			.ok_or_else(|| ToolError::InvalidArguments("Missing required parameter 'path'".to_string()))?;
		let question = obj.get("question").and_then(Value::as_str).ok_or_else(|| {
			ToolError::InvalidArguments("Missing required parameter 'question'".to_string())
		})?;
		for key in obj.keys() {
			if key != "path" && key != "question" {
				return Err(ToolError::InvalidArguments(format!(
					"Unknown parameter '{key}': inspect_image accepts only 'path' and 'question'"
				)));
			}
		}

		if IMAGE_ATTACHMENT_REFERENCE.is_match(path) {
			return Err(ToolError::Rejected(format!(
				"No image attachments are available in this turn. path=\"{path}\" must be a readable file path or attachment URI."
			)));
		}

		// `splitPathAndSelPreferringLiteral`: a path that exists verbatim wins over
		// splitting its trailing `:img`.
		let (mut raw_path, mut img_selector) = strip_img_selector(path);
		if img_selector {
			let literal = super::read::resolve_path(ctx, &expand_tilde(path, ctx));
			if tokio::fs::metadata(&literal).await.is_ok() {
				raw_path = path;
				img_selector = false;
			}
		}
		if img_selector {
			let lowered = raw_path.to_ascii_lowercase();
			return Err(ToolError::Rejected(if lowered.ends_with(".svg") || lowered.ends_with(".svgz") {
				format!("Image/SVG rendering is not supported in this build: '{raw_path}'.")
			} else {
				"inspect_image ':img' only supports .svg and .svgz files.".to_string()
			}));
		}

		let target = super::read::resolve_path(ctx, &expand_tilde(raw_path, ctx));
		if super::approver_protects_path(ctx, &target) {
			return Err(super::protected_path_error(&target));
		}
		let prepared = load_prepared_image(&target).await?;

		let vision = self.vision.as_ref().ok_or_else(|| {
			ToolError::Rejected(
				"inspect_image vision caller is not configured. Wire InspectImageTool::with_vision_caller before use."
					.to_string(),
			)
		})?;

		let mime = prepared.mime.to_string();
		let vision_image = VisionImage {
			data_base64: crate::eval::util::base64_encode(&prepared.bytes),
			mime_type: mime.clone(),
		};
		let response = vision.inspect(question, &[vision_image]).await?;
		let text = response.text.trim();
		if text.is_empty() {
			return Err(ToolError::Rejected(
				"inspect_image model returned no text output.".to_string(),
			));
		}

		let details = json!({
			"model": response.model,
			"imagePath": target.display().to_string(),
			"mimeType": mime,
			"usage": response.usage,
			"bytes": prepared.bytes.len(),
			"width": prepared.width,
			"height": prepared.height,
			"channels": prepared.channels,
			"hasAlpha": prepared.has_alpha,
		});

		Ok(ToolResult {
			tool_call_id: String::new(),
			content: text.to_string(),
			is_error: false,
			terminate: false,
			details: Some(details),
		})
	}
}

/// Literal `:img` suffix split (TS `splitPathAndSelPreferringLiteral` narrowed
/// to the only selector this tool honours).
fn strip_img_selector(raw: &str) -> (&str, bool) {
	let bytes = raw.as_bytes();
	if bytes.len() > 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b":img") {
		(&raw[..raw.len() - 4], true)
	} else {
		(raw, false)
	}
}

/// `expandTilde` (`path-utils.ts`), byte-identical to `read`'s private helper.
fn expand_tilde(raw: &str, ctx: &AgentContext) -> String {
	let Some(home) = ctx.env.get("HOME").filter(|home| !home.is_empty()) else {
		return raw.to_string();
	};
	if raw == "~" {
		return home.clone();
	}
	if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
		return format!("{home}/{rest}");
	}
	if let Some(rest) = raw.strip_prefix('~') {
		return Path::new(home).join(rest).to_string_lossy().into_owned();
	}
	raw.to_string()
}

fn read_failure(target: &Path, err: &std::io::Error) -> ToolError {
	ToolError::Rejected(format!("Failed to read {}: {err}", target.display()))
}

/// TS `ImageInputTooLargeError` message.
fn too_large(bytes: u64) -> ToolError {
	ToolError::Rejected(format!(
		"Image file too large: {} exceeds {} limit.",
		super::read::format_bytes(bytes),
		super::read::format_bytes(MAX_IMAGE_INPUT_BYTES as u64)
	))
}

fn supported_format(format: ImageFormat) -> bool {
	matches!(
		format,
		ImageFormat::Png
			| ImageFormat::Jpeg
			| ImageFormat::Gif
			| ImageFormat::WebP
			| ImageFormat::Bmp
			| ImageFormat::Ico
	)
}

/// Load + decode a raster image under the shared 20 MiB / resize gates.
/// Used by `inspect_image` and by `read` for IMAGE_EXTENSIONS / `:img` raster paths.
pub(super) async fn load_prepared_image(target: &Path) -> Result<PreparedImage, ToolError> {
	let stat = tokio::fs::metadata(target)
		.await
		.map_err(|err| read_failure(target, &err))?;
	if !stat.is_file() {
		return Err(ToolError::Rejected(format!(
			"Failed to read {}: not a regular file",
			target.display()
		)));
	}
	if stat.len() > MAX_IMAGE_INPUT_BYTES as u64 {
		return Err(too_large(stat.len()));
	}

	let (bytes, size) = super::read_capped(target, MAX_IMAGE_INPUT_BYTES)
		.await
		.map_err(|err| read_failure(target, &err))?;
	if size > MAX_IMAGE_INPUT_BYTES as u64 {
		return Err(too_large(size));
	}

	let format = image::guess_format(&bytes)
		.ok()
		.filter(|format| supported_format(*format))
		.ok_or_else(|| ToolError::Rejected(UNSUPPORTED_FORMAT.to_string()))?;
	let path_display = target.display().to_string();
	tokio::task::spawn_blocking(move || prepare_image(bytes, format))
		.await
		.map_err(|err| ToolError::ExecutionFailed(format!("image decode task failed: {err}")))?
		.map_err(|err| ToolError::Rejected(format!("Failed to decode image {path_display}: {err}")))
}

/// Decode with bounded resources. A side over `MAX_DIMENSION` triggers a
/// Triangle-filter resize; an encoding over `MAX_ENCODED_BYTES` triggers
/// re-encoding. For PNG/JPEG/GIF/WEBP the original bytes stay when re-encoding
/// fails or is not smaller. BMP/ICO always become PNG because the provider
/// rejects their MIME types, and an encode failure is an error.
pub(super) fn prepare_image(bytes: Vec<u8>, format: ImageFormat) -> Result<PreparedImage, String> {
	let mut limits = image::Limits::default();
	limits.max_alloc = Some(MAX_DECODE_ALLOC);
	limits.max_image_width = Some(MAX_DECODE_DIMENSION);
	limits.max_image_height = Some(MAX_DECODE_DIMENSION);
	let mut reader = image::ImageReader::with_format(Cursor::new(bytes.as_slice()), format);
	reader.limits(limits);
	let img = reader.decode().map_err(|err| err.to_string())?;

	let oversized = img.width() > MAX_DIMENSION
		|| img.height() > MAX_DIMENSION
		|| bytes.len() > MAX_ENCODED_BYTES;
	let must_transcode = !crate::state::is_valid_image_mime(format.to_mime_type());
	if !oversized && !must_transcode {
		return Ok(prepared(bytes, format, &img));
	}

	let scaled = oversized.then(|| img.resize(MAX_DIMENSION, MAX_DIMENSION, FilterType::Triangle));
	let target = scaled.as_ref().unwrap_or(&img);
	let output_format = match format {
		ImageFormat::Jpeg => ImageFormat::Jpeg,
		ImageFormat::Gif => ImageFormat::Gif,
		ImageFormat::WebP => ImageFormat::WebP,
		_ => ImageFormat::Png,
	};
	match encode_to_vec(target, output_format) {
		Ok(encoded) if must_transcode || encoded.len() < bytes.len() => {
			Ok(prepared(encoded, output_format, target))
		},
		Ok(_) => Ok(prepared(bytes, format, &img)),
		Err(err) if must_transcode => Err(format!("failed to re-encode image: {err}")),
		Err(_) => Ok(prepared(bytes, format, &img)),
	}
}

fn prepared(bytes: Vec<u8>, format: ImageFormat, img: &DynamicImage) -> PreparedImage {
	let color = img.color();
	PreparedImage {
		bytes,
		mime: format.to_mime_type(),
		width: img.width(),
		height: img.height(),
		channels: channel_count(color),
		has_alpha: color.has_alpha(),
	}
}

fn channel_count(color: ColorType) -> u8 {
	let base = if color.has_color() { 3 } else { 1 };
	base + u8::from(color.has_alpha())
}

fn encode_to_vec(img: &DynamicImage, format: ImageFormat) -> image::ImageResult<Vec<u8>> {
	let mut cursor = Cursor::new(Vec::new());
	img.write_to(&mut cursor, format)?;
	Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
	use std::path::PathBuf;
	use std::sync::Arc;
	use std::time::{SystemTime, UNIX_EPOCH};

	use super::*;

	fn temp_dir(label: &str) -> PathBuf {
		let nanos = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_nanos();
		let dir = std::env::temp_dir().join(format!(
			"omp-inspect-image-{label}-{nanos}-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	fn encode_fixture(img: &DynamicImage, format: ImageFormat) -> Vec<u8> {
		let mut out = std::io::Cursor::new(Vec::new());
		img.write_to(&mut out, format).expect("encode fixture");
		out.into_inner()
	}

	struct StubVision {
		text: String,
	}

	#[async_trait]
	impl VisionModelCaller for StubVision {
		async fn inspect(
			&self,
			_prompt: &str,
			images: &[VisionImage],
		) -> Result<VisionResponse, ToolError> {
			assert!(!images.is_empty());
			Ok(VisionResponse {
				text: self.text.clone(),
				model: Some("stub/vision".to_string()),
				usage: None,
			})
		}
	}

	#[test]
	fn decodes_bmp_pixels_and_reencodes_to_accepted_mime() {
		let bmp = encode_fixture(&DynamicImage::new_rgb8(2, 3), ImageFormat::Bmp);
		let prepared = prepare_image(bmp, ImageFormat::Bmp).expect("decode bmp");
		assert_eq!(prepared.mime, "image/png");
		assert_eq!((prepared.width, prepared.height), (2, 3));
		assert_eq!(prepared.channels, 3);
		assert!(!prepared.has_alpha);
	}

	#[test]
	fn downscales_oversized_images() {
		let bmp = encode_fixture(&DynamicImage::new_rgb8(3000, 2), ImageFormat::Bmp);
		let original_len = bmp.len();
		let prepared = prepare_image(bmp, ImageFormat::Bmp).expect("decode bmp");
		assert_eq!((prepared.width, prepared.height), (2048, 1));
		assert_eq!(prepared.channels, 3);
		assert!(prepared.bytes.len() < original_len);
	}

	#[tokio::test]
	async fn returns_vision_text_when_caller_wired() {
		let dir = temp_dir("ok");
		let path = dir.join("pixel.png");
		let png = encode_fixture(&DynamicImage::new_rgba8(1, 1), ImageFormat::Png);
		std::fs::write(&path, &png).expect("write png");
		let ctx = AgentContext::new(dir.clone());

		let tool = InspectImageTool::with_vision_caller(Arc::new(StubVision {
			text: "a single translucent pixel".to_string(),
		}));
		let result = tool
			.execute(
				&json!({ "path": path.display().to_string(), "question": "What is visible?" }),
				&ctx,
			)
			.await
			.expect("inspect_image");
		assert_eq!(result.content, "a single translucent pixel");
		assert!(!result.is_error);

		let details = result.details.clone().expect("details");
		let expected_path = path.display().to_string();
		assert_eq!(details["imagePath"].as_str(), Some(expected_path.as_str()));
		assert_eq!(details["mimeType"].as_str(), Some("image/png"));
		assert_eq!(details["model"].as_str(), Some("stub/vision"));
		assert_eq!(details["width"].as_u64(), Some(1));
		assert_eq!(details["height"].as_u64(), Some(1));
		assert_eq!(details["channels"].as_u64(), Some(4));
		assert_eq!(details["hasAlpha"].as_bool(), Some(true));
		assert_eq!(details["bytes"].as_u64(), Some(png.len() as u64));
		std::fs::remove_dir_all(&dir).expect("cleanup");
	}

	#[tokio::test]
	async fn rejects_when_vision_caller_missing() {
		let dir = temp_dir("no-caller");
		let path = dir.join("pixel.png");
		let png = encode_fixture(&DynamicImage::new_rgba8(1, 1), ImageFormat::Png);
		std::fs::write(&path, &png).expect("write png");
		let ctx = AgentContext::new(dir.clone());

		let err = InspectImageTool::new()
			.execute(
				&json!({ "path": path.display().to_string(), "question": "What is visible?" }),
				&ctx,
			)
			.await;
		assert!(matches!(
			err,
			Err(ToolError::Rejected(message))
				if message.contains("vision caller is not configured")
		));
		std::fs::remove_dir_all(&dir).expect("cleanup");
	}

	#[tokio::test]
	async fn rejects_empty_vision_text() {
		let dir = temp_dir("empty");
		let path = dir.join("pixel.png");
		let png = encode_fixture(&DynamicImage::new_rgba8(1, 1), ImageFormat::Png);
		std::fs::write(&path, &png).expect("write png");
		let ctx = AgentContext::new(dir.clone());

		let tool = InspectImageTool::with_vision_caller(Arc::new(StubVision {
			text: "   ".to_string(),
		}));
		let err = tool
			.execute(
				&json!({ "path": path.display().to_string(), "question": "What is visible?" }),
				&ctx,
			)
			.await;
		assert!(matches!(
			err,
			Err(ToolError::Rejected(message))
				if message.contains("returned no text output")
		));
		std::fs::remove_dir_all(&dir).expect("cleanup");
	}

	#[tokio::test]
	async fn rejects_bad_args_attachments_and_non_images() {
		let dir = temp_dir("reject");
		let ctx = AgentContext::new(dir.clone());
		let tool = InspectImageTool::with_vision_caller(Arc::new(StubVision {
			text: "unused".to_string(),
		}));

		let extra = tool
			.execute(&json!({ "path": "a.png", "question": "q", "extra": 1 }), &ctx)
			.await;
		assert!(matches!(extra, Err(ToolError::InvalidArguments(_))));

		let attachment = tool.execute(&json!({ "path": "Image #1", "question": "q" }), &ctx).await;
		assert!(matches!(
			attachment,
			Err(ToolError::Rejected(message))
				if message.contains("No image attachments are available in this turn")
		));

		let text = dir.join("notes.png");
		std::fs::write(&text, b"not an image").expect("write text");
		let unsupported = tool
			.execute(&json!({ "path": text.display().to_string(), "question": "q" }), &ctx)
			.await;
		assert!(matches!(
			unsupported,
			Err(ToolError::Rejected(message))
				if message.contains("only supports PNG, JPEG, GIF, WEBP, BMP, and ICO")
		));

		let img_selector = tool
			.execute(&json!({ "path": "photo.png:img", "question": "q" }), &ctx)
			.await;
		assert!(matches!(
			img_selector,
			Err(ToolError::Rejected(message))
				if message == "inspect_image ':img' only supports .svg and .svgz files."
		));

		let missing = tool
			.execute(&json!({ "path": "missing.png", "question": "q" }), &ctx)
			.await;
		assert!(matches!(missing, Err(ToolError::Rejected(_))));
		std::fs::remove_dir_all(&dir).expect("cleanup");
	}
}
