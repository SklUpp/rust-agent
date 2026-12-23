//! Snapcompact frame rendering.
//!
//! Rasterizes pre-normalized conversation text onto a `size`-wide bitmap
//! (height hugs the rows the text actually needs) using one of the bundled
//! public-domain pixel fonts, then encodes it as PNG:
//!
//! - `5x8`  — X.org BDF font (legacy shape).
//! - `8x8`  — unscii-8 hex font (Latin-1 subset), the square cell that won the
//!   snapcompact prose evals.
//! - `6x12` / `8x13` — X.org misc BDF fonts (higher-density eval winners).
//!
//! The bundled BDF faces come from Markus Kuhn's `ucs-fonts` (public domain,
//! `COPYRIGHT "Public domain font. Share and enjoy."`); `unscii-8.hex` is the
//! public-domain unscii face. They need no attribution file.
//!
//! Shape controls mirror `packages/snapcompact/src/snapcompact.ts`:
//!
//! - **ink** — `sent` cycles glyph ink through six hues at sentence
//!   boundaries; `bw` prints plain black ink. `bw` frames encode as 8-bit
//!   grayscale PNGs (`ColorType::L8`); `sent` frames encode as RGB8 so the
//!   hues survive.
//! - **lineRepeat** — prints every text line N times; copies after the first
//!   sit on a pale highlight band. Redundancy coding: two looks per glyph at
//!   half the density ("8x8r" shapes).
//! - **cellWidth/cellHeight** — target cell size. When it differs from the
//!   font's natural cell, glyphs are rasterized at native size and the canvas
//!   is Lanczos3-resampled to the target (anisotropic stretch, e.g. the
//!   OpenAI-optimal "6x6u" shape).
//! - **stretch** — `false` disables resampling: glyphs print at natural size on
//!   the requested cell box while staying palette-indexed (e.g. 8x13 glyphs on
//!   an 8x16 pitch, the "8on16" shapes). `true`/unset keeps the auto rule
//!   above.
//! - **columns** — `2` flows pre-wrapped `\n`-separated lines down two
//!   newspaper columns (the "doc" shapes); word wrap and pagination happen in
//!   this module's `wrap`/`doc_pages` helpers.
//! - **dim spans** — `U+000E`/`U+000F` in the text toggle dim gray ink on/off
//!   without occupying a cell; the serializer wraps tool output in them so
//!   archived conversation reads louder than archived tool noise.
//! - **line breaks** — `U+2588` (FULL BLOCK) fills its entire cell with pitch
//!   black ink regardless of ink variant or dim state; the normalizer folds
//!   newline runs to it so line structure survives whitespace collapse at a
//!   one-cell cost.
//!
//! There is no TrueType fallback in this port (the native module's
//! `Silver.ttf`/`fontdue` path is deliberately omitted): characters the
//! selected bitmap font cannot draw fold to ASCII where possible and print
//! `?` otherwise. `6x12`/`8x13` carry ASCII plus Cyrillic; `5x8`/`unscii-8`
//! carry Latin-1.
//!
//! Text normalization, shape selection, provider image budgets, and frame
//! pagination live here next to the hot `text -> PNG bytes` path; compaction
//! archive management lives in the caller.

use std::{borrow::Cow, collections::HashMap, f32::consts::PI, fmt, sync::LazyLock};

use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};

use crate::state::{ContentPart, Message, Role};

/// Upper bound on the frame edge: a hard stop against absurd allocations
/// (`size * size` pixel buffer), far above the 2576px production frame.
pub const MAX_FRAME_SIZE: u32 = 16384;

/// Legacy frame edge in pixels (the 5x8 shape's eval-validated size). New
/// shapes carry their own `frame_size`.
pub const FRAME_SIZE: u32 = 2576;

/// Default upper bound on archive frames carried per compaction.
pub const MAX_FRAMES_DEFAULT: usize = 80;

/// High-quality frames rendered at each chronological edge of a foveated
/// archive — the session head (oldest) and the slice just before the text
/// region (newest) — with the denser low-quality tier filling the middle.
pub const HQ_EDGE_FRAMES: usize = 3;

/// Conservative per-frame token estimate used for context budgeting — the
/// upper bound across shapes: high-res Claude frames hit the 4,784 visual-token
/// cap, billed at +5% margin (`ceil(4784 * 1.05)`).
pub const FRAME_TOKEN_ESTIMATE: usize = 5024;

/// Conservative upper bound for one persisted frame's base64 payload.
pub const FRAME_DATA_BYTES_ESTIMATE: usize = 170_000;

/// Maximum snapcompact image base64 carried in every rebuilt provider request.
pub const FRAME_DATA_BYTES_BUDGET: usize = 3_000_000;

/// Key under `CompactionEntry.preserveData` holding the frame archive.
pub const PRESERVE_KEY: &str = "snapcompact";

/// Zero-width ink toggles understood by the renderer (shift-out/shift-in):
/// text between them prints in dim gray ink without occupying a cell.
pub const DIM_ON: char = '\u{000e}';
pub const DIM_OFF: char = '\u{000f}';

/// Printed in place of newline runs: the renderer fills this cell entirely
/// with pitch-black ink, so line structure survives whitespace collapsing at a
/// one-cell cost.
pub const NEWLINE_GLYPH: char = '\u{2588}';

const FULL_BLOCK: u32 = 0x2588;
const DOC_GUTTER: usize = 3;

/// Indexed palette kept for the RGB (`sent`) encoder: 0 is the white
/// background, 1-6 are the six dark sentence hues from the eval renderer
/// (HLS l=0.22 s=0.95, h ∈ {0, .08, .3, .5, .62, .78}), 7 is plain black ink
/// (`bw` variant), 8 is the pale highlight band behind repeated line copies,
/// 9 is the dim gray ink for tool-output spans.
const PALETTE: [[u8; 3]; 10] = [
	[255, 255, 255],
	[109, 2, 2],     // red
	[109, 53, 2],    // amber
	[24, 109, 2],    // green
	[2, 109, 109],   // teal
	[2, 32, 109],    // blue
	[75, 2, 109],    // violet
	[0, 0, 0],       // bw ink
	[255, 247, 194], // repeat highlight band
	[128, 128, 128], // dim ink (tool-output spans)
];
const INK_COLORS: usize = 6;
const INK_BLACK: u8 = 7;
const BG_REPEAT: u8 = 8;
const INK_DIM: u8 = 9;

/// L8 grayscale mapping for `bw` frames. Sentence slots never print in `bw`
/// shapes (black ink is pinned), so they map to black defensively.
const L8_INDEX: [u8; 10] = [255, 0, 0, 0, 0, 0, 0, 0, 247, 128];

/// Rendering error. Text that cannot fit a grid is rejected loudly rather than
/// silently cropped to nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapcompactError {
	/// `size` was zero or above [`MAX_FRAME_SIZE`].
	InvalidSize(u32),
	/// `columns` was neither 1 nor 2.
	InvalidColumns(u32),
	/// The requested cell box and repeat could not fit one cell.
	GridTooSmall { size: u32, cell_width: usize, cell_height: usize, line_repeat: usize },
	/// PNG encoding failed.
	Encode(String),
}

impl fmt::Display for SnapcompactError {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::InvalidSize(size) => {
				write!(formatter, "Invalid frame size {size}: expected 1..={MAX_FRAME_SIZE}")
			},
			Self::InvalidColumns(columns) => {
				write!(formatter, "Invalid snapcompact columns {columns}: expected 1 or 2")
			},
			Self::GridTooSmall { size, cell_width, cell_height, line_repeat } => write!(
				formatter,
				"Frame size {size} cannot fit a {cell_width}x{cell_height} cell grid (repeat \
				 {line_repeat})"
			),
			Self::Encode(error) => write!(formatter, "Failed to encode snapcompact PNG: {error}"),
		}
	}
}

impl std::error::Error for SnapcompactError {}

// ============================================================================
// Fonts
// ============================================================================

struct Glyph {
	/// Glyph width in pixels (≤ 8 for the bundled fonts).
	w: u8,
	/// Glyph height in pixels.
	h: i32,
	xoff: i32,
	yoff: i32,
	/// One bitmask per bitmap row, MSB-leftmost.
	rows: Vec<u8>,
}

struct Font {
	/// Glyphs keyed by Unicode code point (ASCII + Latin-1/Cyrillic coverage).
	glyphs: HashMap<u32, Glyph>,
	ascent: i32,
	/// Natural cell advance (x) in pixels.
	cell_w: usize,
	/// Natural cell pitch (y) in pixels.
	cell_h: usize,
}

impl Font {
	fn has_glyph(&self, code: u32) -> bool {
		self.glyphs.contains_key(&code)
	}
}

static FONT_5X8: LazyLock<Font> = LazyLock::new(|| parse_bdf(include_str!("fonts/5x8.bdf"), 5, 8));
static FONT_8X8: LazyLock<Font> = LazyLock::new(|| parse_hex(include_str!("fonts/unscii-8.hex")));
static FONT_6X12: LazyLock<Font> =
	LazyLock::new(|| parse_bdf(include_str!("fonts/6x12.bdf"), 6, 12));
static FONT_8X13: LazyLock<Font> =
	LazyLock::new(|| parse_bdf(include_str!("fonts/8x13.bdf"), 8, 13));

/// One bundled bitmap face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontName {
	F5x8,
	F8x8,
	F6x12,
	F8x13,
}

impl FontName {
	/// Every bundled face, in declaration order.
	pub const ALL: [Self; 4] = [Self::F5x8, Self::F8x8, Self::F6x12, Self::F8x13];

	/// Parse the settings/wire name of a face.
	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"5x8" => Some(Self::F5x8),
			"8x8" => Some(Self::F8x8),
			"6x12" => Some(Self::F6x12),
			"8x13" => Some(Self::F8x13),
			_ => None,
		}
	}

	/// Wire/settings name.
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::F5x8 => "5x8",
			Self::F8x8 => "8x8",
			Self::F6x12 => "6x12",
			Self::F8x13 => "8x13",
		}
	}

	fn font(self) -> &'static Font {
		match self {
			Self::F5x8 => &*FONT_5X8,
			Self::F8x8 => &*FONT_8X8,
			Self::F6x12 => &*FONT_6X12,
			Self::F8x13 => &*FONT_8X13,
		}
	}
}

fn parse_bdf(text: &str, cell_w: usize, cell_h: usize) -> Font {
	let mut glyphs = HashMap::new();
	let mut ascent = 0i32;
	let mut enc = -1i64;
	let mut bbx = [0i32; 4];
	let mut lines = text.lines();
	while let Some(line) = lines.next() {
		if let Some(rest) = line.strip_prefix("FONT_ASCENT") {
			ascent = rest.trim().parse().unwrap_or(0);
		} else if let Some(rest) = line.strip_prefix("ENCODING") {
			enc = rest.trim().parse().unwrap_or(-1);
		} else if let Some(rest) = line.strip_prefix("BBX") {
			let mut parts = rest.split_ascii_whitespace();
			for slot in &mut bbx {
				*slot = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
			}
		} else if line.starts_with("BITMAP") {
			let mut rows = Vec::new();
			for row in lines.by_ref() {
				if row.starts_with("ENDCHAR") {
					break;
				}
				rows.push(u8::from_str_radix(row.trim(), 16).unwrap_or(0));
			}
			if enc >= 0 {
				glyphs.insert(
					enc as u32,
					Glyph { w: bbx[0].clamp(0, 8) as u8, h: bbx[1], xoff: bbx[2], yoff: bbx[3], rows },
				);
			}
		}
	}
	Font { glyphs, ascent, cell_w, cell_h }
}

/// Parse a unifont-style `.hex` font (`CODEPOINT:16-hex-digit bitmap`, one
/// byte per row of an 8x8 glyph). Baseline sits at row 7 (`ascent` 7 with a
/// one-pixel descender row), matching the eval renderer.
fn parse_hex(text: &str) -> Font {
	let mut glyphs = HashMap::new();
	for line in text.lines() {
		let Some((cp, bits)) = line.split_once(':') else {
			continue;
		};
		let Ok(enc) = u32::from_str_radix(cp.trim(), 16) else {
			continue;
		};
		let bits = bits.trim();
		if bits.len() != 16 {
			continue;
		}
		let rows: Vec<u8> = (0..8)
			.map(|i| u8::from_str_radix(&bits[i * 2..i * 2 + 2], 16).unwrap_or(0))
			.collect();
		glyphs.insert(enc, Glyph { w: 8, h: 8, xoff: 0, yoff: -1, rows });
	}
	Font { glyphs, ascent: 7, cell_w: 8, cell_h: 8 }
}

// ============================================================================
// Shapes and provider budgets
// ============================================================================

/// Ink variant: `sent` cycles six hues at sentence boundaries; `bw` prints
/// plain black ink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InkVariant {
	Sent,
	Bw,
}

impl InkVariant {
	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"sent" => Some(Self::Sent),
			"bw" => Some(Self::Bw),
			_ => None,
		}
	}

	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Sent => "sent",
			Self::Bw => "bw",
		}
	}
}

