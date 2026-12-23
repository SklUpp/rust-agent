//! Date/cwd reminder injection.
//!
//! Keeps the system prompt byte-stable for prompt caching by riding the
//! per-request date/cwd line on the first user message instead of the system
//! prompt prefix. Port of OMP `session/date-cwd-reminder.ts`.

/// Renders the reminder text for the given local calendar date and cwd.
#[must_use]
pub fn render_date_cwd_reminder(date: &str, cwd: &str) -> String {
	format!(
		"<system-reminder>\nToday: {date}; current working directory: '{cwd}'. Do not repeat this information in your reply.\n</system-reminder>"
	)
}

/// Prepends `reminder` to the first user message content without mutating the
/// input. Returns the input unchanged when empty, when the first message
/// already starts with the reminder, or when there is nothing to attach.
#[must_use]
pub fn inject_date_cwd_reminder(messages: &[String], reminder: &str) -> Vec<String> {
	if messages.is_empty() || reminder.is_empty() {
		return messages.to_vec();
	}
	let Some((index, first)) = messages
		.iter()
		.enumerate()
		.find(|(_, message)| !message.is_empty())
	else {
		return messages.to_vec();
	};
	if first.starts_with(reminder) {
		return messages.to_vec();
	}
	let mut out = messages.to_vec();
	out[index] = format!("{reminder}\n\n{first}");
	out
}

/// Apply the date/cwd reminder when a system prompt is present (skips empty
/// system prompts so no-prompt sessions stay byte-stable).
#[must_use]
pub fn with_date_cwd_reminder(
	system_prompt: Option<&str>,
	messages: &[String],
	date: &str,
	cwd: &str,
) -> Vec<String> {
	if system_prompt.is_none_or(str::is_empty) || messages.is_empty() {
		return messages.to_vec();
	}
	let reminder = render_date_cwd_reminder(date, cwd);
	inject_date_cwd_reminder(messages, &reminder)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn render_matches_omp_template() {
		assert_eq!(
			render_date_cwd_reminder("2026-11-30", "/work"),
			"<system-reminder>\nToday: 2026-11-30; current working directory: '/work'. Do not repeat this information in your reply.\n</system-reminder>"
		);
	}

	#[test]
	fn inject_prepends_once_and_is_idempotent() {
		let reminder = render_date_cwd_reminder("2026-11-30", "/work");
		let messages = vec!["hello".to_string()];
		let once = inject_date_cwd_reminder(&messages, &reminder);
		assert_eq!(once[0], format!("{reminder}\n\nhello"));
		let twice = inject_date_cwd_reminder(&once, &reminder);
		assert_eq!(twice, once);
	}

	#[test]
	fn with_reminder_skips_empty_system_prompt() {
		let messages = vec!["hello".to_string()];
		assert_eq!(with_date_cwd_reminder(None, &messages, "2026-11-30", "/work"), messages);
		assert_eq!(with_date_cwd_reminder(Some(""), &messages, "2026-11-30", "/work"), messages);
		let injected = with_date_cwd_reminder(Some("sys"), &messages, "2026-11-30", "/work");
		assert!(injected[0].starts_with("<system-reminder>"));
		assert!(injected[0].ends_with("hello"));
	}
}
