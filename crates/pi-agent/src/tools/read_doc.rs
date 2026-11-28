//! Document-to-Markdown conversion for the `read` tool.
//!
//! Mirrors `packages/coding-agent/src/markit/converters/*`: PDF through
//! `pdf-inspector`, OOXML/EPUB through `zip` + `roxmltree`, and EPUB spine
//! chapters through `html-to-markdown-rs`. Everything runs in-process on
//! `spawn_blocking`; no Python or external converter is involved.
//!
//! Inputs are capped at 64 MiB, every XML entry at 16 MiB, and all XML read
//! from one container at 64 MiB. Declared ZIP sizes are never trusted: each
//! entry is read through a bounded `take`, so a lying central directory cannot
//! decompress past the contract. Cancellation is checked before each block,
//! slide, sheet, and spine chapter.

use std::{
	collections::HashMap,
	io::{Cursor, Read as _},
	path::Path,
};

use roxmltree::{Document, Node};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;
use zip::{ZipArchive, result::ZipError};

const MAX_DOC_INPUT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_XML_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_XML_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PDF_MARKDOWN_BYTES: usize = 16 * 1024 * 1024;
const MAX_XML_NODES: u32 = 250_000;
const MAX_XML_DEPTH: usize = 256;
/// ZIP central-directory member cap. Checked immediately after
/// `ZipArchive::new` parses the directory (itself bounded by the 64 MiB input
/// cap), before any member iteration.
const MAX_ZIP_ENTRIES: usize = 65_536;

const DOCX_DOCUMENT: &str = "word/document.xml";
const PPTX_PRESENTATION: &str = "ppt/presentation.xml";
const PPTX_RELS: &str = "ppt/_rels/presentation.xml.rels";
const XLSX_SHARED_STRINGS: &str = "xl/sharedStrings.xml";
const XLSX_WORKBOOK: &str = "xl/workbook.xml";
const XLSX_RELS: &str = "xl/_rels/workbook.xml.rels";
const EPUB_CONTAINER: &str = "META-INF/container.xml";
/// `r:id`, `r:embed`, and friends live in this namespace, which is distinct
/// from the unprefixed numeric `id` on the same element.
const RELATIONSHIPS_NS: &str =
	"http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Conversion failure, split so the read tool can report cancellation the
/// same way it does for every other source.
#[derive(Debug)]
pub(super) enum DocConvertError {
	Cancelled,
	Failed(String),
}

impl DocConvertError {
	fn failed(message: impl Into<String>) -> Self {
		Self::Failed(message.into())
	}
}

/// Convert one document to Markdown. `extension` accepts `pdf`/`.pdf` and is
/// matched case-insensitively; unknown extensions are rejected before any read.
pub(super) async fn convert_document(
	path: &Path,
	extension: &str,
	cancel: &CancellationToken,
) -> Result<String, DocConvertError> {
	check_cancelled(cancel)?;
	let normalized = extension.trim().to_ascii_lowercase();
	let kind = normalized.strip_prefix('.').unwrap_or(&normalized);
	if !matches!(kind, "pdf" | "docx" | "pptx" | "xlsx" | "epub") {
		return Err(DocConvertError::failed(format!(
			"Unsupported document extension: {extension}"
		)));
	}
	let bytes = read_bounded(path).await?;
	let token = cancel.clone();
	let kind = kind.to_string();
	match tokio::task::spawn_blocking(move || convert_blocking(&kind, &bytes, &token)).await {
		Ok(result) => result,
		Err(error) => Err(DocConvertError::failed(format!(
			"Document conversion failed: {error}"
		))),
	}
}

async fn read_bounded(path: &Path) -> Result<Vec<u8>, DocConvertError> {
	let file = tokio::fs::File::open(path).await.map_err(|error| {
		DocConvertError::failed(format!("Failed to read {}: {error}", path.display()))
	})?;
	let size = file
		.metadata()
		.await
		.map_err(|error| DocConvertError::failed(format!("Failed to read {}: {error}", path.display())))?
		.len();
	if size > MAX_DOC_INPUT_BYTES {
		return Err(DocConvertError::failed(format!(
			"Document is too large ({size} bytes); the limit is {MAX_DOC_INPUT_BYTES} bytes"
		)));
	}
	let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
	let mut limited = file.take(MAX_DOC_INPUT_BYTES + 1);
	limited.read_to_end(&mut bytes).await.map_err(|error| {
		DocConvertError::failed(format!("Failed to read {}: {error}", path.display()))
	})?;
	if bytes.len() as u64 > MAX_DOC_INPUT_BYTES {
		return Err(DocConvertError::failed(format!(
			"Document grew past the {MAX_DOC_INPUT_BYTES}-byte limit while it was read"
		)));
	}
	Ok(bytes)
}

fn convert_blocking(
	kind: &str,
	bytes: &[u8],
	cancel: &CancellationToken,
) -> Result<String, DocConvertError> {
	check_cancelled(cancel)?;
	match kind {
		"pdf" => convert_pdf(bytes, cancel),
		"docx" => convert_docx(bytes, cancel),
		"pptx" => convert_pptx(bytes, cancel),
		"xlsx" => convert_xlsx(bytes, cancel),
		"epub" => convert_epub(bytes, cancel),
		other => Err(DocConvertError::failed(format!(
			"Unsupported document extension: {other}"
		))),
	}
}