/// Eval-validated frame variant. `silver16-bw` is intentionally absent: this
/// port has no TrueType fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShapeVariant {
	V8x8rBw,
	V8x8rSent,
	V8x8uBw,
	V8x8uSent,
	V6x6uBw,
	V6x6uSent,
	V5x8Bw,
	V5x8Sent,
	V6x12Dim,
	V8x13Bw,
	V8on16Bw,
	V8on22Bw,
	V11on16Bw,
	Doc8on16Bw,
	Doc8on16Sent,
	Doc8on16SentDim,
}

impl ShapeVariant {
	/// Every renderable variant, in declaration order.
	pub const ALL: [Self; 16] = [
		Self::V8x8rBw,
		Self::V8x8rSent,
		Self::V8x8uBw,
		Self::V8x8uSent,
		Self::V6x6uBw,
		Self::V6x6uSent,
		Self::V5x8Bw,
		Self::V5x8Sent,
		Self::V6x12Dim,
		Self::V8x13Bw,
		Self::V8on16Bw,
		Self::V8on22Bw,
		Self::V11on16Bw,
		Self::Doc8on16Bw,
		Self::Doc8on16Sent,
		Self::Doc8on16SentDim,
	];

	/// Parse a settings/wire variant name.
	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"8x8r-bw" => Some(Self::V8x8rBw),
			"8x8r-sent" => Some(Self::V8x8rSent),
			"8x8u-bw" => Some(Self::V8x8uBw),
			"8x8u-sent" => Some(Self::V8x8uSent),
			"6x6u-bw" => Some(Self::V6x6uBw),
			"6x6u-sent" => Some(Self::V6x6uSent),
			"5x8-bw" => Some(Self::V5x8Bw),
			"5x8-sent" => Some(Self::V5x8Sent),
			"6x12-dim" => Some(Self::V6x12Dim),
			"8x13-bw" => Some(Self::V8x13Bw),
			"8on16-bw" => Some(Self::V8on16Bw),
			"8on22-bw" => Some(Self::V8on22Bw),
			"11on16-bw" => Some(Self::V11on16Bw),
			"doc-8on16-bw" => Some(Self::Doc8on16Bw),
			"doc-8on16-sent" => Some(Self::Doc8on16Sent),
			"doc-8on16-sent-dim" => Some(Self::Doc8on16SentDim),
			_ => None,
		}
	}

	/// Wire/settings name.
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::V8x8rBw => "8x8r-bw",
			Self::V8x8rSent => "8x8r-sent",
			Self::V8x8uBw => "8x8u-bw",
			Self::V8x8uSent => "8x8u-sent",
			Self::V6x6uBw => "6x6u-bw",
			Self::V6x6uSent => "6x6u-sent",
			Self::V5x8Bw => "5x8-bw",
			Self::V5x8Sent => "5x8-sent",
			Self::V6x12Dim => "6x12-dim",
			Self::V8x13Bw => "8x13-bw",
			Self::V8on16Bw => "8on16-bw",
			Self::V8on22Bw => "8on22-bw",
			Self::V11on16Bw => "11on16-bw",
			Self::Doc8on16Bw => "doc-8on16-bw",
			Self::Doc8on16Sent => "doc-8on16-sent",
			Self::Doc8on16SentDim => "doc-8on16-sent-dim",
		}
	}

	fn geometry(self) -> &'static ShapeGeometry {
		SHAPE_GEOMETRIES
			.iter()
			.find(|geometry| geometry.variant == self)
			.expect("every ShapeVariant has a geometry row")
	}
}

/// Geometry half of a [`Shape`]: font, cell box, ink, repetition, and pagination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapeGeometry {
	pub variant: ShapeVariant,
	pub font: FontName,
	pub cell_width: u32,
	pub cell_height: u32,
	/// `false` disables Lanczos stretching; unset keeps the auto rule.
	pub stretch: Option<bool>,
	pub ink: InkVariant,
	pub stopword_dim: bool,
	/// 1 = row-major grid; 2 = two newspaper columns.
	pub columns: u32,
	pub line_repeat: u32,
	pub frame_size: u32,
}

const fn geometry_row(
	variant: ShapeVariant,
	font: FontName,
	cell_width: u32,
	cell_height: u32,
	stretch: Option<bool>,
	ink: InkVariant,
	stopword_dim: bool,
	columns: u32,
	line_repeat: u32,
	frame_size: u32,
) -> ShapeGeometry {
	ShapeGeometry {
		variant,
		font,
		cell_width,
		cell_height,
		stretch,
		ink,
		stopword_dim,
		columns,
		line_repeat,
		frame_size,
	}
}

static SHAPE_GEOMETRIES: [ShapeGeometry; 16] = [
	geometry_row(
		ShapeVariant::V8x8rBw,
		FontName::F8x8,
		8,
		8,
		None,
		InkVariant::Bw,
		false,
		1,
		2,
		1568,
	),
	geometry_row(
		ShapeVariant::V8x8rSent,
		FontName::F8x8,
		8,
		8,
		None,
		InkVariant::Sent,
		false,
		1,
		2,
		1568,
	),
	geometry_row(
		ShapeVariant::V8x8uBw,
		FontName::F8x8,
		8,
		8,
		None,
		InkVariant::Bw,
		false,
		1,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::V8x8uSent,
		FontName::F8x8,
		8,
		8,
		None,
		InkVariant::Sent,
		false,
		1,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::V6x6uBw,
		FontName::F8x8,
		6,
		6,
		None,
		InkVariant::Bw,
		false,
		1,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::V6x6uSent,
		FontName::F8x8,
		6,
		6,
		None,
		InkVariant::Sent,
		false,
		1,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::V5x8Bw,
		FontName::F5x8,
		5,
		8,
		None,
		InkVariant::Bw,
		false,
		1,
		1,
		2576,
	),
	geometry_row(
		ShapeVariant::V5x8Sent,
		FontName::F5x8,
		5,
		8,
		None,
		InkVariant::Sent,
		false,
		1,
		1,
		2576,
	),
	geometry_row(
		ShapeVariant::V6x12Dim,
		FontName::F6x12,
		6,
		12,
		None,
		InkVariant::Bw,
		true,
		1,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::V8x13Bw,
		FontName::F8x13,
		8,
		13,
		None,
		InkVariant::Bw,
		false,
		1,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::V8on16Bw,
		FontName::F8x13,
		8,
		16,
		Some(false),
		InkVariant::Bw,
		false,
		1,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::V8on22Bw,
		FontName::F8x13,
		8,
		22,
		Some(false),
		InkVariant::Bw,
		false,
		1,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::V11on16Bw,
		FontName::F8x13,
		11,
		16,
		Some(false),
		InkVariant::Bw,
		false,
		1,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::Doc8on16Bw,
		FontName::F8x13,
		8,
		16,
		Some(false),
		InkVariant::Bw,
		false,
		2,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::Doc8on16Sent,
		FontName::F8x13,
		8,
		16,
		Some(false),
		InkVariant::Sent,
		false,
		2,
		1,
		1568,
	),
	geometry_row(
		ShapeVariant::Doc8on16SentDim,
		FontName::F8x13,
		8,
		16,
		Some(false),
		InkVariant::Sent,
		true,
		2,
		1,
		1568,
	),
];

/// A priced frame shape: geometry plus the reader's per-frame billing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shape {
	pub variant: ShapeVariant,
	pub font: FontName,
	pub cell_width: u32,
	pub cell_height: u32,
	pub stretch: Option<bool>,
	pub ink: InkVariant,
	pub stopword_dim: bool,
	pub columns: u32,
	pub line_repeat: u32,
	pub frame_size: u32,
	pub frame_token_estimate: u32,
	/// Resolution hint forwarded to the provider when re-attaching frames.
	pub image_detail: Option<&'static str>,
}

/// Provider families with distinct image billing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BillingFamily {
	Anthropic,
	Google,
	OpenAi,
	Unknown,
}

/// Map a wire API name onto its billing family. Unknown APIs share Anthropic's
/// pixel-area pricing as the safe ceiling.
#[must_use]
pub fn billing_family(api: Option<&str>) -> BillingFamily {
	match api {
		Some("anthropic-messages" | "bedrock-converse-stream") => BillingFamily::Anthropic,
		Some(
			"openai-completions"
			| "openai-responses"
			| "openai-codex-responses"
			| "azure-openai-responses",
		) => BillingFamily::OpenAi,
		Some("google-generative-ai" | "google-gemini-cli" | "google-vertex") => BillingFamily::Google,
		_ => BillingFamily::Unknown,
	}
}

/// Per-frame billing for a square frame of edge `frame_size`, by family.
fn family_billing(family: BillingFamily, frame_size: u32) -> (u32, Option<&'static str>) {
	match family {
		BillingFamily::Google => (1120, None),
		BillingFamily::OpenAi => {
			let edge = f64::from(frame_size) / 32.0;
			let patches = edge.ceil() as u64;
			let patches = (patches * patches).min(10_000);
			((patches as f64 * 1.2).ceil() as u32, Some("original"))
		},
		BillingFamily::Anthropic | BillingFamily::Unknown => {
			let edge = f64::from(frame_size) / 28.0;
			let patches = edge.ceil() as u64;
			let patches = (patches * patches).min(4_784);
			((patches as f64 * 1.05).ceil() as u32, None)
		},
	}
}

fn price_shape(geometry: &ShapeGeometry, family: BillingFamily) -> Shape {
	let (frame_token_estimate, image_detail) = family_billing(family, geometry.frame_size);
	Shape {
		variant: geometry.variant,
		font: geometry.font,
		cell_width: geometry.cell_width,
		cell_height: geometry.cell_height,
		stretch: geometry.stretch,
		ink: geometry.ink,
		stopword_dim: geometry.stopword_dim,
		columns: geometry.columns,
		line_repeat: geometry.line_repeat,
		frame_size: geometry.frame_size,
		frame_token_estimate,
		image_detail,
	}
}

impl Shape {
	/// Geometry of any variant, priced for `family`.
	#[must_use]
	pub fn from_variant(variant: ShapeVariant, family: BillingFamily) -> Self {
		price_shape(variant.geometry(), family)
	}
}

fn family_variant(family: BillingFamily) -> ShapeVariant {
	match family {
		BillingFamily::Anthropic => ShapeVariant::V11on16Bw,
		BillingFamily::Google | BillingFamily::OpenAi | BillingFamily::Unknown => {
			ShapeVariant::V8on22Bw
		},
	}
}

/// Denser companion variant per family for the foveated archive middle.
fn family_variant_low() -> ShapeVariant {
	ShapeVariant::V8on16Bw
}

/// One model line's ideal format: variant plus an optional frame-size override
/// when the line reads larger frames at no extra cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdealShape {
	pub variant: ShapeVariant,
	pub frame_size: Option<u32>,
}

const HIGH_RES_ANTHROPIC: IdealShape =
	IdealShape { variant: ShapeVariant::V11on16Bw, frame_size: Some(1932) };

/// Eval-ideal format for a model id, or `None` when unmeasured.
#[must_use]
pub fn ideal_shape_variant(model_id: &str) -> Option<IdealShape> {
	let lower = model_id.to_ascii_lowercase();
	// Versionless Claude Fable/Mythos aliases and Opus 4.7+ read high-res
	// natively; a non-Claude model merely named "fable" keeps the default shape.
	if lower.contains("claude") && (lower.contains("fable") || lower.contains("mythos")) {
		return Some(HIGH_RES_ANTHROPIC);
	}
	if let Some(index) = lower.find("claude") {
		if lower[index..].contains("opus") && opus_at_least_4_7(&lower[index..]) {
			return Some(HIGH_RES_ANTHROPIC);
		}
		return Some(IdealShape { variant: ShapeVariant::V11on16Bw, frame_size: None });
	}
	if lower.contains("gemini") {
		return Some(IdealShape { variant: ShapeVariant::V8on22Bw, frame_size: Some(2048) });
	}
	if lower.contains("gpt") || lower.contains("codex") {
		return Some(IdealShape { variant: ShapeVariant::V8on22Bw, frame_size: None });
	}
	if lower.contains("kimi") {
		return Some(IdealShape { variant: ShapeVariant::V8on22Bw, frame_size: None });
	}
	if lower.contains("glm") {
		return Some(IdealShape { variant: ShapeVariant::V8on16Bw, frame_size: None });
	}
	None
}

/// Whether a `...opus...` model fragment names Opus 4.7 or newer. The second
/// number group is a minor version unless it looks like a date suffix.
fn opus_at_least_4_7(model: &str) -> bool {
	let Some(index) = model.find("opus") else {
		return false;
	};
	let rest = &model[index + "opus".len()..];
	let mut numbers = rest
		.split(|ch: char| !ch.is_ascii_digit())
		.filter(|part| !part.is_empty())
		.filter_map(|part| part.parse::<u32>().ok());
	let Some(major) = numbers.next() else {
		return false;
	};
	if major != 4 {
		return major > 4;
	}
	let minor = numbers.next().filter(|minor| *minor < 20).unwrap_or(0);
	minor >= 7
}

