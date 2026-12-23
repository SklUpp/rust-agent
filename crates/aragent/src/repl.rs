//! `arag repl` line grammar.
//!
//! A line is a turn unless it starts with `/`: `/exit`, `/quit`, `/model`,
//! `/cwd`, `/memory`, `/clear`, `/compact`, `/tree`, `/branch`, `/fork`,
//! `/resume`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplCommand {
	Exit,
	/// `/model <id>` or bare `/model` (show current).
	Model(Option<String>),
	/// `/cwd <path>` or bare `/cwd` (show current).
	Cwd(Option<String>),
	/// `/memory <action> [...]`, same grammar as `arag memory`.
	Memory(Vec<String>),
	/// `/retry`: manually repeat the interrupted turn (asks on stdout when an
	/// unknown tool outcome needs confirmation).
	Retry,
	/// `/clear`: start a fresh model context while keeping session history.
	Clear,
	/// `/compact [focus]`: compact the current model context.
	Compact(Option<String>),
	/// `/tree`: show the session entry tree and active branch.
	Tree,
	/// `/branch [id]`: move the active leaf, or show the current leaf.
	Branch(Option<String>),
	/// `/fork [name]`: copy this session into a new session.
	Fork(Option<String>),
	/// `/resume [id]`: switch to another persisted session.
	Resume(Option<String>),
	Prompt(String),
}

#[must_use]
pub fn parse(line: &str) -> Option<ReplCommand> {
	let trimmed = line.trim();
	if trimmed.is_empty() {
		return None;
	}
	if !trimmed.starts_with('/') {
		return Some(ReplCommand::Prompt(trimmed.to_string()));
	}
	let (command, argument) = match trimmed.split_once(char::is_whitespace) {
		Some((command, argument)) => (command, argument.trim()),
		None => (trimmed, ""),
	};
	let argument = (!argument.is_empty()).then(|| argument.to_string());
	match command {
		"/exit" | "/quit" => Some(ReplCommand::Exit),
		"/model" => Some(ReplCommand::Model(argument)),
		"/cwd" => Some(ReplCommand::Cwd(argument)),
		"/retry" if argument.is_none() => Some(ReplCommand::Retry),
		"/clear" if argument.is_none() => Some(ReplCommand::Clear),
		"/compact" => Some(ReplCommand::Compact(argument)),
		"/tree" if argument.is_none() => Some(ReplCommand::Tree),
		"/branch" => Some(ReplCommand::Branch(argument)),
		"/fork" => Some(ReplCommand::Fork(argument)),
		"/resume" => Some(ReplCommand::Resume(argument)),
		"/memory" => Some(ReplCommand::Memory(
			argument
				.map(|argument| argument.split_whitespace().map(str::to_string).collect())
				.unwrap_or_default(),
		)),
		_ => Some(ReplCommand::Prompt(trimmed.to_string())),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn classifies_commands_and_prompts() {
		assert_eq!(parse("  "), None);
		assert_eq!(parse("/exit"), Some(ReplCommand::Exit));
		assert_eq!(parse("/quit"), Some(ReplCommand::Exit));
		assert_eq!(parse("/model gpt-5"), Some(ReplCommand::Model(Some("gpt-5".into()))));
		assert_eq!(parse("/model"), Some(ReplCommand::Model(None)));
		assert_eq!(parse("/cwd /tmp"), Some(ReplCommand::Cwd(Some("/tmp".into()))));
		assert_eq!(
			parse("/memory create --global keep answers terse"),
			Some(ReplCommand::Memory(vec![
				"create".into(),
				"--global".into(),
				"keep".into(),
				"answers".into(),
				"terse".into(),
			]))
		);
		assert_eq!(parse("/memory"), Some(ReplCommand::Memory(Vec::new())));
		assert_eq!(parse("/retry"), Some(ReplCommand::Retry));
		assert_eq!(parse("/clear"), Some(ReplCommand::Clear));
		assert_eq!(parse("/clear now"), Some(ReplCommand::Prompt("/clear now".into())));
		assert_eq!(parse("/compact"), Some(ReplCommand::Compact(None)));
		assert_eq!(
			parse("/compact keep the auth notes"),
			Some(ReplCommand::Compact(Some("keep the auth notes".into())))
		);
		assert_eq!(parse("/tree"), Some(ReplCommand::Tree));
		assert_eq!(parse("/branch"), Some(ReplCommand::Branch(None)));
		assert_eq!(parse("/branch entry-1"), Some(ReplCommand::Branch(Some("entry-1".into()))));
		assert_eq!(parse("/fork"), Some(ReplCommand::Fork(None)));
		assert_eq!(parse("/fork feature-x"), Some(ReplCommand::Fork(Some("feature-x".into()))));
		assert_eq!(parse("/resume"), Some(ReplCommand::Resume(None)));
		assert_eq!(
			parse("/resume session-1"),
			Some(ReplCommand::Resume(Some("session-1".into())))
		);
		assert_eq!(
			parse("/retry --confirm"),
			Some(ReplCommand::Prompt("/retry --confirm".into()))
		);
		assert_eq!(parse("fix the tests"), Some(ReplCommand::Prompt("fix the tests".into())));
		assert_eq!(
			parse("/unknown stays a prompt"),
			Some(ReplCommand::Prompt("/unknown stays a prompt".into()))
		);
	}
}