fn check_cancelled(cancel: &CancellationToken) -> Result<(), DocConvertError> {
	if cancel.is_cancelled() {
		Err(DocConvertError::Cancelled)
	} else {
		Ok(())
	}
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

fn convert_pdf(bytes: &[u8], cancel: &CancellationToken) -> Result<String, DocConvertError> {
	let options = pdf_inspector::PdfOptions::new().markdown(pdf_inspector::MarkdownOptions {
		include_page_numbers: true,
		..Default::default()
	});
	let converted = pdf_inspector::process_pdf_mem_with_options(bytes, options).map_err(|error| {
		DocConvertError::failed(format!("PDF conversion failed: {error}"))
	})?;
	check_cancelled(cancel)?;
	let pdf_inspector::PdfProcessResult { markdown, pages_needing_ocr, .. } = converted;
	let mut markdown = match markdown {
		Some(markdown) => markdown,
		None if pages_needing_ocr.is_empty() => {
			return Err(DocConvertError::failed(
				"PDF conversion failed: converter returned no Markdown",
			));
		},
		None => String::new(),
	};
	if !pages_needing_ocr.is_empty() {
		let pages = pages_needing_ocr
			.iter()
			.map(|page| page.to_string())
			.collect::<Vec<_>>()
			.join(", ");
		let notice = format!(
			"Text extraction is incomplete for PDF pages {pages}. Use the browser tool to render \
			 those pages or OCR them."
		);
		markdown = if markdown.trim().is_empty() {
			notice
		} else {
			format!("{}\n\n{notice}", markdown.trim_end())
		};
	}
	if markdown.len() > MAX_PDF_MARKDOWN_BYTES {
		const NOTICE: &str = "\n\n[PDF Markdown truncated at the 16 MiB conversion cap]";
		let mut cut = MAX_PDF_MARKDOWN_BYTES.saturating_sub(NOTICE.len());
		while !markdown.is_char_boundary(cut) {
			cut -= 1;
		}
		markdown.truncate(cut);
		markdown.push_str(NOTICE);
	}
	Ok(markdown)
}

// ---------------------------------------------------------------------------
// ZIP/XML plumbing
// ---------------------------------------------------------------------------

fn open_archive(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, DocConvertError> {
	let archive = ZipArchive::new(Cursor::new(bytes))
		.map_err(|error| DocConvertError::failed(format!("Invalid document container: {error}")))?;
	if archive.len() > MAX_ZIP_ENTRIES {
		return Err(DocConvertError::failed(format!(
			"Document container has {} members; the limit is {MAX_ZIP_ENTRIES}",
			archive.len()
		)));
	}
	Ok(archive)
}

/// Read one XML entry as text, enforcing the per-entry and per-conversion caps.
fn read_xml_entry(
	archive: &mut ZipArchive<Cursor<&[u8]>>,
	name: &str,
	budget: &mut u64,
) -> Result<Option<String>, DocConvertError> {
	let mut entry = match archive.by_name(name) {
		Ok(entry) => entry,
		Err(ZipError::FileNotFound) => return Ok(None),
		Err(error) => {
			return Err(DocConvertError::failed(format!(
				"Cannot open document member {name}: {error}"
			)));
		},
	};
	if entry.is_dir() {
		return Ok(None);
	}
	if entry.size() > MAX_XML_ENTRY_BYTES {
		return Err(DocConvertError::failed(format!(
			"Document member {name} is too large ({} bytes); the limit is {} bytes",
			entry.size(),
			MAX_XML_ENTRY_BYTES
		)));
	}
	let mut bytes = Vec::new();
	entry
		.by_ref()
		.take(MAX_XML_ENTRY_BYTES + 1)
		.read_to_end(&mut bytes)
		.map_err(|error| {
			DocConvertError::failed(format!("Cannot read document member {name}: {error}"))
		})?;
	if bytes.len() as u64 > MAX_XML_ENTRY_BYTES {
		return Err(DocConvertError::failed(format!(
			"Document member {name} decompressed past the {MAX_XML_ENTRY_BYTES}-byte limit"
		)));
	}
	*budget = budget.checked_add(bytes.len() as u64).ok_or_else(|| {
		DocConvertError::failed(format!("Document member {name} exceeded the XML budget"))
	})?;
	if *budget > MAX_XML_TOTAL_BYTES {
		return Err(DocConvertError::failed(format!(
			"Document XML exceeded the {MAX_XML_TOTAL_BYTES}-byte total limit"
		)));
	}
	let text = decode_xml(&bytes);
	Ok(Some(text))
}

/// Decode OOXML/EPUB XML: honor UTF-8/UTF-16 BOMs, otherwise UTF-8.
fn decode_xml(bytes: &[u8]) -> String {
	if let Some((encoding, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
		let (text, _, _) = encoding.decode(&bytes[bom_len..]);
		return text.into_owned();
	}
	let (text, _, _) = encoding_rs::UTF_8.decode(bytes);
	text.into_owned()
}

fn parse_xml<'a>(text: &'a str, what: &str) -> Result<Document<'a>, DocConvertError> {
	let options = roxmltree::ParsingOptions {
		nodes_limit: MAX_XML_NODES,
		..Default::default()
	};
	Document::parse_with_options(text, options)
		.map_err(|error| DocConvertError::failed(format!("Invalid {what} XML: {error}")))
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
	node.children()
		.find(|child| child.is_element() && child.tag_name().name() == name)
}

fn attribute<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
	node.attributes()
		.find(|attribute| attribute.name() == name)
		.map(|attribute| attribute.value())
}

fn relationship_attribute<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
	node.attributes()
		.find(|attribute| {
			attribute.name() == name && attribute.namespace() == Some(RELATIONSHIPS_NS)
		})
		.map(|attribute| attribute.value())
}

fn node_text(node: Node<'_, '_>) -> String {
	let mut text = String::new();
	for descendant in node.descendants().filter(|child| child.is_text()) {
		if let Some(chunk) = descendant.text() {
			text.push_str(chunk);
		}
	}
	text.trim().to_string()
}

fn escape_cell(cell: &str) -> String {
	cell.trim()
		.replace('|', "\\|")
		.replace('\r', "")
		.replace('\n', "<br>")
}