/// Pick the frame shape for a reader.
///
/// An explicit `variant` (anything but `"auto"`) forces that geometry;
/// otherwise the model id selects the eval-winning shape — and frame size —
/// for its model line, falling back to the API family's winner when the model
/// is unmeasured. Billing always follows the API family actually carrying the
/// request, computed for the resolved frame size.
#[must_use]
pub fn resolve_shape(api: Option<&str>, model_id: Option<&str>, variant: Option<&str>) -> Shape {
	let family = billing_family(api);
	if let Some(name) = variant.filter(|name| *name != "auto")
		&& let Some(variant) = ShapeVariant::parse(name)
	{
		return Shape::from_variant(variant, family);
	}
	let ideal = model_id.and_then(ideal_shape_variant);
	let name = ideal.map_or_else(|| family_variant(family), |ideal| ideal.variant);
	let base = *name.geometry();
	let geometry = match ideal.and_then(|ideal| ideal.frame_size) {
		Some(frame_size) => ShapeGeometry { frame_size, ..base },
		None => base,
	};
	price_shape(&geometry, family)
}

/// Denser companion of `high` for the foveated archive middle: same family and
/// frame size (identical per-frame bill) but a tighter cell. Doc layouts return
/// `high` unchanged.
#[must_use]
pub fn dense_companion(high: &Shape, api: Option<&str>) -> Shape {
	if high.columns == 2 {
		return high.clone();
	}
	let family = billing_family(api);
	let base = *family_variant_low().geometry();
	let low = price_shape(&ShapeGeometry { frame_size: high.frame_size, ..base }, family);
	if geometry(&low, low.frame_size).capacity > geometry(high, high.frame_size).capacity {
		low
	} else {
		high.clone()
	}
}

/// Per-request image-count budgets by provider id. These cap how many images an
/// entire request may carry (archive/system-prompt/tool-result imaging
/// combined). Values are conservative policy caps under the vendor hard limits
/// (Anthropic 100, OpenAI 500, Gemini ~2500); unknown providers fall to a safe
/// floor rather than sending unbounded attachments.
const PROVIDER_IMAGE_BUDGETS: &[(&str, usize)] = &[
	("anthropic", 90),
	("amazon-bedrock", 90),
	("openai", 200),
	("openai-codex", 200),
	("google", 200),
	("google-vertex", 200),
	("google-gemini-cli", 200),
	("openrouter", 90),
	("umans", 10),
];

/// Safe floor for unknown providers (strictest mainstream measured: Groq ~5).
pub const DEFAULT_PROVIDER_IMAGE_BUDGET: usize = 5;

/// Per-request image budget for `provider`; unknown providers get the floor.
#[must_use]
pub fn provider_image_budget(provider: Option<&str>) -> usize {
	provider
		.and_then(|provider| {
			PROVIDER_IMAGE_BUDGETS
				.iter()
				.find(|(name, _)| *name == provider)
				.map(|(_, budget)| *budget)
		})
		.unwrap_or(DEFAULT_PROVIDER_IMAGE_BUDGET)
}

/// Archive frame cap for `provider`: image budget, never above
/// [`MAX_FRAMES_DEFAULT`].
#[must_use]
pub fn provider_frame_budget(provider: Option<&str>) -> usize {
	provider_image_budget(provider).min(MAX_FRAMES_DEFAULT)
}

/// Frame-count cap implied by [`FRAME_DATA_BYTES_BUDGET`].
#[must_use]
pub fn max_frames_for_data_budget(max_frame_data_bytes: usize) -> usize {
	(max_frame_data_bytes / FRAME_DATA_BYTES_ESTIMATE).max(1)
}

/// Estimated billed tokens for `frames` frames of `shape`.
#[must_use]
pub fn estimate_image_tokens(frames: usize, shape: &Shape) -> usize {
	frames.saturating_mul(shape.frame_token_estimate as usize)
}

// ============================================================================
// Text normalization
// ============================================================================

/// Punctuation and symbol folds applied before the ASCII fallback: quotes,
/// dashes, bullets, arrows, and dot leaders that have no bitmap glyph.
fn char_fold(ch: char) -> Option<&'static str> {
	let fold = match ch {
		// Quotation marks and primes.
		'\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' | '\u{2032}' | '\u{2035}' => "'",
		'\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{2033}' | '\u{2036}' => "\"",
		'\u{2039}' => "<",
		'\u{203a}' => ">",
		// Dashes, hyphens, and the fraction slash.
		'\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}' | '\u{2212}' => {
			"-"
		},
		'\u{2044}' => "/",
		// Dot leaders and ellipses.
		'\u{2024}' => ".",
		'\u{2025}' => "..",
		'\u{2026}' | '\u{22ef}' => "...",
		// Bullets.
		'\u{2022}' | '\u{2023}' | '\u{2219}' | '\u{25cf}' | '\u{25a0}' | '\u{25aa}' => "*",
		'\u{2043}' => "-",
		// Arrows.
		'\u{2190}' => "<-",
		'\u{2191}' => "^",
		'\u{2192}' => "->",
		'\u{2193}' => "v",
		'\u{2194}' => "<->",
		'\u{21d0}' => "<=",
		'\u{21d2}' => "=>",
		'\u{21d4}' => "<=>",
		// Check marks and crosses.
		'\u{2713}' | '\u{2714}' => "v",
		'\u{2717}' | '\u{2718}' => "x",
		_ => return None,
	};
	Some(fold)
}

/// Status-like pictographs that carry meaning in tool output; all other emoji
/// pictographs drop instead of burning cells as `?`.
fn emoji_fold(ch: char) -> Option<&'static str> {
	let fold = match ch {
		'✅' | '☑' | '✔' => "[OK]",
		'❌' | '❎' | '✖' => "[FAIL]",
		'⚠' => "[WARN]",
		'🚨' => "[ALERT]",
		'ℹ' => "[INFO]",
		'🐛' => "[BUG]",
		'💥' => "[CRASH]",
		'🔥' => "[HOT]",
		'🔒' => "[LOCK]",
		'🔓' => "[UNLOCK]",
		'📁' | '📂' => "[DIR]",
		'📄' => "[FILE]",
		'📝' => "[NOTE]",
		'🧪' => "[TEST]",
		'⏳' | '⌛' => "[WAIT]",
		'🚀' => "[RUN]",
		_ => return None,
	};
	Some(fold)
}

fn is_ascii_or_latin1(cp: u32) -> bool {
	(0x20..0x7f).contains(&cp) || (0xa0..=0xff).contains(&cp)
}

/// Combining marks the bundled fonts cannot compose; dropped so the base
/// letter prints without the diacritic.
fn is_combining_mark(ch: char) -> bool {
	matches!(ch as u32,
		0x0300..=0x036f
		| 0x1ab0..=0x1aff
		| 0x1dc0..=0x1dff
		| 0x20d0..=0x20ff
		| 0xfe20..=0xfe2f
	)
}

/// Zero-width format characters collapsed before the per-character pass.
fn is_format_char(ch: char) -> bool {
	matches!(ch as u32,
		0x00ad
		| 0x061c
		| 0x06dd
		| 0x070f
		| 0x0890..=0x0891
		| 0x08e2
		| 0x180e
		| 0x200b..=0x200f
		| 0x202a..=0x202e
		| 0x2060..=0x2064
		| 0x2066..=0x206f
		| 0xfeff
		| 0xfff9..=0xfffb
		| 0x110bd
		| 0x110cd
		| 0x13430..=0x1343f
		| 0x1bca0..=0x1bca3
		| 0x1d173..=0x1d17a
		| 0xe0001
		| 0xe0020..=0xe007f
	)
}

fn is_line_break(ch: char) -> bool {
	matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn is_collapsible(ch: char) -> bool {
	ch.is_whitespace() || is_format_char(ch)
}

/// A conservative stand-in for Unicode `Extended_Pictographic`: the ranges
/// that show up in tool output. Folding happens before this check, so
/// meaningful status emoji never reach it.
fn is_emoji_pictograph(ch: char) -> bool {
	matches!(ch as u32,
		0x1f000..=0x1f0ff
		| 0x1f100..=0x1f2ff
		| 0x1f300..=0x1faff
		| 0x2600..=0x27bf
		| 0x2b00..=0x2bff
		| 0xfe0f
	)
}

fn is_unrenderable(ch: char) -> bool {
	ch.is_control() || is_combining_mark(ch)
}

/// Aggressive compatibility fold for code points the explicit tables miss.
/// `image`-side normalization has no NFKD engine (no extra crate), so this
/// covers the common width/ligature forms and leaves the rest to `?`.
fn fold_to_ascii(ch: char) -> Option<String> {
	let cp = ch as u32;
	if (0xff01..=0xff5e).contains(&cp) {
		return char::from_u32(cp - 0xfee0).map(|folded| folded.to_string());
	}
	let folded = match ch {
		'\u{fb00}' => "ff",
		'\u{fb01}' => "fi",
		'\u{fb02}' => "fl",
		'\u{fb03}' => "ffi",
		'\u{fb04}' => "ffl",
		'\u{fb05}' | '\u{fb06}' => "st",
		'\u{2122}' => "TM",
		'\u{2116}' => "No",
		_ => return None,
	};
	Some(folded.to_string())
}

/// Strip ANSI escape sequences before whitespace collapsing.
fn strip_ansi(text: &str) -> Cow<'_, str> {
	if !text.contains('\u{1b}') {
		return Cow::Borrowed(text);
	}
	let mut out = String::with_capacity(text.len());
	let mut chars = text.chars();
	'outer: while let Some(ch) = chars.next() {
		if ch != '\u{1b}' {
			out.push(ch);
			continue;
		}
		match chars.next() {
			Some('[') => {
				for code in chars.by_ref() {
					if ('@'..='~').contains(&code) {
						break;
					}
				}
			},
			Some(']') => {
				// Bound unterminated OSC payloads (window titles, hyperlinks, raw
				// data URLs). Without a cap one stray ESC ] swallows the rest of the
				// archive and turns cleanup into an O(n) scan of the whole history.
				const OSC_LIMIT: usize = 4096;
				let mut terminated = false;
				for _ in 0..OSC_LIMIT {
					let Some(code) = chars.next() else {
						break;
					};
					if code == '\u{7}' {
						terminated = true;
						break;
					}
					if code == '\u{1b}' && chars.next() == Some('\\') {
						terminated = true;
						break;
					}
				}
				if !terminated {
					break 'outer;
				}
			},
			Some('(' | ')' | '#' | '%') => {
				chars.next();
			},
			Some(_) | None => {},
		}
	}
	Cow::Owned(out)
}

/// Collapse whitespace/format runs the way the serializer expects: a run with a
/// line break becomes [`NEWLINE_GLYPH`], a run with real whitespace becomes one
/// space, and a format-only run vanishes.
fn normalized_input_chars(text: &str) -> Vec<char> {
	let stripped = strip_ansi(text);
	let mut out = Vec::with_capacity(stripped.len());
	let mut in_run = false;
	let mut run_has_space = false;
	let mut run_has_break = false;
	for ch in stripped.chars() {
		if is_collapsible(ch) {
			in_run = true;
			if is_line_break(ch) {
				run_has_break = true;
			} else if !is_format_char(ch) {
				run_has_space = true;
			}
			continue;
		}
		if in_run {
			if run_has_break {
				out.push(NEWLINE_GLYPH);
			} else if run_has_space {
				out.push(' ');
			}
			in_run = false;
			run_has_space = false;
			run_has_break = false;
		}
		out.push(ch);
	}
	if in_run {
		if run_has_break {
			out.push(NEWLINE_GLYPH);
		} else if run_has_space {
			out.push(' ');
		}
	}
	trim_edge_chars(out)
}

fn trim_edge_chars(chars: Vec<char>) -> Vec<char> {
	let is_edge = |ch: char| ch == ' ' || ch == NEWLINE_GLYPH;
	let mut start = 0;
	while start < chars.len() && is_edge(chars[start]) {
		start += 1;
	}
	let mut end = chars.len();
	while end > start && is_edge(chars[end - 1]) {
		end -= 1;
	}
	chars[start..end].to_vec()
}

