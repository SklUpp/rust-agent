//! Tool naming: exposed names are `mcp__<server>__<tool>`.
//!
//! Server and tool segments use a restricted ASCII charset and may not
//! contain `__`, so the first `__` after the prefix is an unambiguous
//! separator and an exposed name never collides with a built-in tool.

/// Maximum length of a server name segment.
pub const MAX_SERVER_NAME_LEN: usize = 64;
/// Maximum length of a tool name segment.
pub const MAX_TOOL_NAME_LEN: usize = 128;
/// Prefix every exposed MCP tool name carries.
pub const EXPOSED_PREFIX: &str = "mcp__";

/// Why a server/tool name was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NamingError {
	#[error("empty name segment")]
	Empty,
	#[error("name segment exceeds max length {max}: got {len} bytes")]
	TooLong {
		/// The limit that was exceeded.
		max: usize,
		/// Actual byte length.
		len: usize,
	},
	#[error("name segment must not contain '__' (double underscore)")]
	DoubleUnderscore,
	#[error("invalid character {ch:?} in name segment; allowed: A-Z a-z 0-9 '_' '-'")]
	InvalidChar {
		/// Offending character.
		ch: char,
	},
	#[error("exposed name lacks the 'mcp__' prefix")]
	MissingPrefix,
	#[error("exposed name has no '__' separator after the server segment")]
	MissingSeparator,
}

fn validate_segment(segment: &str, max: usize) -> Result<(), NamingError> {
	if segment.is_empty() {
		return Err(NamingError::Empty);
	}
	if segment.len() > max {
		return Err(NamingError::TooLong { max, len: segment.len() });
	}
	if segment.contains("__") {
		return Err(NamingError::DoubleUnderscore);
	}
	for ch in segment.chars() {
		if !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
			return Err(NamingError::InvalidChar { ch });
		}
	}
	Ok(())
}

/// Validate a server name segment.
pub fn validate_server_name(server: &str) -> Result<(), NamingError> {
	validate_segment(server, MAX_SERVER_NAME_LEN)
}

/// Validate a raw (server-local) tool name segment.
pub fn validate_tool_name(tool: &str) -> Result<(), NamingError> {
	validate_segment(tool, MAX_TOOL_NAME_LEN)
}

/// Build the exposed name `mcp__<server>__<tool>`.
pub fn exposed_tool_name(server: &str, tool: &str) -> Result<String, NamingError> {
	validate_server_name(server)?;
	validate_tool_name(tool)?;
	Ok(format!("{EXPOSED_PREFIX}{server}__{tool}"))
}

/// Split an exposed name back into `(server, raw tool)`.
pub fn parse_exposed_tool_name(exposed: &str) -> Result<(String, String), NamingError> {
	let rest = exposed
		.strip_prefix(EXPOSED_PREFIX)
		.ok_or(NamingError::MissingPrefix)?;
	let (server, tool) = rest.split_once("__").ok_or(NamingError::MissingSeparator)?;
	validate_server_name(server)?;
	validate_tool_name(tool)?;
	Ok((server.to_owned(), tool.to_owned()))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn round_trips_valid_names() {
		let exposed = exposed_tool_name("fs-tools", "read_file2").unwrap();
		assert_eq!(exposed, "mcp__fs-tools__read_file2");
		let (server, tool) = parse_exposed_tool_name(&exposed).unwrap();
		assert_eq!(server, "fs-tools");
		assert_eq!(tool, "read_file2");
	}

	#[test]
	fn rejects_separator_injection() {
		// `__` inside a segment would make the exposed name ambiguous.
		assert_eq!(exposed_tool_name("a__b", "tool"), Err(NamingError::DoubleUnderscore));
		assert_eq!(exposed_tool_name("srv", "x__y"), Err(NamingError::DoubleUnderscore));
		assert_eq!(parse_exposed_tool_name("mcp__a__b__c"), Err(NamingError::DoubleUnderscore));
	}

	#[test]
	fn rejects_bad_characters_and_shapes() {
		assert_eq!(exposed_tool_name("", "t"), Err(NamingError::Empty));
		assert_eq!(exposed_tool_name("srv", "a/b"), Err(NamingError::InvalidChar { ch: '/' }));
		assert_eq!(exposed_tool_name("srv name", "t"), Err(NamingError::InvalidChar { ch: ' ' }));
		assert_eq!(parse_exposed_tool_name("read_file"), Err(NamingError::MissingPrefix));
		assert_eq!(parse_exposed_tool_name("mcp__onlyserver"), Err(NamingError::MissingSeparator));
	}
}