fn markdown_table(rows: &[Vec<String>]) -> Option<String> {
	let width = rows.iter().map(Vec::len).max()?;
	if width == 0 {
		return None;
	}
	let row_cells = |row: &[String]| {
		(0..width)
			.map(|index| escape_cell(row.get(index).map_or("", String::as_str)))
			.collect::<Vec<_>>()
			.join(" | ")
	};
	let mut lines = Vec::with_capacity(rows.len() + 1);
	lines.push(format!("| {} |", row_cells(&rows[0])));
	lines.push(format!("|{}|", vec![" --- "; width].join("|")));
	for row in &rows[1..] {
		lines.push(format!("| {} |", row_cells(row)));
	}
	Some(lines.join("\n"))
}

fn normalize_zip_path(path: &str) -> String {
	let mut parts: Vec<&str> = Vec::new();
	for segment in path.split('/') {
		match segment {
			"" | "." => {},
			".." => {
				parts.pop();
			},
			other => parts.push(other),
		}
	}
	parts.join("/")
}

fn strip_href_suffix(href: &str) -> &str {
	let href = href.split('#').next().unwrap_or(href);
	href.split('?').next().unwrap_or(href)
}

fn resolve_zip_target(default_dir: &str, target: &str) -> String {
	let target = percent_decode(strip_href_suffix(target).trim());
	if target.starts_with('/') {
		normalize_zip_path(target.trim_start_matches('/'))
	} else if default_dir.is_empty() {
		normalize_zip_path(&target)
	} else {
		normalize_zip_path(&format!("{default_dir}/{target}"))
	}
}