fn collapse_spaces(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	let mut previous_space = false;
	for ch in text.chars() {
		if ch == ' ' {
			if previous_space {
				continue;
			}
			previous_space = true;
		} else {
			previous_space = false;
		}
		out.push(ch);
	}
	let is_edge = |ch: char| ch == ' ' || ch == NEWLINE_GLYPH;
	out.trim_matches(is_edge).to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NormalizedText {
	total_graphics: usize,
	fallback_count: usize,
}

/// Prepare text for printing: strip ANSI escape sequences, collapse horizontal
/// whitespace runs, fold unsupported symbols (including box drawing to ASCII),
/// preserve Unicode glyphs the selected font can render, and drop decorative
/// emoji instead of printing `?`.
#[must_use]
pub fn normalize(text: &str, font: FontName) -> String {
	normalize_with_stats(text, font).0
}

fn normalize_with_stats(text: &str, font: FontName) -> (String, NormalizedText) {
	let table = font.font();
	let chars = normalized_input_chars(text);
	let mut out = String::with_capacity(text.len());
	let mut total_graphics = 0usize;
	let mut fallback_count = 0usize;

	for ch in chars {
		let cp = ch as u32;
		if is_ascii_or_latin1(cp) {
			out.push(ch);
			total_graphics += 1;
			continue;
		}
		if matches!(ch, DIM_ON | DIM_OFF | NEWLINE_GLYPH) {
			out.push(ch);
			continue;
		}
		if let Some(fold) = emoji_fold(ch) {
			out.push_str(fold);
			total_graphics += 1;
			continue;
		}
		if let Some(fold) = char_fold(ch) {
			out.push_str(fold);
			total_graphics += 1;
			continue;
		}
		if (0x2500..=0x257f).contains(&cp) {
			out.push_str(match cp {
				0x2502 | 0x2503 => "|",
				0x2500 | 0x2501 => "-",
				_ => "+",
			});
			total_graphics += 1;
			continue;
		}
		if table.has_glyph(cp) {
			out.push(ch);
			total_graphics += 1;
			continue;
		}
		if let Some(folded) = fold_to_ascii(ch) {
			out.push_str(&folded);
			total_graphics += 1;
			continue;
		}
		if is_emoji_pictograph(ch) || is_unrenderable(ch) {
			continue;
		}
		out.push('?');
		total_graphics += 1;
		fallback_count += 1;
	}

	(collapse_spaces(&out), NormalizedText { total_graphics, fallback_count })
}

/// Result of [`scan_renderability`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Renderability {
	/// Safe when at most 5% of graphic characters fall back to `?`.
	pub is_safe: bool,
	pub unrenderable_ratio: f64,
}

/// Scan text with the same font-aware path as [`normalize`]; unsafe means more
/// than 5% of graphic characters would hit the `?` fallback.
#[must_use]
pub fn scan_renderability(text: &str, font: FontName) -> Renderability {
	let (_, stats) = normalize_with_stats(text, font);
	let unrenderable_ratio = if stats.total_graphics > 0 {
		stats.fallback_count as f64 / stats.total_graphics as f64
	} else {
		0.0
	};
	Renderability { is_safe: unrenderable_ratio <= 0.05, unrenderable_ratio }
}

// ============================================================================
// Stopword dimming
// ============================================================================

/// High-frequency function words a reader can reconstruct from context; the
/// dim shapes render them in light gray so content words carry the contrast.
const STOPWORDS: &[&str] = &[
	"the", "a", "an", "and", "or", "of", "to", "in", "on", "at", "as", "is", "are", "was", "were",
	"be", "been", "by", "for", "with", "that", "this", "it", "its", "from", "had", "has", "have",
	"not", "but", "he", "she", "his", "her", "they", "their", "them", "which", "also", "who",
	"whom", "when", "where", "while", "will", "would", "could", "should", "there", "then", "than",
	"into", "over", "under", "about", "after", "before", "between", "during", "each", "such",
	"these", "those", "some", "most", "more", "other", "only", "same", "so",
];

fn is_alpha(ch: char) -> bool {
	ch.is_ascii_alphabetic()
		|| ('\u{c0}'..='\u{d6}').contains(&ch)
		|| ('\u{d8}'..='\u{f6}').contains(&ch)
		|| ('\u{f8}'..='\u{ff}').contains(&ch)
}

/// Wrap each maximal alphabetic run that is a stopword in [`DIM_ON`] /
/// [`DIM_OFF`] so it prints in dim gray ink. Spans that are already dim pass
/// through untouched. Markers are zero-width, so the visible glyph count is
/// unchanged.
#[must_use]
pub fn dim_stopwords(text: &str) -> String {
	let chars: Vec<char> = text.chars().collect();
	let mut out = String::with_capacity(text.len());
	let mut dim = false;
	let mut index = 0;
	while index < chars.len() {
		let ch = chars[index];
		if ch == DIM_ON {
			dim = true;
			out.push(ch);
			index += 1;
			continue;
		}
		if ch == DIM_OFF {
			dim = false;
			out.push(ch);
			index += 1;
			continue;
		}
		if dim || !is_alpha(ch) {
			out.push(ch);
			index += 1;
			continue;
		}
		let start = index;
		while index < chars.len() && is_alpha(chars[index]) {
			index += 1;
		}
		let word: String = chars[start..index].iter().collect();
		if STOPWORDS.contains(&word.to_lowercase().as_str()) {
			out.push(DIM_ON);
			out.push_str(&word);
			out.push(DIM_OFF);
		} else {
			out.push_str(&word);
		}
	}
	out
}

// ============================================================================
// Layout helpers
// ============================================================================

/// Character-cell length of `text` (dim toggles are zero-width).
fn cell_length(text: &str) -> usize {
	text
		.chars()
		.filter(|ch| !matches!(*ch, DIM_ON | DIM_OFF))
		.count()
}

/// Longest prefix of `text` that fits `width` cells (at least one char).
fn slice_cells(text: &str, width: usize) -> String {
	let mut cells = 0usize;
	let mut out = String::new();
	let mut placed = false;
	for ch in text.chars() {
		let units = usize::from(!matches!(ch, DIM_ON | DIM_OFF));
		if placed && cells + units > width {
			break;
		}
		out.push(ch);
		cells += units;
		if units > 0 {
			placed = true;
		}
	}
	out
}

/// Greedy word-wrap, no mid-word breaks (hard split only for width+ words).
/// Zero-width dim markers are preserved but consume no cells.
#[must_use]
pub fn wrap(text: &str, width: usize) -> Vec<String> {
	if width == 0 {
		return Vec::new();
	}
	let mut lines = Vec::new();
	let mut current = String::new();
	let mut current_cells = 0usize;
	for token in text.split_whitespace() {
		let mut word = token.to_string();
		let mut word_cells = cell_length(&word);
		while word_cells > width {
			if !current.is_empty() {
				lines.push(std::mem::take(&mut current));
				current_cells = 0;
			}
			let head = slice_cells(&word, width);
			let head_chars = head.chars().count();
			lines.push(head);
			word = word.chars().skip(head_chars).collect();
			word_cells = cell_length(&word);
		}
		if current.is_empty() {
			current = word;
			current_cells = word_cells;
		} else if current_cells + 1 + word_cells <= width {
			current.push(' ');
			current.push_str(&word);
			current_cells += 1 + word_cells;
		} else {
			lines.push(std::mem::take(&mut current));
			current = word;
			current_cells = word_cells;
		}
	}
	if !current.is_empty() {
		lines.push(current);
	}
	lines
}

/// Split pre-normalized text into pages that each fill at most `capacity`
/// grid cells. Pages are contiguous substrings, so each renders independently
/// starting at cell 0.
#[must_use]
pub fn paginate_cells(text: &str, capacity: usize) -> Vec<&str> {
	if capacity == 0 {
		return Vec::new();
	}
	let mut pages = Vec::new();
	let mut start = 0usize;
	let mut cells = 0usize;
	let mut has_cell = false;
	for (index, ch) in text.char_indices() {
		if matches!(ch, DIM_ON | DIM_OFF) {
			continue;
		}
		if has_cell && cells + 1 > capacity {
			pages.push(&text[start..index]);
			start = index;
			cells = 0;
		}
		cells += 1;
		has_cell = true;
	}
	if has_cell {
		pages.push(&text[start..]);
	}
	pages
}

fn doc_pages(normalized: &str, geometry: &Geometry) -> Vec<String> {
	let per_page = 2 * geometry.rows;
	if per_page == 0 {
		return Vec::new();
	}
	let lines = wrap(normalized, geometry.cols);
	lines
		.chunks(per_page)
		.map(|chunk| chunk.join("\n"))
		.collect()
}

/// Frame grid geometry shared with the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
	/// Characters per row (per-column line width on doc frames).
	pub cols: usize,
	pub rows: usize,
	/// Characters that fit one frame (nominal upper bound on doc shapes).
	pub capacity: usize,
}

/// Grid geometry for `shape` at `size` pixels.
#[must_use]
pub fn geometry(shape: &Shape, size: u32) -> Geometry {
	let grid_cols = (size / shape.cell_width.max(1)) as usize;
	let rows = (size / shape.cell_height.max(1) / shape.line_repeat.max(1)) as usize;
	if shape.columns == 2 {
		let cols = grid_cols.saturating_sub(DOC_GUTTER) / 2;
		Geometry { cols, rows, capacity: 2 * cols * rows }
	} else {
		Geometry { cols: grid_cols, rows, capacity: grid_cols * rows }
	}
}

/// Frames needed to hold `text` at `shape`'s own frame size, without rendering.
#[must_use]
pub fn frames(text: &str, shape: &Shape) -> usize {
	let geometry = geometry(shape, shape.frame_size);
	if geometry.capacity == 0 {
		return 0;
	}
	let normalized = normalize(text, shape.font);
	if shape.columns == 2 {
		wrap(&normalized, geometry.cols)
			.len()
			.div_ceil(2 * geometry.rows)
	} else {
		paginate_cells(&normalized, geometry.capacity).len()
	}
}

fn used_rows(text: &str, grid: &Grid, doc: bool) -> usize {
	let rows = if doc {
		text.split('\n').count()
	} else {
		let cursor = text
			.chars()
			.filter(|ch| !matches!(*ch, DIM_ON | DIM_OFF))
			.count();
		cursor.div_ceil(grid.cols)
	};
	rows.clamp(1, grid.rows)
}

fn rendered_chars(text: &str, columns: u32, geometry: &Geometry) -> usize {
	if columns == 2 {
		let mut visible = text.chars().count();
		visible -= text
			.chars()
			.filter(|ch| matches!(*ch, DIM_ON | DIM_OFF | '\n'))
			.count();
		visible.min(geometry.capacity)
	} else {
		let mut cells = 0usize;
		for ch in text.chars() {
			if matches!(ch, DIM_ON | DIM_OFF) {
				continue;
			}
			if cells >= geometry.capacity {
				break;
			}
			cells += 1;
		}
		cells
	}
}

// ============================================================================
// Rasterization
// ============================================================================

/// Frame grid geometry used while rasterizing.
#[derive(Clone, Copy)]
struct Grid {
	cols: usize,
	rows: usize,
	repeat: usize,
	/// Cell advance (x) in pixels.
	cell_w: usize,
	/// Cell pitch (y) in pixels.
	cell_h: usize,
}

/// Paint the pale highlight bands behind line copies after the first.
fn fill_repeat_bands(pixels: &mut [u8], width: usize, height: usize, grid: &Grid) {
	if grid.repeat <= 1 {
		return;
	}
	for row in 0..grid.rows {
		for copy in 1..grid.repeat {
			let band_top = (row * grid.repeat + copy) * grid.cell_h;
			for y in band_top..(band_top + grid.cell_h).min(height) {
				pixels[y * width..y * width + width].fill(BG_REPEAT);
			}
		}
	}
}

/// Blit one glyph's bitmask rows at (`left`, `top`), clipped to the canvas.
fn blit_glyph(
	pixels: &mut [u8],
	width: usize,
	height: usize,
	glyph: &Glyph,
	left: i32,
	top: i32,
	ink: u8,
) {
	for (row, &bits) in glyph.rows.iter().enumerate() {
		if bits == 0 {
			continue;
		}
		let y = top + row as i32;
		if y < 0 || y >= height as i32 {
			continue;
		}
		let row_base = y as usize * width;
		for bit in 0..glyph.w {
			if bits & (0x80u8 >> bit) != 0 {
				let x = left + i32::from(bit);
				if x >= 0 && (x as usize) < width {
					pixels[row_base + x as usize] = ink;
				}
			}
		}
	}
}

/// Fill one cell box (every repeat copy) with solid ink, clipped to canvas.
fn fill_cell(
	pixels: &mut [u8],
	width: usize,
	height: usize,
	grid: &Grid,
	x_origin: usize,
	row: usize,
	ink: u8,
) {
	let x0 = x_origin.min(width);
	let x1 = (x_origin + grid.cell_w).min(width);
	if x0 >= x1 {
		return;
	}
	for copy in 0..grid.repeat {
		let top = (row * grid.repeat + copy) * grid.cell_h;
		for y in top..(top + grid.cell_h).min(height) {
			pixels[y * width + x0..y * width + x1].fill(ink);
		}
	}
}

fn sentence_ink(sentence: usize) -> u8 {
	(1 + sentence % INK_COLORS) as u8
}

/// Rasterize `text` onto a `width` x `height` palette-indexed bitmap on the
/// grid's cell box, row-major with no word wrap. Glyphs keep their natural size
/// with the baseline at the font's ascent from the cell top, so a cell taller
/// than the font pads below the baseline (the "8on16" shapes). Each text line
/// is printed `grid.repeat` times; copies after the first sit on the highlight
/// band. Ink cycles through six hues at sentence boundaries (terminator in
/// `.!?` followed by a space or full block) unless `black_ink` pins it to
/// black; `U+000E`/`U+000F` toggle dim gray ink without occupying a cell, and
/// dim wins over both variants. `U+2588` fills its whole cell with pitch-black
/// ink, ignoring hue and dim state. Characters beyond `cols * rows` are
/// ignored.
fn render_bitmap(
	text: &str,
	width: usize,
	height: usize,
	font: &Font,
	grid: &Grid,
	black_ink: bool,
) -> Vec<u8> {
	let mut pixels = vec![0u8; width * height]; // 0 = white background
	let capacity = grid.cols * grid.rows;
	if capacity == 0 {
		return pixels;
	}
	fill_repeat_bands(&mut pixels, width, height, grid);
	let codes: Vec<u32> = text.chars().map(|ch| ch as u32).collect();
	let mut sentence = 0usize;
	let mut dim = false;
	let mut cursor = 0usize;
	for (index, &code) in codes.iter().enumerate() {
		if cursor >= capacity {
			break;
		}
		match code {
			code if code == DIM_ON as u32 => {
				dim = true;
				continue;
			},
			code if code == DIM_OFF as u32 => {
				dim = false;
				continue;
			},
			_ => {},
		}
		let ink = if dim {
			INK_DIM
		} else if black_ink {
			INK_BLACK
		} else {
			sentence_ink(sentence)
		};
		if matches!(code, 0x2e | 0x21 | 0x3f)
			&& matches!(codes.get(index + 1), Some(&(0x20 | FULL_BLOCK)))
		{
			sentence += 1;
		}
		let at = cursor;
		cursor += 1;
		if at >= capacity {
			break;
		}
		let row = at / grid.cols;
		let col = at - row * grid.cols;
		if code == FULL_BLOCK {
			fill_cell(&mut pixels, width, height, grid, col * grid.cell_w, row, INK_BLACK);
			continue;
		}
		if let Some(glyph) = font.glyphs.get(&code) {
			if glyph.rows.is_empty() {
				continue;
			}
			let left = (col * grid.cell_w) as i32 + glyph.xoff;
			for copy in 0..grid.repeat {
				let cell_top = ((row * grid.repeat + copy) * grid.cell_h) as i32;
				let top = cell_top + font.ascent - glyph.h - glyph.yoff;
				blit_glyph(&mut pixels, width, height, glyph, left, top, ink);
			}
		}
	}
	pixels
}

/// Rasterize pre-wrapped text as a two-column "doc" page onto a `width` x
/// `height` palette-indexed bitmap. Input splits on `'\n'` (zero-width): line
/// `li` lands at column `li / rows`, row `li % rows`; each column is
/// `(cols - GUTTER) / 2` cells wide, the second starts `col_w + GUTTER` cells
/// in, and no rule is drawn between them. Lines longer than the column width
/// are clipped (the caller pre-wraps; clipping is the overflow guard) and lines
/// past the second column are ignored. Sentence hues advance on a terminator in
/// `.!?` followed by a space, newline, *or* full block; dim toggles, repeat
/// bands, and the `U+2588` black cell fill behave exactly as in the grid
/// renderer.
fn render_doc_bitmap(
	text: &str,
	width: usize,
	height: usize,
	font: &Font,
	grid: &Grid,
	black_ink: bool,
) -> Vec<u8> {
	let mut pixels = vec![0u8; width * height]; // 0 = white background
	let col_w = grid.cols.saturating_sub(DOC_GUTTER) / 2;
	if col_w == 0 || grid.rows == 0 {
		return pixels;
	}
	fill_repeat_bands(&mut pixels, width, height, grid);
	let codes: Vec<u32> = text.chars().map(|ch| ch as u32).collect();
	let mut sentence = 0usize;
	let mut dim = false;
	let mut line = 0usize;
	let mut col = 0usize;
	for (index, &code) in codes.iter().enumerate() {
		match code {
			code if code == DIM_ON as u32 => {
				dim = true;
				continue;
			},
			code if code == DIM_OFF as u32 => {
				dim = false;
				continue;
			},
			0x0a => {
				line += 1;
				col = 0;
				if line >= grid.rows * 2 {
					break; // past the second column; the caller paginates
				}
				continue;
			},
			_ => {},
		}
		let ink = if dim {
			INK_DIM
		} else if black_ink {
			INK_BLACK
		} else {
			sentence_ink(sentence)
		};
		if matches!(code, 0x2e | 0x21 | 0x3f)
			&& matches!(codes.get(index + 1), Some(&(0x20 | 0x0a | FULL_BLOCK)))
		{
			sentence += 1;
		}
		let cell = col;
		col += 1;
		if cell >= col_w {
			continue; // clip past the column width
		}
		let column = line / grid.rows;
		let row = line - column * grid.rows;
		let x_origin = column * (col_w + DOC_GUTTER) * grid.cell_w;
		if code == FULL_BLOCK {
			fill_cell(&mut pixels, width, height, grid, x_origin + cell * grid.cell_w, row, INK_BLACK);
			continue;
		}
		if let Some(glyph) = font.glyphs.get(&code) {
			if glyph.rows.is_empty() {
				continue;
			}
			let left = (x_origin + cell * grid.cell_w) as i32 + glyph.xoff;
			for copy in 0..grid.repeat {
				let cell_top = ((row * grid.repeat + copy) * grid.cell_h) as i32;
				let top = cell_top + font.ascent - glyph.h - glyph.yoff;
				blit_glyph(&mut pixels, width, height, glyph, left, top, ink);
			}
		}
	}
	pixels
}

fn render_indices(
	text: &str,
	width: usize,
	height: usize,
	font: &Font,
	grid: &Grid,
	doc: bool,
	black_ink: bool,
) -> Vec<u8> {
	if doc {
		render_doc_bitmap(text, width, height, font, grid, black_ink)
	} else {
		render_bitmap(text, width, height, font, grid, black_ink)
	}
}

// ============================================================================
// Lanczos3 resampling (stretch shapes)
// ============================================================================

fn lanczos3(x: f32) -> f32 {
	let x = x.abs();
	if x < 1e-6 {
		return 1.0;
	}
	if x >= 3.0 {
		return 0.0;
	}
	let pix = PI * x;
	(pix.sin() / pix) * ((pix / 3.0).sin() / (pix / 3.0))
}

/// Per-output-pixel kernel contributions for one axis, PIL-convention
/// (`center = (i + 0.5) * scale`, kernel stretched by `max(scale, 1)`,
/// weights normalized).
fn contributions(src_len: usize, dst_len: usize) -> Vec<(usize, Vec<f32>)> {
	let scale = src_len as f32 / dst_len as f32;
	let filter_scale = scale.max(1.0);
	let support = 3.0 * filter_scale;
	let mut out = Vec::with_capacity(dst_len);
	for index in 0..dst_len {
		let center = (index as f32 + 0.5) * scale;
		let begin = ((center - support) as isize).max(0) as usize;
		let end = ((center + support).ceil() as usize).min(src_len);
		let mut weights = Vec::with_capacity(end.saturating_sub(begin));
		let mut total = 0.0f32;
		for source in begin..end {
			let weight = lanczos3((source as f32 + 0.5 - center) / filter_scale);
			weights.push(weight);
			total += weight;
		}
		if total != 0.0 {
			for weight in &mut weights {
				*weight /= total;
			}
		}
		out.push((begin, weights));
	}
	out
}

/// Separable Lanczos3 resize of an interleaved f32 buffer with `channels`
/// components per pixel (1 = grayscale, 3 = RGB).
fn resize(
	source: &[f32],
	source_width: usize,
	source_height: usize,
	target_width: usize,
	target_height: usize,
	channels: usize,
) -> Vec<f32> {
	let horizontal = contributions(source_width, target_width);
	let mut temporary = vec![0f32; target_width * source_height * channels];
	for y in 0..source_height {
		let source_row = &source[y * source_width * channels..(y + 1) * source_width * channels];
		let destination_row =
			&mut temporary[y * target_width * channels..(y + 1) * target_width * channels];
		for (x, (begin, weights)) in horizontal.iter().enumerate() {
			let mut accumulator = [0f32; 3];
			for (offset, &weight) in weights.iter().enumerate() {
				let source_offset = (begin + offset) * channels;
				for channel in 0..channels {
					accumulator[channel] =
						source_row[source_offset + channel].mul_add(weight, accumulator[channel]);
				}
			}
			destination_row[x * channels..(x + 1) * channels]
				.copy_from_slice(&accumulator[..channels]);
		}
	}
	let vertical = contributions(source_height, target_height);
	let mut out = vec![0f32; target_width * target_height * channels];
	for (y, (begin, weights)) in vertical.iter().enumerate() {
		let destination_row =
			&mut out[y * target_width * channels..(y + 1) * target_width * channels];
		for (offset, &weight) in weights.iter().enumerate() {
			let source_row = &temporary[(begin + offset) * target_width * channels
				..(begin + offset + 1) * target_width * channels];
			for (destination, &source) in destination_row.iter_mut().zip(source_row) {
				*destination = source.mul_add(weight, *destination);
			}
		}
	}
	out
}

// ============================================================================
// PNG encoding
// ============================================================================

fn encode_png(
	pixels: &[u8],
	width: usize,
	height: usize,
	color: ColorType,
) -> Result<Vec<u8>, SnapcompactError> {
	let mut out = Vec::new();
	PngEncoder::new(&mut out)
		.write_image(pixels, width as u32, height as u32, color.into())
		.map_err(|error| SnapcompactError::Encode(error.to_string()))?;
	Ok(out)
}

/// Encode palette indices as an 8-bit grayscale PNG (`bw` shapes).
fn encode_l8(pixels: &[u8], width: usize, height: usize) -> Result<Vec<u8>, SnapcompactError> {
	let gray: Vec<u8> = pixels
		.iter()
		.map(|&index| L8_INDEX[index as usize])
		.collect();
	encode_png(&gray, width, height, ColorType::L8)
}

/// Encode palette indices as an RGB8 PNG (`sent` shapes).
fn encode_rgb(pixels: &[u8], width: usize, height: usize) -> Result<Vec<u8>, SnapcompactError> {
	let mut rgb = Vec::with_capacity(pixels.len() * 3);
	for &index in pixels {
		let [red, green, blue] = PALETTE[index as usize];
		rgb.extend_from_slice(&[red, green, blue]);
	}
	encode_png(&rgb, width, height, ColorType::Rgb8)
}

// ============================================================================
// Message serialization for the archive
// ============================================================================

/// Default per-tool-result character cap in serialized history.
pub const TOOL_RESULT_MAX_CHARS: usize = 2000;

/// Default per-argument-value cap inside serialized tool calls.
pub const TOOL_ARG_MAX_CHARS: usize = 500;

/// Default character cap across one tool call's full serialized argument list.
pub const TOOL_CALL_MAX_CHARS: usize = 2000;

/// Default fraction of a truncation budget spent on the head; the remainder
/// keeps the tail, where command errors and test failures usually land.
pub const TRUNCATE_HEAD_RATIO: f64 = 0.6;

/// Character budgets applied while serializing discarded history for frame
/// rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SerializeOptions {
	/// Per-tool-result cap.
	pub tool_result_max_chars: usize,
	/// Per-argument-value cap.
	pub tool_arg_max_chars: usize,
	/// Whole-argument-list cap per call.
	pub tool_call_max_chars: usize,
	/// Head share of each truncation budget, clamped to `[0, 1]`.
	pub truncate_head_ratio: f64,
	/// Print tool-result text in dim gray ink so archived conversation reads
	/// louder than archived tool noise.
	pub dim_tool_results: bool,
	/// Serialize assistant reasoning as `¶think:` sections. Callers archiving
	/// for a Claude/Anthropic-dialect model should leave this `false`: frames are
	/// replayed as text into every later request, and reasoning rendered back to
	/// Claude trips its `reasoning_extraction` classifier (issue #6093).
	pub include_thinking: bool,
}

impl Default for SerializeOptions {
	fn default() -> Self {
		Self {
			tool_result_max_chars: TOOL_RESULT_MAX_CHARS,
			tool_arg_max_chars: TOOL_ARG_MAX_CHARS,
			tool_call_max_chars: TOOL_CALL_MAX_CHARS,
			truncate_head_ratio: TRUNCATE_HEAD_RATIO,
			dim_tool_results: true,
			include_thinking: true,
		}
	}
}

/// Strip stray ink toggles from raw content so it cannot forge dim spans.
fn strip_dim_markers(text: &str) -> String {
	text
		.chars()
		.filter(|ch| !matches!(*ch, DIM_ON | DIM_OFF))
		.collect()
}

/// Replace inline base64 data URLs with a compact metadata placeholder.
///
/// A char cap that slices inside a base64 payload leaves an image reference the
/// provider rejects as invalid input, and that broken text persists in every
/// later archive. Elide the whole atom before truncating so no cap can split it.
fn elide_data_urls(text: &str) -> String {
	if !text.to_ascii_lowercase().contains(";base64,") {
		return text.to_string();
	}
	let lower = text.to_ascii_lowercase();
	let mut out = String::with_capacity(text.len());
	let mut cursor = 0usize;
	let mut search = 0usize;
	while let Some(relative) = lower[search..].find(";base64,") {
		let marker = search + relative;
		let Some(data_at) = lower[..marker].rfind("data:") else {
			search = marker + 8;
			continue;
		};
		if data_at < cursor {
			search = marker + 8;
			continue;
		}
		let payload_start = marker + 8;
		let mut end = payload_start;
		for (offset, ch) in text[payload_start..].char_indices() {
			if ch.is_whitespace() || matches!(ch, '"' | '\'' | ')' | ']' | '>' | '<' | '`') {
				break;
			}
			end = payload_start + offset + ch.len_utf8();
		}
		let mime = &text[data_at + 5..marker];
		out.push_str(&text[cursor..data_at]);
		out.push_str(&format!("[data URL omitted: {mime}, {} base64 chars]", end - payload_start));
		cursor = end;
		search = end;
	}
	out.push_str(&text[cursor..]);
	out
}