fn percent_decode(value: &str) -> String {
	if !value.contains('%') {
		return value.to_string();
	}
	let bytes = value.as_bytes();
	let mut out = Vec::with_capacity(bytes.len());
	let mut index = 0;
	while index < bytes.len() {
		if bytes[index] == b'%' && index + 2 < bytes.len() {
			if let (Some(high), Some(low)) =
				(hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
			{
				out.push(high * 16 + low);
				index += 3;
				continue;
			}
		}
		out.push(bytes[index]);
		index += 1;
	}
	String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
	match byte {
		b'0'..=b'9' => Some(byte - b'0'),
		b'a'..=b'f' => Some(byte - b'a' + 10),
		b'A'..=b'F' => Some(byte - b'A' + 10),
		_ => None,
	}
}

// ---------------------------------------------------------------------------
// DOCX
// ---------------------------------------------------------------------------

fn convert_docx(bytes: &[u8], cancel: &CancellationToken) -> Result<String, DocConvertError> {
	let mut archive = open_archive(bytes)?;
	let mut budget = 0;
	let Some(xml) = read_xml_entry(&mut archive, DOCX_DOCUMENT, &mut budget)? else {
		return Err(DocConvertError::failed(
			"Invalid DOCX: missing word/document.xml",
		));
	};
	let document = parse_xml(&xml, "DOCX document")?;
	let body = document
		.descendants()
		.find(|node| node.is_element() && node.tag_name().name() == "body")
		.ok_or_else(|| DocConvertError::failed("Invalid DOCX: missing document body"))?;
	let mut blocks = Vec::new();
	collect_docx_blocks(body, cancel, &mut blocks, 0)?;
	Ok(blocks.join("\n\n").trim().to_string())
}

fn collect_docx_blocks(
	node: Node<'_, '_>,
	cancel: &CancellationToken,
	blocks: &mut Vec<String>,
	depth: usize,
) -> Result<(), DocConvertError> {
	if depth > MAX_XML_DEPTH {
		return Err(DocConvertError::failed(format!(
			"DOCX nesting exceeds the {MAX_XML_DEPTH}-level limit"
		)));
	}
	for child in node.children().filter(|child| child.is_element()) {
		check_cancelled(cancel)?;
		match child.tag_name().name() {
			"p" => {
				if let Some(block) = docx_paragraph(child)? {
					blocks.push(block);
				}
			},
			"tbl" => {
				if let Some(table) = docx_table(child)? {
					blocks.push(table);
				}
			},
			_ => collect_docx_blocks(child, cancel, blocks, depth + 1)?,
		}
	}
	Ok(())
}

fn docx_run_text(
	node: Node<'_, '_>,
	out: &mut String,
	depth: usize,
) -> Result<(), DocConvertError> {
	if depth > MAX_XML_DEPTH {
		return Err(DocConvertError::failed(format!(
			"DOCX text nesting exceeds the {MAX_XML_DEPTH}-level limit"
		)));
	}
	for child in node.children().filter(|child| child.is_element()) {
		match child.tag_name().name() {
			"t" => {
				if let Some(text) = child.text() {
					out.push_str(text);
				}
			},
			"tab" => out.push('\t'),
			"br" | "cr" => out.push('\n'),
			"pPr" | "rPr" | "delText" | "instrText" => {},
			_ => docx_run_text(child, out, depth + 1)?,
		}
	}
	Ok(())
}

fn docx_paragraph(node: Node<'_, '_>) -> Result<Option<String>, DocConvertError> {
	let mut text = String::new();
	docx_run_text(node, &mut text, 0)?;
	let text = text.trim();
	if text.is_empty() {
		return Ok(None);
	}
	let style = node
		.descendants()
		.find(|child| child.is_element() && child.tag_name().name() == "pStyle")
		.and_then(|child| attribute(child, "val"));
	let is_list = node
		.descendants()
		.any(|child| child.is_element() && child.tag_name().name() == "numPr");
	let mut block = String::new();
	if let Some(level) = style.and_then(heading_level) {
		block.push_str(&"#".repeat(level));
		block.push(' ');
	} else if is_list {
		block.push_str("- ");
	}
	block.push_str(text);
	Ok(Some(block))
}

fn heading_level(style: &str) -> Option<usize> {
	let lower = style.trim().to_ascii_lowercase();
	if lower == "title" {
		return Some(1);
	}
	let level: usize = lower.strip_prefix("heading")?.trim().parse().ok()?;
	(1..=6).contains(&level).then_some(level)
}

fn docx_table(node: Node<'_, '_>) -> Result<Option<String>, DocConvertError> {
	let mut rows = Vec::new();
	for row in node
		.children()
		.filter(|child| child.is_element() && child.tag_name().name() == "tr")
	{
		let mut cells = Vec::new();
		for cell in row
			.children()
			.filter(|child| child.is_element() && child.tag_name().name() == "tc")
		{
			let mut parts = Vec::new();
			for paragraph in cell
				.children()
				.filter(|child| child.is_element() && child.tag_name().name() == "p")
			{
				let mut text = String::new();
				docx_run_text(paragraph, &mut text, 0)?;
				let text = text.trim();
				if !text.is_empty() {
					parts.push(text.to_string());
				}
			}
			cells.push(parts.join("<br>"));
		}
		if !cells.is_empty() {
			rows.push(cells);
		}
	}
	Ok(markdown_table(&rows))
}

// ---------------------------------------------------------------------------
// PPTX
// ---------------------------------------------------------------------------

fn convert_pptx(bytes: &[u8], cancel: &CancellationToken) -> Result<String, DocConvertError> {
	let mut archive = open_archive(bytes)?;
	let mut budget = 0;
	let presentation = read_xml_entry(&mut archive, PPTX_PRESENTATION, &mut budget)?
		.ok_or_else(|| DocConvertError::failed("Invalid PPTX: missing presentation.xml"))?;
	let presentation = parse_xml(&presentation, "PPTX presentation")?;

	let mut relationships = HashMap::new();
	if let Some(xml) = read_xml_entry(&mut archive, PPTX_RELS, &mut budget)? {
		let document = parse_xml(&xml, "PPTX relationships")?;
		for relationship in document
			.descendants()
			.filter(|node| node.is_element() && node.tag_name().name() == "Relationship")
		{
			if let (Some(id), Some(target)) =
				(attribute(relationship, "Id"), attribute(relationship, "Target"))
			{
				relationships.insert(id.to_string(), target.to_string());
			}
		}
	}

	let mut slide_paths = Vec::new();
	for slide_id in presentation
		.descendants()
		.filter(|node| node.is_element() && node.tag_name().name() == "sldId")
	{
		if let Some(target) = relationship_attribute(slide_id, "id")
			.and_then(|id| relationships.get(id))
		{
			slide_paths.push(resolve_zip_target("ppt", target));
		}
	}
	if slide_paths.is_empty() {
		let mut fallback: Vec<(u32, String)> = archive
			.file_names()
			.filter_map(|name| name.ok())
			.filter_map(|name| slide_number(&name).map(|number| (number, name.into_owned())))
			.collect();
		fallback.sort_by_key(|(number, _)| *number);
		slide_paths.extend(fallback.into_iter().map(|(_, name)| name));
	}

	let mut sections = Vec::new();
	for (index, slide_path) in slide_paths.iter().enumerate() {
		check_cancelled(cancel)?;
		let Some(xml) = read_xml_entry(&mut archive, slide_path, &mut budget)? else {
			continue;
		};
		let document = parse_xml(&xml, "PPTX slide")?;
		let Some(tree) = document
			.descendants()
			.find(|node| node.is_element() && node.tag_name().name() == "spTree")
		else {
			continue;
		};
		let mut lines = vec![format!("<!-- Slide {} -->", index + 1)];

		let mut is_title = true;
		for shape in tree
			.children()
			.filter(|child| child.is_element() && child.tag_name().name() == "sp")
		{
			let text = pptx_shape_text(shape);
			if text.is_empty() {
				continue;
			}
			if is_title {
				lines.push(format!("# {text}"));
				is_title = false;
			} else {
				lines.push(text);
			}
		}

		let slide_rels_path = slide_rel_path(slide_path);
		let mut slide_relationships = HashMap::new();
		if let Some(xml) = read_xml_entry(&mut archive, &slide_rels_path, &mut budget)? {
			let document = parse_xml(&xml, "PPTX slide relationships")?;
			for relationship in document
				.descendants()
				.filter(|node| node.is_element() && node.tag_name().name() == "Relationship")
			{
				if let (Some(id), Some(target)) =
					(attribute(relationship, "Id"), attribute(relationship, "Target"))
				{
					slide_relationships.insert(id.to_string(), target.to_string());
				}
			}
		}

		let slide_directory = slide_path.rsplit_once('/').map_or("", |(directory, _)| directory);
		for picture in tree
			.children()
			.filter(|child| child.is_element() && child.tag_name().name() == "pic")
		{
			let Some(embed) = picture
				.descendants()
				.find(|node| node.is_element() && node.tag_name().name() == "blip")
				.and_then(|blip| relationship_attribute(blip, "embed"))
			else {
				continue;
			};
			let Some(target) = slide_relationships.get(embed) else {
				continue;
			};
			let image_path = resolve_zip_target(slide_directory, target);
			if archive.index_for_name(&image_path).is_none() {
				continue;
			}
			lines.push(format!("<!-- image: {image_path} -->"));
		}

		for frame in tree
			.children()
			.filter(|child| child.is_element() && child.tag_name().name() == "graphicFrame")
		{
			if let Some(table) = pptx_table(frame) {
				lines.push(table);
			}
		}

		let notes_path = slide_path.replace("slides/slide", "notesSlides/notesSlide");
		if let Some(xml) = read_xml_entry(&mut archive, &notes_path, &mut budget)? {
			let document = parse_xml(&xml, "PPTX notes slide")?;
			let mut notes = Vec::new();
			for shape in document
				.descendants()
				.filter(|node| node.is_element() && node.tag_name().name() == "sp")
			{
				if pptx_is_slide_image_placeholder(shape) {
					continue;
				}
				let text = pptx_shape_text(shape);
				if !text.is_empty() {
					notes.push(text);
				}
			}
			if !notes.is_empty() {
				lines.push(String::new());
				lines.push("### Notes:".to_string());
				lines.push(notes.join("\n"));
			}
		}

		sections.push(lines.join("\n"));
	}
	Ok(sections.join("\n\n").trim().to_string())
}

fn slide_number(name: &str) -> Option<u32> {
	let stem = name
		.strip_prefix("ppt/slides/slide")?
		.strip_suffix(".xml")?;
	if stem.is_empty() || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
		return None;
	}
	stem.parse().ok()
}