/// Keep the head and tail of `text`, eliding the middle beyond `max_chars`.
fn truncate_for_summary(text: &str, max_chars: usize, head_ratio: f64) -> String {
	let length = text.chars().count();
	if length <= max_chars {
		return text.to_string();
	}
	let ratio = head_ratio.clamp(0.0, 1.0);
	let head_chars = ((max_chars as f64 * ratio).round() as usize).min(max_chars);
	let tail_chars = max_chars - head_chars;
	let elided = length - max_chars;
	let head: String = text.chars().take(head_chars).collect();
	let tail: String = if tail_chars == 0 {
		String::new()
	} else {
		text.chars().skip(length - tail_chars).collect()
	};
	format!("{head} […{elided}ch elided…] {tail}")
}

fn message_text(message: &Message) -> String {
	if !message.content.trim().is_empty() {
		message.content.clone()
	} else if message.has_image() {
		"[image]".to_string()
	} else {
		String::new()
	}
}

fn tool_result_text(message: &Message) -> String {
	if !message.content.trim().is_empty() {
		message.content.clone()
	} else if message.has_image() {
		"[image]".to_string()
	} else {
		String::new()
	}
}

/// Accumulates `¶scope:` sections, merging consecutive same-scope content.
struct Sections {
	parts: Vec<String>,
	last_prefix: Option<&'static str>,
}

impl Sections {
	fn new() -> Self {
		Self { parts: Vec::new(), last_prefix: None }
	}

	fn push(&mut self, prefix: &'static str, content: &str) {
		if self.last_prefix == Some(prefix)
			&& let Some(last) = self.parts.last_mut()
		{
			let separator = if last.ends_with('\n') || content.starts_with('\n') {
				""
			} else {
				"\n"
			};
			last.push_str(separator);
			last.push_str(content);
			return;
		}
		self.parts.push(format!("{prefix}{content}"));
		self.last_prefix = Some(prefix);
	}

	fn finish(self) -> String {
		self.parts.join("\n\n")
	}
}

fn result_block(raw_text: &str, options: &SerializeOptions) -> String {
	let healed = elide_data_urls(&strip_dim_markers(raw_text));
	let body =
		truncate_for_summary(&healed, options.tool_result_max_chars, options.truncate_head_ratio);
	if options.dim_tool_results {
		format!("<out>\n{DIM_ON}{body}{DIM_OFF}\n</out>")
	} else {
		format!("<out>\n{body}\n</out>")
	}
}

fn serialize_call(
	call: &crate::state::ToolCall,
	result: Option<&str>,
	options: &SerializeOptions,
) -> String {
	let mut intent = String::new();
	let mut argument_text = String::new();
	if let Some(object) = call.arguments.as_object() {
		if let Some(raw_intent) = object.get("i").and_then(serde_json::Value::as_str) {
			intent = strip_dim_markers(raw_intent)
				.split_whitespace()
				.collect::<Vec<_>>()
				.join(" ");
		}
		let arguments: Vec<String> = object
			.iter()
			.filter(|(key, _)| key.as_str() != "i")
			.map(|(key, value)| {
				let value = truncate_for_summary(
					&elide_data_urls(&value.to_string()),
					options.tool_arg_max_chars,
					options.truncate_head_ratio,
				);
				format!("{key}={value}")
			})
			.collect();
		argument_text = truncate_for_summary(
			&arguments.join(", "),
			options.tool_call_max_chars,
			options.truncate_head_ratio,
		);
	}
	let mut first_line = format!("{}({argument_text})", call.name);
	if !intent.is_empty() {
		first_line.push_str("//");
		first_line.push_str(&intent);
	}
	match result {
		Some(result) => format!("{first_line}\n{}", result_block(result, options)),
		None => first_line,
	}
}

fn push_tool_call(
	sections: &mut Sections,
	call: &crate::state::ToolCall,
	results: &HashMap<String, String>,
	merged: &mut std::collections::HashSet<String>,
	options: &SerializeOptions,
) {
	let result = results.get(&call.id);
	if result.is_some() {
		merged.insert(call.id.clone());
	}
	sections.push("¶call:", &serialize_call(call, result.map(String::as_str), options));
}

/// Serialize discarded conversation into the plain-text transcript that frame
/// rendering reproduces. Scope markers mirror the donor: `¶user:`, `¶think:`,
/// `¶ai:`, `¶call:`; tool results merge into their originating call inside an
/// `<out>` block (dimmed by default) and orphan results render standalone.
///
/// Leading system prompts are the caller's responsibility: this function is
/// meant for the archiveable body, so callers that include them would image the
/// re-injected prompt.
#[must_use]
pub fn serialize_messages(messages: &[Message], options: &SerializeOptions) -> String {
	let mut results = HashMap::new();
	for message in messages {
		if message.role != Role::Tool {
			continue;
		}
		let text = tool_result_text(message);
		if !text.is_empty() {
			results.insert(message.tool_call_id.clone().unwrap_or_default(), text);
		}
	}
	let mut merged = std::collections::HashSet::new();
	let mut sections = Sections::new();
	for message in messages {
		match message.role {
			Role::User | Role::Developer | Role::System => {
				let text = strip_dim_markers(&message_text(message));
				if !text.trim().is_empty() {
					sections.push("¶user:", &text);
				}
			},
			Role::Assistant => {
				let mut thinking = Vec::new();
				let mut text = Vec::new();
				let mut part_calls = false;
				if message.parts.is_empty() {
					if !message.content.trim().is_empty() {
						text.push(strip_dim_markers(&message.content));
					}
				} else {
					for part in &message.parts {
						match part {
							ContentPart::Text { text: block } => {
								let block = strip_dim_markers(block);
								if !block.trim().is_empty() {
									text.push(block);
								}
							},
							ContentPart::Thinking { thinking: block, .. } => {
								if options.include_thinking {
									let block = strip_dim_markers(block);
									if !block.trim().is_empty() {
										thinking.push(block);
									}
								}
							},
							ContentPart::ToolCall { id, name, arguments } => {
								part_calls = true;
								if !thinking.is_empty() {
									sections.push("¶think:", &thinking.join("\n"));
									thinking.clear();
								}
								if !text.is_empty() {
									sections.push("¶ai:", &text.join("\n"));
									text.clear();
								}
								let call = crate::state::ToolCall {
									id: id.clone(),
									name: name.clone(),
									arguments: arguments.clone(),
								};
								push_tool_call(&mut sections, &call, &results, &mut merged, options);
							},
							ContentPart::RedactedThinking { .. } | ContentPart::Image { .. } => {},
						}
					}
				}
				if !thinking.is_empty() {
					sections.push("¶think:", &thinking.join("\n"));
				}
				if !text.is_empty() {
					sections.push("¶ai:", &text.join("\n"));
				}
				if !part_calls {
					for call in &message.tool_calls {
						push_tool_call(&mut sections, call, &results, &mut merged, options);
					}
				}
			},
			Role::Tool => {
				let Some(id) = message.tool_call_id.as_deref() else {
					continue;
				};
				if merged.contains(id) {
					continue;
				}
				if let Some(text) = results.get(id) {
					sections.push("¶call:", &format!("\n{}", result_block(text, options)));
				}
			},
		}
	}
	sections.finish()
}

// ============================================================================
// Archive caption and bounded rendering
// ============================================================================

/// Reading instructions attached above an archive's image frames.
///
/// Mirrors the donor summary prompt: scope markers, page order, and the
/// shape-specific reading rules, without the file list the summary path adds.
#[must_use]
pub fn archive_caption(shape: &Shape, frame_count: usize, truncated_chars: usize) -> String {
	let mut out = String::from(
		"Resume prior conversation. Earlier turns archived under HISTORY below, oldest→newest. Read \
		 HISTORY fully; continue the live conversation following it.\n\nArchived transcript scopes:\n\
		 - `¶user:`, `¶think:`, `¶ai:`, `¶call:`: user, assistant reasoning, assistant reply, tool \
		 call.\n- Unprefixed following lines: current scope. Consecutive same-kind blocks omit \
		 repeated prefix.\n- Tool call: `¶call:name(args)//intent`; trailing `//intent` optional. \
		 `<out>…</out>`: tool output.\n\nReading HISTORY:\n- Plain text: verbatim transcript; rely \
		 on it exactly.\n",
	);
	if frame_count > 0 {
		out.push_str(
			"- Some middle sections: images, not text. Each image: one page of that transcript, in \
			 reading order between marked delimiters. Solid black cell: newline; runs of spaces \
			 collapse to one.\n",
		);
		let geometry = geometry(shape, shape.frame_size);
		if shape.columns == 2 {
			out.push_str(&format!(
				"  - Frame: two side-by-side columns, each {} characters wide, up to {} rows tall; \
				 read left top→bottom, then right.\n",
				geometry.cols, geometry.rows
			));
		} else {
			out.push_str(&format!(
				"  - Frame: one grid {} characters wide, up to {} rows tall; read left→right, \
				 top→bottom. No word wrap; words may break across rows.\n",
				geometry.cols, geometry.rows
			));
		}
		if shape.ink == InkVariant::Sent {
			out.push_str("  - Ink: six colors, one per sentence.\n");
		}
		if shape.stopword_dim {
			out.push_str("  - Function words: dim gray; content words: full ink.\n");
		}
		if shape.line_repeat > 1 {
			out.push_str(
				"  - Each line printed twice (white, then pale-yellow band); copies identical.\n",
			);
		}
	}
	if truncated_chars > 0 {
		out.push_str(&format!(
			"- About {truncated_chars} characters of older middle history dropped to fit archive \
			 budget.\n"
		));
	}
	out.push_str(
		"- If an exact earlier detail matters and a section is unclear, re-derive from workspace \
		 (re-read files, re-run commands), rather than guess.\n\nHISTORY\n===================\n",
	);
	out
}

/// Paginate normalized text and carry an open dim span across every page
/// boundary, for grid and doc layouts alike.
fn page_texts(normalized: &str, geometry: &Geometry, shape: &Shape) -> Vec<String> {
	let pages: Vec<String> = if shape.columns == 2 {
		doc_pages(normalized, geometry)
	} else {
		paginate_cells(normalized, geometry.capacity)
			.into_iter()
			.map(|page| page.to_string())
			.collect()
	};
	let mut dim_open = false;
	pages
		.into_iter()
		.map(|page| {
			let page = if dim_open {
				format!("{DIM_ON}{page}")
			} else {
				page
			};
			dim_open = page.rfind(DIM_ON) > page.rfind(DIM_OFF);
			if shape.stopword_dim {
				dim_stopwords(&page)
			} else {
				page
			}
		})
		.collect()
}

/// Render at most `max_frames` pages whose raw PNG bytes fit `max_bytes`.
///
/// Pagination and per-page finishing match [`render_pages`]. Under either cap
/// the chronological head and the newest pages before the retained suffix stay
/// pinned; the oldest middle is dropped. At least one frame is returned when
/// the text has content (the newest frame survives an oversized bill so the
/// caller can price and reject the archive).
pub fn render_pages_limited(
	text: &str,
	shape: &Shape,
	max_frames: usize,
	max_bytes: usize,
) -> Result<Vec<RenderedFrame>, SnapcompactError> {
	if max_frames == 0 {
		return Ok(Vec::new());
	}
	let geometry = geometry(shape, shape.frame_size);
	if geometry.capacity == 0 || geometry.cols == 0 || geometry.rows == 0 {
		return Ok(Vec::new());
	}
	let normalized = normalize(text, shape.font);
	let pages = page_texts(&normalized, &geometry, shape);
	// Keep the chronological head and the newest pages immediately before the
	// retained text suffix; the oldest middle is what ages out under a cap.
	let indices: Vec<usize> = if pages.len() <= max_frames {
		(0..pages.len()).collect()
	} else if max_frames == 1 {
		vec![pages.len() - 1]
	} else {
		std::iter::once(0)
			.chain(pages.len() - (max_frames - 1)..pages.len())
			.collect()
	};
	let mut frames: Vec<RenderedFrame> = Vec::with_capacity(indices.len());
	let mut bytes = 0usize;
	for index in indices {
		let frame = render_page(&pages[index], shape)?;
		bytes = bytes.saturating_add(frame.png.len());
		frames.push(frame);
	}
	// Byte pressure also drops the oldest middle, never the newest frame.
	while frames.len() > 1 && bytes > max_bytes {
		let drop_at = if frames.len() > 2 { 1 } else { 0 };
		bytes -= frames[drop_at].png.len();
		frames.remove(drop_at);
	}
	Ok(frames)
}

/// Shape options for one snapcompact frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderOptions {
	/// Frame width in pixels; also bounds the grid rows
	/// (`floor(size/cell_height/line_repeat)`). Output height hugs the rows the
	/// text actually uses instead of padding to a square.
	pub size: u32,
	/// Bundled font.
	pub font: FontName,
	/// Target cell advance in pixels. Differing from the font's natural cell
	/// triggers the Lanczos stretch path.
	pub cell_width: Option<u32>,
	/// Target cell pitch in pixels.
	pub cell_height: Option<u32>,
	/// Ink variant: `sent` (six-hue sentence cycling) or `bw` (black).
	pub ink: InkVariant,
	/// Print each text line this many times; copies after the first sit on a
	/// pale highlight band.
	pub line_repeat: u32,
	/// Stretch behavior. Unset: auto — Lanczos-stretch whenever the target
	/// cell differs from the font's natural cell. `false`: never stretch —
	/// render indexed with glyphs at natural size on the requested cell box.
	pub stretch: Option<bool>,
	/// Layout columns: `1` row-major grid; `2` two newspaper "doc" columns of
	/// pre-wrapped newline-separated lines.
	pub columns: u32,
}

impl RenderOptions {
	/// The options implied by a priced [`Shape`].
	#[must_use]
	pub fn from_shape(shape: &Shape) -> Self {
		Self {
			size: shape.frame_size,
			font: shape.font,
			cell_width: Some(shape.cell_width),
			cell_height: Some(shape.cell_height),
			ink: shape.ink,
			line_repeat: shape.line_repeat,
			stretch: shape.stretch,
			columns: shape.columns,
		}
	}
}

/// One rendered frame: PNG bytes plus the reading geometry the caller journals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedFrame {
	/// Encoded PNG bytes.
	pub png: Vec<u8>,
	/// Characters per row in the frame grid (per-column width on doc frames).
	pub cols: usize,
	/// Text rows in the frame grid (unique lines, not repeated copies).
	pub rows: usize,
	/// Characters actually printed onto this frame.
	pub chars: usize,
}

/// Render one snapcompact frame from already-normalized text: print it onto a
/// `size`-wide bitmap and encode it as PNG.
///
/// The bitmap height hugs the rows the text actually occupies
/// (`used_rows * line_repeat * cell_height`), so a partially filled frame never
/// pays for blank padding rows. `bw` shapes encode as 8-bit grayscale; `sent`
/// shapes encode as RGB8 so their hues survive.
pub fn render(text: &str, options: &RenderOptions) -> Result<RenderedFrame, SnapcompactError> {
	let size = options.size;
	if size == 0 || size > MAX_FRAME_SIZE {
		return Err(SnapcompactError::InvalidSize(size));
	}
	if !matches!(options.columns, 1 | 2) {
		return Err(SnapcompactError::InvalidColumns(options.columns));
	}
	let font = options.font.font();
	let natural_width = font.cell_w;
	let natural_height = font.cell_h;
	let target_width = options.cell_width.unwrap_or(natural_width as u32).max(1) as usize;
	let target_height = options.cell_height.unwrap_or(natural_height as u32).max(1) as usize;
	let repeat = options.line_repeat.max(1) as usize;
	let doc = options.columns == 2;
	let size = size as usize;
	let grid = Grid {
		cols: size / target_width,
		rows: size / target_height / repeat,
		repeat,
		cell_w: target_width,
		cell_h: target_height,
	};
	if grid.cols == 0 || grid.rows == 0 {
		return Err(SnapcompactError::GridTooSmall {
			size: size as u32,
			cell_width: target_width,
			cell_height: target_height,
			line_repeat: repeat,
		});
	}
	let used = used_rows(text, &grid, doc);
	let (frame_cols, frame_capacity) = if doc {
		let cols = grid.cols.saturating_sub(DOC_GUTTER) / 2;
		(cols, 2 * cols * grid.rows)
	} else {
		(grid.cols, grid.cols * grid.rows)
	};
	let black_ink = options.ink == InkVariant::Bw;
	let stretch = options.stretch != Some(false)
		&& (target_width, target_height) != (natural_width, natural_height);

	let png = if stretch {
		// Stretch shape: rasterize at the font's natural cell on a tight
		// canvas, Lanczos3-resample to the target cell, pad onto the frame.
		let native = Grid { cell_w: natural_width, cell_h: natural_height, ..grid };
		let source_width = grid.cols * natural_width;
		let source_height = used * repeat * natural_height;
		let target_frame_width = grid.cols * target_width;
		let target_frame_height = used * repeat * target_height;
		let indices =
			render_indices(text, source_width, source_height, font, &native, doc, black_ink);
		match options.ink {
			InkVariant::Bw => {
				let gray: Vec<f32> = indices
					.iter()
					.map(|&index| f32::from(L8_INDEX[index as usize]))
					.collect();
				let resized = resize(
					&gray,
					source_width,
					source_height,
					target_frame_width,
					target_frame_height,
					1,
				);
				let mut frame = vec![L8_INDEX[0]; size * target_frame_height];
				for y in 0..target_frame_height {
					let source_row = &resized[y * target_frame_width..(y + 1) * target_frame_width];
					let destination_start = y * size;
					for (x, &value) in source_row.iter().enumerate().take(size) {
						frame[destination_start + x] = value.round().clamp(0.0, 255.0) as u8;
					}
				}
				encode_png(&frame, size, target_frame_height, ColorType::L8)?
			},
			InkVariant::Sent => {
				let mut rgb = Vec::with_capacity(indices.len() * 3);
				for &index in &indices {
					let [red, green, blue] = PALETTE[index as usize];
					rgb.extend_from_slice(&[f32::from(red), f32::from(green), f32::from(blue)]);
				}
				let resized = resize(
					&rgb,
					source_width,
					source_height,
					target_frame_width,
					target_frame_height,
					3,
				);
				let mut frame = vec![255u8; size * target_frame_height * 3];
				for y in 0..target_frame_height {
					let source_row =
						&resized[y * target_frame_width * 3..(y + 1) * target_frame_width * 3];
					let destination_row = &mut frame[y * size * 3..(y + 1) * size * 3];
					for (destination, source) in destination_row
						.chunks_exact_mut(3)
						.zip(source_row.chunks_exact(3))
						.take(size)
					{
						for channel in 0..3 {
							destination[channel] = source[channel].round().clamp(0.0, 255.0) as u8;
						}
					}
				}
				encode_png(&frame, size, target_frame_height, ColorType::Rgb8)?
			},
		}
	} else {
		let height = used * repeat * target_height;
		let indices = render_indices(text, size, height, font, &grid, doc, black_ink);
		match options.ink {
			InkVariant::Bw => encode_l8(&indices, size, height)?,
			InkVariant::Sent => encode_rgb(&indices, size, height)?,
		}
	};

	Ok(RenderedFrame {
		png,
		cols: frame_cols,
		rows: grid.rows,
		chars: rendered_chars(
			text,
			options.columns,
			&Geometry { cols: frame_cols, rows: grid.rows, capacity: frame_capacity },
		),
	})
}

/// Render one page at `shape`'s geometry and frame size. `text` must already be
/// normalized/paginated (doc pages pre-wrapped with `\n`).
pub fn render_page(text: &str, shape: &Shape) -> Result<RenderedFrame, SnapcompactError> {
	render(text, &RenderOptions::from_shape(shape))
}