fn slide_rel_path(slide_path: &str) -> String {
	match slide_path.rsplit_once('/') {
		Some((directory, file)) if directory.ends_with("/slides") || directory == "slides" => {
			format!("{directory}/_rels/{file}.rels")
		},
		_ => format!("{slide_path}.rels"),
	}
}

fn pptx_shape_text(shape: Node<'_, '_>) -> String {
	let Some(body) = child(shape, "txBody") else {
		return String::new();
	};
	let mut paragraphs = Vec::new();
	for paragraph in body
		.children()
		.filter(|child| child.is_element() && child.tag_name().name() == "p")
	{
		let mut text = String::new();
		for run in paragraph.children().filter(|child| child.is_element()) {
			match run.tag_name().name() {
				"r" | "fld" => {
					for piece in run
						.descendants()
						.filter(|node| node.is_element() && node.tag_name().name() == "t")
					{
						if let Some(piece) = piece.text() {
							text.push_str(piece);
						}
					}
				},
				"br" => text.push('\n'),
				_ => {},
			}
		}
		let text = text.trim();
		if !text.is_empty() {
			paragraphs.push(text.to_string());
		}
	}
	paragraphs.join("\n")
}

fn pptx_is_slide_image_placeholder(shape: Node<'_, '_>) -> bool {
	shape.descendants().any(|node| {
		node.is_element()
			&& node.tag_name().name() == "ph"
			&& attribute(node, "type") == Some("sldImg")
	})
}

fn pptx_table(frame: Node<'_, '_>) -> Option<String> {
	let table = frame
		.descendants()
		.find(|node| node.is_element() && node.tag_name().name() == "tbl")?;
	let mut rows = Vec::new();
	for row in table
		.children()
		.filter(|child| child.is_element() && child.tag_name().name() == "tr")
	{
		let mut cells = Vec::new();
		for cell in row
			.children()
			.filter(|child| child.is_element() && child.tag_name().name() == "tc")
		{
			cells.push(pptx_cell_text(cell));
		}
		if !cells.is_empty() {
			rows.push(cells);
		}
	}
	markdown_table(&rows)
}

fn pptx_cell_text(cell: Node<'_, '_>) -> String {
	let Some(body) = child(cell, "txBody") else {
		return String::new();
	};
	let mut parts = Vec::new();
	for paragraph in body
		.children()
		.filter(|child| child.is_element() && child.tag_name().name() == "p")
	{
		for run in paragraph
			.children()
			.filter(|child| child.is_element() && matches!(child.tag_name().name(), "r" | "fld"))
		{
			let mut text = String::new();
			for piece in run
				.descendants()
				.filter(|node| node.is_element() && node.tag_name().name() == "t")
			{
				if let Some(piece) = piece.text() {
					text.push_str(piece);
				}
			}
			let text = text.trim();
			if !text.is_empty() {
				parts.push(text.to_string());
			}
		}
	}
	parts.join(" ")
}

// ---------------------------------------------------------------------------
// XLSX
// ---------------------------------------------------------------------------

fn convert_xlsx(bytes: &[u8], cancel: &CancellationToken) -> Result<String, DocConvertError> {
	let mut archive = open_archive(bytes)?;
	let mut budget = 0;
	let shared = match read_xml_entry(&mut archive, XLSX_SHARED_STRINGS, &mut budget)? {
		Some(xml) => xlsx_shared_strings(&xml)?,
		None => Vec::new(),
	};
	let workbook = read_xml_entry(&mut archive, XLSX_WORKBOOK, &mut budget)?
		.ok_or_else(|| DocConvertError::failed("Invalid XLSX: missing workbook.xml"))?;
	let workbook = parse_xml(&workbook, "XLSX workbook")?;

	let mut relationships = HashMap::new();
	if let Some(xml) = read_xml_entry(&mut archive, XLSX_RELS, &mut budget)? {
		let document = parse_xml(&xml, "XLSX relationships")?;
		for relationship in document
			.descendants()
			.filter(|node| node.is_element() && node.tag_name().name() == "Relationship")
		{
			if let (Some(id), Some(target)) =
				(attribute(relationship, "Id"), attribute(relationship, "Target"))
			{
				relationships.insert(id.to_string(), target.to_string());
			}
		}
	}

	let mut sections = Vec::new();
	for sheet in workbook
		.descendants()
		.filter(|node| node.is_element() && node.tag_name().name() == "sheet")
	{
		check_cancelled(cancel)?;
		let name = attribute(sheet, "name").unwrap_or("Sheet");
		let Some(target) = relationship_attribute(sheet, "id")
			.and_then(|id| relationships.get(id))
		else {
			continue;
		};
		let path = resolve_zip_target("xl", target);
		let Some(xml) = read_xml_entry(&mut archive, &path, &mut budget)? else {
			continue;
		};
		let rows = xlsx_rows(&xml, &shared)?;
		if rows.is_empty() {
			continue;
		}
		let Some(table) = markdown_table(&rows) else {
			continue;
		};
		sections.push(format!("## {name}"));
		sections.push(table);
	}
	Ok(sections.join("\n\n").trim().to_string())
}

fn xlsx_shared_strings(xml: &str) -> Result<Vec<String>, DocConvertError> {
	let document = parse_xml(xml, "XLSX shared strings")?;
	Ok(document
		.descendants()
		.filter(|node| node.is_element() && node.tag_name().name() == "si")
		.map(|node| xlsx_rich_text(node))
		.collect())
}

fn xlsx_rich_text(node: Node<'_, '_>) -> String {
	if let Some(text) = child(node, "t") {
		return text.text().unwrap_or("").to_string();
	}
	let mut text = String::new();
	for run in node
		.children()
		.filter(|child| child.is_element() && child.tag_name().name() == "r")
	{
		if let Some(piece) = child(run, "t") {
			if let Some(piece) = piece.text() {
				text.push_str(piece);
			}
		}
	}
	text
}

fn xlsx_rows(xml: &str, shared: &[String]) -> Result<Vec<Vec<String>>, DocConvertError> {
	let document = parse_xml(xml, "XLSX worksheet")?;
	let mut rows = Vec::new();
	for row in document
		.descendants()
		.filter(|node| node.is_element() && node.tag_name().name() == "row")
	{
		let mut values = Vec::new();
		for cell in row
			.children()
			.filter(|child| child.is_element() && child.tag_name().name() == "c")
		{
			values.push(xlsx_cell_value(cell, shared));
		}
		if !values.is_empty() {
			rows.push(values);
		}
	}
	Ok(rows)
}

fn xlsx_cell_value(cell: Node<'_, '_>, shared: &[String]) -> String {
	let value = child(cell, "v").and_then(|value| value.text()).unwrap_or("");
	match attribute(cell, "t") {
		Some("s") => value
			.trim()
			.parse::<usize>()
			.ok()
			.and_then(|index| shared.get(index))
			.cloned()
			.unwrap_or_default(),
		Some("inlineStr") => child(cell, "is")
			.map(|node| xlsx_rich_text(node))
			.unwrap_or_default(),
		Some("b") => match value.trim() {
			"1" => "TRUE".to_string(),
			"0" => "FALSE".to_string(),
			_ => String::new(),
		},
		_ => value.to_string(),
	}
}

// ---------------------------------------------------------------------------
// EPUB
// ---------------------------------------------------------------------------

fn convert_epub(bytes: &[u8], cancel: &CancellationToken) -> Result<String, DocConvertError> {
	let mut archive = open_archive(bytes)?;
	let mut budget = 0;
	let container = read_xml_entry(&mut archive, EPUB_CONTAINER, &mut budget)?
		.ok_or_else(|| DocConvertError::failed("Invalid EPUB: missing container.xml"))?;
	let container = parse_xml(&container, "EPUB container")?;
	let opf_path = container
		.descendants()
		.find(|node| node.is_element() && node.tag_name().name() == "rootfile")
		.and_then(|node| attribute(node, "full-path"))
		.map(percent_decode)
		.map(|path| normalize_zip_path(&path))
		.filter(|path| !path.is_empty())
		.ok_or_else(|| DocConvertError::failed("Invalid EPUB: missing rootfile path"))?;
	let base_dir = opf_path
		.rsplit_once('/')
		.map_or("", |(directory, _)| directory);

	let opf = read_xml_entry(&mut archive, &opf_path, &mut budget)?
		.ok_or_else(|| DocConvertError::failed("Invalid EPUB: missing content.opf"))?;
	let opf = parse_xml(&opf, "EPUB package")?;

	let mut title = None;
	let mut creators = Vec::new();
	let mut language = None;
	let mut publisher = None;
	let mut date = None;
	let mut description = None;
	if let Some(metadata) = opf
		.descendants()
		.find(|node| node.is_element() && node.tag_name().name() == "metadata")
	{
		for child in metadata.children().filter(|child| child.is_element()) {
			let text = node_text(child);
			if text.is_empty() {
				continue;
			}
			match child.tag_name().name() {
				"title" => {
					if title.is_none() {
						title = Some(text);
					}
				},
				"creator" => creators.push(text),
				"language" => {
					if language.is_none() {
						language = Some(text);
					}
				},
				"publisher" => {
					if publisher.is_none() {
						publisher = Some(text);
					}
				},
				"date" => {
					if date.is_none() {
						date = Some(text);
					}
				},
				"description" => {
					if description.is_none() {
						description = Some(text);
					}
				},
				_ => {},
			}
		}
	}

	let mut manifest = HashMap::new();
	if let Some(items) = opf
		.descendants()
		.find(|node| node.is_element() && node.tag_name().name() == "manifest")
	{
		for item in items
			.children()
			.filter(|child| child.is_element() && child.tag_name().name() == "item")
		{
			if let (Some(id), Some(href)) =
				(attribute(item, "id"), attribute(item, "href"))
			{
				manifest.insert(id.to_string(), href.to_string());
			}
		}
	}

	let mut spine = Vec::new();
	if let Some(items) = opf
		.descendants()
		.find(|node| node.is_element() && node.tag_name().name() == "spine")
	{
		for item in items
			.children()
			.filter(|child| child.is_element() && child.tag_name().name() == "itemref")
		{
			if let Some(idref) = attribute(item, "idref") {
				spine.push(idref.to_string());
			}
		}
	}

	let mut sections = Vec::new();
	let mut metadata_lines = Vec::new();
	if let Some(title) = &title {
		metadata_lines.push(format!("**Title:** {title}"));
	}
	if !creators.is_empty() {
		metadata_lines.push(format!("**Authors:** {}", creators.join(", ")));
	}
	if let Some(language) = &language {
		metadata_lines.push(format!("**Language:** {language}"));
	}
	if let Some(publisher) = &publisher {
		metadata_lines.push(format!("**Publisher:** {publisher}"));
	}
	if let Some(date) = &date {
		metadata_lines.push(format!("**Date:** {date}"));
	}
	if let Some(description) = &description {
		metadata_lines.push(format!("**Description:** {description}"));
	}
	if !metadata_lines.is_empty() {
		sections.push(metadata_lines.join("\n"));
	}

	for idref in spine {
		check_cancelled(cancel)?;
		let Some(href) = manifest.get(&idref) else {
			continue;
		};
		let path = resolve_zip_target(base_dir, href);
		let Some(xml) = read_xml_entry(&mut archive, &path, &mut budget)? else {
			continue;
		};
		let converted = html_to_markdown_rs::convert(
			&xml,
			None::<html_to_markdown_rs::ConversionOptions>,
		)
		.map_err(|error| {
			DocConvertError::failed(format!("EPUB chapter conversion failed: {error}"))
		})?;
		if converted
			.warnings
			.iter()
			.any(|warning| warning.kind == html_to_markdown_rs::WarningKind::DepthLimitExceeded)
		{
			return Err(DocConvertError::failed(format!(
				"EPUB chapter {path} exceeds the HTML nesting limit"
			)));
		}
		let content = converted.content.unwrap_or_default();
		let content = content.trim();
		if !content.is_empty() {
			sections.push(content.to_string());
		}
	}
	Ok(sections.join("\n\n").trim().to_string())
}