/// Normalize `text`, paginate it for `shape`, and render every page (first page
/// first). Empty input yields no frames.
pub fn render_pages(text: &str, shape: &Shape) -> Result<Vec<RenderedFrame>, SnapcompactError> {
	let geometry = geometry(shape, shape.frame_size);
	if geometry.capacity == 0 || geometry.cols == 0 || geometry.rows == 0 {
		return Ok(Vec::new());
	}
	let normalized = normalize(text, shape.font);
	page_texts(&normalized, &geometry, shape)
		.iter()
		.map(|page| render_page(page, shape))
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn generic_options(size: u32, font: FontName) -> RenderOptions {
		RenderOptions {
			size,
			font,
			cell_width: None,
			cell_height: None,
			ink: InkVariant::Bw,
			line_repeat: 1,
			stretch: None,
			columns: 1,
		}
	}

	fn png_dimensions(png: &[u8]) -> (u32, u32) {
		let dimension =
			|offset: usize| u32::from_be_bytes(png[offset..offset + 4].try_into().unwrap());
		(dimension(16), dimension(20))
	}

	#[test]
	fn fonts_parse_ascii_coverage() {
		for (font, ascent) in [(&*FONT_5X8, 7), (&*FONT_8X8, 7)] {
			assert_eq!(font.ascent, ascent);
			for code in 0x20u32..0x7f {
				assert!(font.glyphs.contains_key(&code), "missing glyph for U+{code:04X}");
			}
		}
	}

	#[test]
	fn xorg_fonts_parse_and_cover_cyrillic() {
		for (font, ascent, name) in [(&*FONT_6X12, 10, "6x12"), (&*FONT_8X13, 11, "8x13")] {
			assert_eq!(font.ascent, ascent, "{name} ascent");
			for code in 0x20u32..0x7f {
				assert!(font.glyphs.contains_key(&code), "{name} missing glyph U+{code:04X}");
			}
			assert!(
				font
					.glyphs
					.keys()
					.any(|code| (0x400..=0x52f).contains(code)),
				"{name} must cover Cyrillic"
			);
		}
	}

	#[test]
	fn bitmap_inks_sentences_and_caps_capacity() {
		// 40px -> 8 cols x 5 rows = 40 cells (5x8 font).
		let grid = Grid { cols: 8, rows: 5, repeat: 1, cell_w: 5, cell_h: 8 };
		let pixels = render_bitmap("Hi. Ok.", 40, 40, &FONT_5X8, &grid, false);
		let inks: Vec<u8> = pixels.iter().copied().filter(|&pixel| pixel != 0).collect();
		assert!(inks.contains(&1), "first sentence should use ink 1");
		assert!(inks.contains(&2), "second sentence should use ink 2");
		assert!(!inks.contains(&3), "no third sentence ink expected");

		let overflow = render_bitmap(&"x".repeat(100), 40, 40, &FONT_5X8, &grid, false);
		assert_eq!(overflow.len(), 40 * 40);
	}

	#[test]
	fn bw_variant_prints_black_only() {
		let grid = Grid { cols: 8, rows: 8, repeat: 1, cell_w: 8, cell_h: 8 };
		let pixels = render_bitmap("Hi. Ok.", 64, 64, &FONT_8X8, &grid, true);
		let inks: Vec<u8> = pixels.iter().copied().filter(|&pixel| pixel != 0).collect();
		assert!(!inks.is_empty());
		assert!(inks.iter().all(|&pixel| pixel == INK_BLACK), "bw must ink only black");
	}

	#[test]
	fn dim_markers_toggle_gray_without_consuming_cells() {
		let grid = Grid { cols: 8, rows: 8, repeat: 1, cell_w: 8, cell_h: 8 };
		let pixels = render_bitmap("\u{e}AB\u{f}CD", 64, 64, &FONT_8X8, &grid, true);
		let inks: Vec<u8> = pixels.iter().copied().filter(|&pixel| pixel != 0).collect();
		assert!(inks.contains(&INK_DIM), "dim span must ink gray");
		assert!(inks.contains(&INK_BLACK), "post-span text must return to black");
		let plain = render_bitmap("ABCD", 64, 64, &FONT_8X8, &grid, true);
		for (index, (with_markers, without_markers)) in pixels.iter().zip(&plain).enumerate() {
			assert_eq!(
				*with_markers != 0,
				*without_markers != 0,
				"cell layout must ignore markers (pixel {index})"
			);
		}
	}

	#[test]
	fn line_repeat_duplicates_rows_on_highlight_bands() {
		let grid = Grid { cols: 8, rows: 4, repeat: 2, cell_w: 8, cell_h: 8 };
		let pixels = render_bitmap("ABCDEFGH", 64, 64, &FONT_8X8, &grid, true);
		assert!(pixels[9 * 64..10 * 64].contains(&BG_REPEAT), "duplicate band must be highlighted");
		for y in 0..8 {
			for x in 0..64 {
				let first = pixels[y * 64 + x];
				let copy = pixels[(y + 8) * 64 + x];
				assert_eq!(first == INK_BLACK, copy == INK_BLACK, "copy ink mismatch at ({x},{y})");
			}
		}
	}

	#[test]
	fn full_block_fills_cell_pitch_black() {
		let grid = Grid { cols: 8, rows: 4, repeat: 2, cell_w: 8, cell_h: 8 };
		let pixels = render_bitmap("\u{e}a\u{2588}b\u{f}", 64, 64, &FONT_8X8, &grid, false);
		for copy in 0..2 {
			for y in copy * 8..(copy + 1) * 8 {
				for x in 8..16 {
					assert_eq!(pixels[y * 64 + x], INK_BLACK, "block pixel ({x},{y}) must be black");
				}
			}
		}
		assert!(pixels.contains(&INK_DIM), "neighbours keep their dim ink");
		let hued = render_bitmap("Hi.\u{2588}Ok.", 64, 64, &FONT_8X8, &grid, false);
		assert!(hued.contains(&2), "block must advance the sentence hue like a space");
	}

	#[test]
	fn doc_layout_flows_lines_into_second_column() {
		let grid = Grid { cols: 8, rows: 4, repeat: 1, cell_w: 8, cell_h: 16 };
		let pixels = render_doc_bitmap("A\nB\nC\nD\nE", 64, 64, &FONT_8X13, &grid, true);
		let second_column = (0..13).any(|y| (40..48).any(|x| pixels[y * 64 + x] == INK_BLACK));
		assert!(second_column, "fifth line must start at the second column's x origin");
		let row_one = (16..29).any(|y| (0..8).any(|x| pixels[y * 64 + x] == INK_BLACK));
		assert!(row_one, "second line must start at column 0 of the next row band");
		for y in 0..64 {
			for x in 8..40 {
				assert_eq!(pixels[y * 64 + x], 0, "gutter must stay blank at ({x},{y})");
			}
		}
	}

	#[test]
	fn frame_height_hugs_used_rows() {
		let frame = render("0123456789", &generic_options(64, FontName::F8x8)).unwrap();
		assert_eq!(png_dimensions(&frame.png), (64, 16));
		assert_eq!(frame.chars, 10);

		let dim = render("\u{e}01234567\u{f}", &generic_options(64, FontName::F8x8)).unwrap();
		assert_eq!(png_dimensions(&dim.png), (64, 8));

		let repeated = render(
			"0123456789",
			&RenderOptions { line_repeat: 2, ..generic_options(64, FontName::F8x8) },
		)
		.unwrap();
		assert_eq!(png_dimensions(&repeated.png), (64, 32));
	}

	#[test]
	fn bw_frames_are_l8_and_sent_frames_are_rgb() {
		let bw = render("Hello world. Again.", &generic_options(128, FontName::F8x8)).unwrap();
		assert_eq!(bw.png[24], 8, "8-bit depth");
		assert_eq!(bw.png[25], 0, "grayscale color type");

		let sent = render(
			"Hello world. Again.",
			&RenderOptions { ink: InkVariant::Sent, ..generic_options(128, FontName::F8x8) },
		)
		.unwrap();
		assert_eq!(sent.png[24], 8);
		assert_eq!(sent.png[25], 2, "truecolor RGB color type");
	}

	#[test]
	fn stretch_false_renders_natural_glyphs_on_padded_pitch() {
		let options = RenderOptions {
			size: 128,
			font: FontName::F8x13,
			cell_width: Some(8),
			cell_height: Some(16),
			ink: InkVariant::Bw,
			line_repeat: 1,
			stretch: Some(false),
			columns: 1,
		};
		let frame = render("Hello there. General Kenobi!", &options).unwrap();
		assert_eq!(frame.png[25], 0, "8on16 must stay grayscale indexed");
		assert_eq!(png_dimensions(&frame.png), (128, 32));
	}

	#[test]
	fn pagination_caps_grid_cells() {
		// 8x8 cells on a 32px frame: 4 cols x 4 rows = 16 cells per page.
		let pages = paginate_cells("abcdefghijklmnopq", 16);
		assert_eq!(pages, vec!["abcdefghijklmnop", "q"]);
		let toggle_only = paginate_cells("\u{e}\u{f}", 16);
		assert!(toggle_only.is_empty(), "zero-width markers occupy no page");
	}

	#[test]
	fn wrapping_and_doc_pages_respect_column_width() {
		let lines = wrap("one two three four", 7);
		assert_eq!(lines, vec!["one two", "three", "four"]);
		let shape = Shape::from_variant(ShapeVariant::Doc8on16Bw, BillingFamily::Anthropic);
		let geometry = geometry(&shape, shape.frame_size);
		assert_eq!(geometry.cols, 96);
	}

	#[test]
	fn provider_shapes_match_the_eval_table() {
		let anthropic = resolve_shape(Some("anthropic-messages"), Some("claude-opus-4-6"), None);
		assert_eq!(anthropic.variant, ShapeVariant::V11on16Bw);
		assert_eq!(anthropic.frame_size, 1568);

		let high_res = resolve_shape(Some("anthropic-messages"), Some("claude-opus-4-7"), None);
		assert_eq!(high_res.frame_size, 1932);

		let gemini = resolve_shape(Some("google-generative-ai"), Some("gemini-3.5-flash"), None);
		assert_eq!(gemini.variant, ShapeVariant::V8on22Bw);
		assert_eq!(gemini.frame_size, 2048);
		assert_eq!(gemini.frame_token_estimate, 1120);

		let openai = resolve_shape(Some("openai-responses"), Some("gpt-5.5"), None);
		assert_eq!(openai.variant, ShapeVariant::V8on22Bw);
		assert_eq!(openai.frame_size, 1568);
		assert_eq!(openai.image_detail, Some("original"));

		let forced = resolve_shape(Some("openai-responses"), Some("gpt-5.5"), Some("8x8u-sent"));
		assert_eq!(forced.variant, ShapeVariant::V8x8uSent);
		assert_eq!(forced.ink, InkVariant::Sent);
	}

	#[test]
	fn high_res_aliases_require_a_claude_model_id() {
		assert_eq!(ideal_shape_variant("fable-5"), None);
		assert_eq!(ideal_shape_variant("mythos"), None);
		assert_eq!(
			ideal_shape_variant("claude-fable-5").map(|shape| shape.frame_size),
			Some(Some(1932))
		);
	}

	#[test]
	fn provider_budgets_and_token_estimates() {
		assert_eq!(provider_image_budget(Some("anthropic")), 90);
		assert_eq!(provider_image_budget(Some("umans")), 10);
		assert_eq!(provider_image_budget(Some("unknown-provider")), 5);
		assert_eq!(provider_image_budget(None), 5);
		assert_eq!(provider_frame_budget(Some("openai")), 80);

		let shape = resolve_shape(Some("anthropic-messages"), Some("claude-opus-4-6"), None);
		assert_eq!(estimate_image_tokens(3, &shape), 3 * 3293);
		assert_eq!(shape.frame_token_estimate, 3293);
	}

	#[test]
	fn normalization_folds_and_falls_back() {
		let normalized =
			normalize("Café — “quoted” ✓ 你好 🚀 \u{1b}[31mred\u{1b}[0m", FontName::F8x13);
		assert!(normalized.contains("Café"), "Latin-1 stays as-is");
		assert!(normalized.contains('-'));
		assert!(normalized.contains("\"quoted\""));
		assert!(normalized.contains('v'));
		assert!(normalized.contains("[RUN]"));
		assert!(!normalized.contains('\u{1b}'), "ANSI escapes are stripped");
		assert!(normalized.contains('?'), "CJK has no bitmap glyph in this port");
		assert!(scan_renderability("plain ascii", FontName::F5x8).is_safe);
	}

	#[test]
	fn stopword_dimming_skips_open_spans() {
		let dimmed = dim_stopwords("the value is here");
		assert!(dimmed.contains("\u{e}the\u{f}"));
		assert!(dimmed.contains("\u{e}is\u{f}"));
		let already_dim = dim_stopwords("\u{e}the value\u{f}");
		assert_eq!(already_dim, "\u{e}the value\u{f}");
	}

	#[test]
	fn serializer_emits_scopes_and_merges_tool_results() {
		use crate::state::{Message, ToolCall};

		let mut assistant = Message::assistant("answer");
		assistant.tool_calls.push(ToolCall {
			id: "call-1".to_string(),
			name: "read".to_string(),
			arguments: serde_json::json!({ "path": "a.txt", "i": "inspect the file" }),
		});
		let messages = vec![
			Message::user("hello"),
			assistant,
			Message::tool("call-1", "file body"),
			Message::user("follow up"),
		];
		let text = serialize_messages(&messages, &SerializeOptions::default());
		assert!(text.contains("¶user:hello"));
		assert!(text.contains("¶ai:answer"));
		assert!(text.contains("¶call:read(path=\"a.txt\")//inspect the file"));
		assert!(text.contains("<out>"));
		assert!(text.contains("\u{e}file body\u{f}"));
		assert!(!text.contains("¶user:file body"), "result must merge into its call");
		assert!(text.contains("¶user:follow up"));
	}

	#[test]
	fn renders_ascii_and_cyrillic_glyphs() {
		for (font, font_name, grid, height) in [
			(
				&*FONT_8X13,
				FontName::F8x13,
				Grid { cols: 8, rows: 3, repeat: 1, cell_w: 8, cell_h: 13 },
				39,
			),
			(
				&*FONT_6X12,
				FontName::F6x12,
				Grid { cols: 10, rows: 4, repeat: 1, cell_w: 6, cell_h: 12 },
				48,
			),
		] {
			let normalized = normalize("Hello Привет", font_name);
			assert_eq!(normalized, "Hello Привет", "{} keeps ASCII + Cyrillic", font_name.as_str());
			let pixels = render_bitmap(&normalized, 64, height, font, &grid, true);
			assert!(
				pixels.iter().any(|&pixel| pixel == INK_BLACK),
				"{} must ink glyph pixels",
				font_name.as_str()
			);
		}
	}

	#[test]
	fn rendered_frames_start_with_png_magic() {
		let mut shape = Shape::from_variant(ShapeVariant::V8x13Bw, BillingFamily::Anthropic);
		shape.frame_size = 320;
		let frame = render_page("Hello Привет", &shape).unwrap();
		assert_eq!(&frame.png[..8], b"\x89PNG\r\n\x1a\n");
		assert!(frame.chars >= "Hello Привет".chars().count());
	}

	#[test]
	fn limited_rendering_stops_at_frame_and_byte_caps() {
		let mut shape = Shape::from_variant(ShapeVariant::V8x8uBw, BillingFamily::Anthropic);
		shape.frame_size = 160;
		let text = "alpha beta gamma delta epsilon zeta eta theta ".repeat(20);
		let frames = render_pages_limited(&text, &shape, 2, usize::MAX).unwrap();
		assert_eq!(frames.len(), 2);
		let one = render_pages_limited(&text, &shape, 80, 1).unwrap();
		assert_eq!(one.len(), 1, "the first frame is kept even over the byte cap");
	}

	#[test]
	fn limited_rendering_keeps_the_newest_tail_before_the_suffix() {
		let mut shape = Shape::from_variant(ShapeVariant::V8x8uBw, BillingFamily::Anthropic);
		shape.frame_size = 160;
		let text = (0..60)
			.map(|line| format!("line {line:02} unique tail token"))
			.collect::<Vec<_>>()
			.join("\n");
		let geometry = geometry(&shape, shape.frame_size);
		let normalized = normalize(&text, shape.font);
		let pages = page_texts(&normalized, &geometry, &shape);
		assert!(pages.len() > 3, "need enough pages to drop a middle");
		let frames = render_pages_limited(&text, &shape, 2, usize::MAX).unwrap();
		assert_eq!(frames.len(), 2);
		assert_eq!(
			frames[0].png,
			render_page(&pages[0], &shape).unwrap().png,
			"the oldest edge stays pinned"
		);
		assert_eq!(
			frames[1].png,
			render_page(pages.last().unwrap(), &shape).unwrap().png,
			"the newest page before the retained suffix is never dropped"
		);
	}

	#[test]
	fn grid_pages_carry_open_dim_across_breaks() {
		let mut shape = Shape::from_variant(ShapeVariant::V8x8uBw, BillingFamily::Anthropic);
		shape.frame_size = 160;
		let geometry = geometry(&shape, shape.frame_size);
		let text = format!("{DIM_ON}{}", "x".repeat(geometry.capacity + 8));
		let normalized = normalize(&text, shape.font);
		let pages = page_texts(&normalized, &geometry, &shape);
		assert!(pages.len() >= 2);
		assert!(
			pages[1].starts_with(DIM_ON),
			"a dim span opened on the previous grid page must continue"
		);
	}

	#[test]
	fn data_urls_are_elided_before_truncation() {
		let payload = "A".repeat(5_000);
		let text = format!("before data:image/png;base64,{payload} after");
		let healed = elide_data_urls(&text);
		assert!(healed.contains("data URL omitted: image/png"));
		assert!(!healed.contains(&payload[..64]));
		let capped = truncate_for_summary(&healed, 80, 0.6);
		assert!(!capped.contains(&payload[..64]));
	}

	#[test]
	fn strip_ansi_bounds_unterminated_osc() {
		let text = format!("\u{1b}]{}", "x".repeat(10_000));
		let stripped = strip_ansi(&text);
		assert!(stripped.len() < 5_000, "an unterminated OSC must not consume the whole input");
	}

	#[test]
	fn archive_caption_documents_the_layout() {
		let shape = Shape::from_variant(ShapeVariant::Doc8on16Bw, BillingFamily::Anthropic);
		let caption = archive_caption(&shape, 3, 120);
		assert!(caption.contains("HISTORY"));
		assert!(caption.contains("two side-by-side columns"));
		assert!(caption.contains("About 120 characters"));
		let sent = Shape::from_variant(ShapeVariant::V8x8rSent, BillingFamily::Anthropic);
		let caption = archive_caption(&sent, 1, 0);
		assert!(caption.contains("one grid"));
		assert!(caption.contains("six colors"));
		assert!(caption.contains("printed twice"));
	}
}