#[cfg(test)]
mod tests {
	use std::io::Write as _;

	use super::*;

	fn archive_bytes(entries: &[(&str, &str)]) -> Vec<u8> {
		let raw: Vec<(&str, &[u8])> = entries
			.iter()
			.map(|(name, body)| (*name, body.as_bytes()))
			.collect();
		archive_raw_bytes(&raw)
	}

	fn archive_raw_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
		let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
		for (name, body) in entries {
			writer
				.start_file(*name, zip::write::SimpleFileOptions::default())
				.expect("start test member");
			writer.write_all(*body).expect("write test member");
		}
		writer.finish().expect("finish test archive").into_inner()
	}

	#[test]
	fn zip_paths_drop_dot_segments_and_parents() {
		assert_eq!(
			normalize_zip_path("/ppt/slides/../media/image1.png"),
			"ppt/media/image1.png"
		);
		assert_eq!(normalize_zip_path("a/./b//c"), "a/b/c");
		assert_eq!(normalize_zip_path("../outside"), "outside");
	}

	#[test]
	fn zip_targets_percent_decode_before_normalizing() {
		assert_eq!(percent_decode("Text/chapter%201.xhtml"), "Text/chapter 1.xhtml");
		assert_eq!(
			resolve_zip_target("OEBPS", "Text/chapter%201.xhtml"),
			"OEBPS/Text/chapter 1.xhtml"
		);
	}

	#[test]
	fn table_cells_escape_pipes_and_breaks() {
		assert_eq!(escape_cell(" a|b\nc "), "a\\|b<br>c");
	}

	#[test]
	fn docx_headings_paragraphs_and_tables_convert() {
		let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Title</w:t></w:r></w:p>
    <w:p><w:r><w:t>Hello </w:t></w:r><w:r><w:t>world</w:t></w:r></w:p>
    <w:tbl>
      <w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
  </w:body>
</w:document>"#;
		let bytes = archive_bytes(&[(DOCX_DOCUMENT, xml)]);
		let markdown = convert_docx(&bytes, &CancellationToken::new()).expect("docx converts");
		assert!(markdown.contains("# Title"), "{markdown}");
		assert!(markdown.contains("Hello world"), "{markdown}");
		assert!(markdown.contains("| A | B |"), "{markdown}");
		assert!(markdown.contains("| 1 | 2 |"), "{markdown}");
	}

	#[test]
	fn utf16le_bom_docx_decodes() {
		let xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body><w:p><w:r><w:t>UTF16 Title</w:t></w:r></w:p></w:body>
</w:document>"#;
		let mut encoded = vec![0xFF, 0xFE];
		for unit in xml.encode_utf16() {
			encoded.extend_from_slice(&unit.to_le_bytes());
		}
		let bytes = archive_raw_bytes(&[(DOCX_DOCUMENT, encoded.as_slice())]);
		let markdown = convert_docx(&bytes, &CancellationToken::new()).expect("utf16 docx converts");
		assert!(markdown.contains("UTF16 Title"), "{markdown}");
	}

	#[test]
	fn docx_nesting_past_limit_fails() {
		let mut xml = String::from(
			r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
		);
		for _ in 0..=MAX_XML_DEPTH {
			xml.push_str("<w:wrapper>");
		}
		for _ in 0..=MAX_XML_DEPTH {
			xml.push_str("</w:wrapper>");
		}
		xml.push_str("</w:body></w:document>");

		let bytes = archive_bytes(&[(DOCX_DOCUMENT, xml.as_str())]);
		let error = convert_docx(&bytes, &CancellationToken::new())
			.expect_err("nesting past the limit must fail");
		assert!(
			matches!(error, DocConvertError::Failed(message) if message.contains("DOCX nesting exceeds")),
			"unexpected DOCX depth error"
		);
	}

	#[test]
	fn epub_html_depth_limit_fails() {
		let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
		let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <manifest><item id="ch1" href="deep.xhtml" media-type="application/xhtml+xml"/></manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"#;
		let chapter = format!(
			"<html><body>{}{}</body></html>",
			"<div>".repeat(1500),
			"</div>".repeat(1500)
		);
		let bytes = archive_bytes(&[
			(EPUB_CONTAINER, container),
			("OEBPS/content.opf", opf),
			("OEBPS/deep.xhtml", chapter.as_str()),
		]);
		let error = convert_epub(&bytes, &CancellationToken::new())
			.expect_err("HTML nesting past the crate limit must fail");
		assert!(
			matches!(error, DocConvertError::Failed(message) if message.contains("exceeds the HTML nesting limit")),
			"unexpected EPUB depth error"
		);
	}

	#[test]
	fn xlsx_sheets_and_shared_strings_convert() {
		let workbook = r#"<?xml version="1.0"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
 xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
		let rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
</Relationships>"#;
		let shared = r#"<?xml version="1.0"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <si><t>Name</t></si><si><r><t>Q</t></r><r><t>ty</t></r></si>
</sst>"#;
		let sheet = r#"<?xml version="1.0"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row><c t="s"><v>0</v></c><c t="s"><v>1</v></c></row>
    <row><c t="inlineStr"><is><t>Widget</t></is></c><c><v>3</v></c></row>
  </sheetData>
</worksheet>"#;
		let bytes = archive_bytes(&[
			(XLSX_WORKBOOK, workbook),
			(XLSX_RELS, rels),
			(XLSX_SHARED_STRINGS, shared),
			("xl/worksheets/sheet1.xml", sheet),
		]);
		let markdown = convert_xlsx(&bytes, &CancellationToken::new()).expect("xlsx converts");
		assert!(markdown.contains("## Sheet1"), "{markdown}");
		assert!(markdown.contains("| Name | Qty |"), "{markdown}");
		assert!(markdown.contains("| Widget | 3 |"), "{markdown}");
	}

	#[test]
	fn pptx_slide_title_body_and_order_convert() {
		let presentation = r#"<?xml version="1.0"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
 xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst>
</p:presentation>"#;
		let rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="slides/slide1.xml"/>
</Relationships>"#;
		let slide = r#"<?xml version="1.0"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
 xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
 xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld><p:spTree>
    <p:sp><p:txBody><a:p><a:r><a:t>Deck Title</a:t></a:r></a:p></p:txBody></p:sp>
    <p:sp><p:txBody><a:p><a:r><a:t>Body text</a:t></a:r></a:p></p:txBody></p:sp>
    <p:pic><p:blipFill><a:blip r:embed="rId2"/></p:blipFill></p:pic>
  </p:spTree></p:cSld>
</p:sld>"#;
		let slide_rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId2" Target="../media/image1.png"/>
</Relationships>"#;
		let bytes = archive_bytes(&[
			(PPTX_PRESENTATION, presentation),
			(PPTX_RELS, rels),
			("ppt/slides/slide1.xml", slide),
			("ppt/slides/_rels/slide1.xml.rels", slide_rels),
			("ppt/media/image1.png", "png"),
		]);
		let markdown = convert_pptx(&bytes, &CancellationToken::new()).expect("pptx converts");
		assert!(markdown.contains("<!-- Slide 1 -->"), "{markdown}");
		assert!(markdown.contains("# Deck Title"), "{markdown}");
		assert!(markdown.contains("Body text"), "{markdown}");
		assert!(
			markdown.contains("<!-- image: ppt/media/image1.png -->"),
			"{markdown}"
		);
	}

	#[test]
	fn epub_metadata_and_spine_chapters_convert() {
		let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
		let opf = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Small Shelf</dc:title>
    <dc:creator>Ada</dc:creator>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="ch1" href="Text/chapter%201.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"#;
		let chapter = r#"<?xml version="1.0"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Chapter One</title><style>p{color:red}</style></head>
  <body><h1>Chapter One</h1><p>Hello <em>EPUB</em></p></body>
</html>"#;
		let bytes = archive_bytes(&[
			(EPUB_CONTAINER, container),
			("OEBPS/content.opf", opf),
			("OEBPS/Text/chapter 1.xhtml", chapter),
		]);
		let markdown = convert_epub(&bytes, &CancellationToken::new()).expect("epub converts");
		assert!(markdown.contains("**Title:** Small Shelf"), "{markdown}");
		assert!(markdown.contains("**Authors:** Ada"), "{markdown}");
		assert!(markdown.contains("# Chapter One"), "{markdown}");
		assert!(markdown.contains("Hello *EPUB*"), "{markdown}");
	}

	#[test]
	fn invalid_pdf_is_reported_as_a_failure() {
		let error = convert_pdf(b"this is not a PDF", &CancellationToken::new())
			.expect_err("invalid PDF must fail");
		assert!(
			matches!(error, DocConvertError::Failed(message) if message.contains("PDF conversion failed")),
			"unexpected error variant"
		);
	}

	#[tokio::test]
	async fn input_size_limit_rejects_oversized_documents() {
		let path = std::env::temp_dir().join(format!(
			"omp-read-doc-limit-{}.pdf",
			std::process::id()
		));
		let file = std::fs::File::create(&path).expect("create oversized fixture");
		file
			.set_len(MAX_DOC_INPUT_BYTES + 1)
			.expect("size oversized fixture");
		drop(file);

		let error = read_bounded(&path)
			.await
			.expect_err("oversized document must be rejected");
		let _ = std::fs::remove_file(&path);
		assert!(
			matches!(error, DocConvertError::Failed(message) if message.contains("too large")),
			"oversized document must report the input limit"
		);
	}

	#[test]
	fn xml_budget_rejects_reads_past_the_total_cap() {
		let bytes = archive_bytes(&[(DOCX_DOCUMENT, "<document/>")]);
		let mut archive = open_archive(&bytes).expect("archive opens");
		let mut budget = MAX_XML_TOTAL_BYTES;
		let error = read_xml_entry(&mut archive, DOCX_DOCUMENT, &mut budget)
			.expect_err("budget exhaustion must fail");
		assert!(
			matches!(error, DocConvertError::Failed(message) if message.contains("total limit")),
			"budget exhaustion must report the total limit"
		);
	}

	#[test]
	fn cancelling_before_conversion_returns_cancelled() {
		let token = CancellationToken::new();
		token.cancel();
		assert!(matches!(
			convert_blocking("docx", b"", &token),
			Err(DocConvertError::Cancelled)
		));
	}
}
