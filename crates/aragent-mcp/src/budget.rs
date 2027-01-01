//! Schema/token budget primitives (`mcp.max_schema_tokens` +
//! allow/deny tool lists).
//!
//! Token estimation is a deterministic heuristic (ceil(bytes / 4) of
//! the canonical JSON), not a tokenizer: it is stable across runs and
//! good enough to keep a hostile or bloated server from flooding the
//! model's context with tool schemas. The engine layer decides what
//! happens to oversized results (e.g. spilling to its artifact store);
//! this crate only classifies.

use serde_json::Value;

use crate::config::canonical_json;

/// Estimate the token count of `text` (~4 bytes/token, minimum 1 for
/// non-empty input).
pub fn estimate_tokens(text: &str) -> usize {
	if text.is_empty() {
		return 0;
	}
	text.len().div_ceil(4).max(1)
}

/// Estimate the token cost of a JSON value from its canonical form.
pub fn estimate_value_tokens(value: &Value) -> usize {
	estimate_tokens(&canonical_json(value))
}

/// Why a tool was kept out of the exposed set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BudgetRejection {
	/// Tool is on the deny list.
	DenyListed,
	/// Allow list is non-empty and the tool is not on it.
	NotAllowListed,
	/// Schema exceeds `max_schema_tokens`.
	SchemaTooLarge {
		/// Estimated schema tokens.
		estimated: usize,
		/// Configured maximum.
		max:       usize,
	},
}

/// Tool exposure budget.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolBudget {
	/// Maximum estimated tokens per tool schema. `0` means unlimited.
	pub max_schema_tokens: usize,
	/// Raw server tool names to expose. Empty means "all except deny".
	pub allow_tools:       Vec<String>,
	/// Raw server tool names never to expose or call.
	pub deny_tools:        Vec<String>,
}

/// Outcome of filtering a tool list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetReport {
	/// Raw names that passed.
	pub kept:     Vec<String>,
	/// `(raw name, reason)` for rejected tools.
	pub rejected: Vec<(String, BudgetRejection)>,
}

impl ToolBudget {
	/// Classify one tool by name + input schema.
	pub fn check(&self, raw_name: &str, input_schema: &Value) -> Result<(), BudgetRejection> {
		self.check_descriptor(raw_name, input_schema, None)
	}

	/// Classify one tool by name + both schemas. The token budget
	/// counts input *and* output schema estimates together.
	pub fn check_descriptor(
		&self,
		raw_name: &str,
		input_schema: &Value,
		output_schema: Option<&Value>,
	) -> Result<(), BudgetRejection> {
		if self.deny_tools.iter().any(|t| t == raw_name) {
			return Err(BudgetRejection::DenyListed);
		}
		if !self.allow_tools.is_empty() && !self.allow_tools.iter().any(|t| t == raw_name) {
			return Err(BudgetRejection::NotAllowListed);
		}
		if self.max_schema_tokens > 0 {
			let mut estimated = estimate_value_tokens(input_schema);
			if let Some(output_schema) = output_schema {
				estimated += estimate_value_tokens(output_schema);
			}
			if estimated > self.max_schema_tokens {
				return Err(BudgetRejection::SchemaTooLarge { estimated, max: self.max_schema_tokens });
			}
		}
		Ok(())
	}

	/// Allow/deny check for a call. The schema-token budget is
	/// enforced separately at listing time
	/// ([`Self::check_descriptor`]) and again at call time against
	/// the cached listing estimate (`client::check_call_gate`).
	pub fn check_callable(&self, raw_name: &str) -> Result<(), BudgetRejection> {
		if self.deny_tools.iter().any(|t| t == raw_name) {
			return Err(BudgetRejection::DenyListed);
		}
		if !self.allow_tools.is_empty() && !self.allow_tools.iter().any(|t| t == raw_name) {
			return Err(BudgetRejection::NotAllowListed);
		}
		Ok(())
	}

	/// Filter `(raw name, input schema)` pairs, preserving order.
	pub fn filter<'a>(&self, tools: impl IntoIterator<Item = (&'a str, &'a Value)>) -> BudgetReport {
		let mut report = BudgetReport { kept: Vec::new(), rejected: Vec::new() };
		for (name, schema) in tools {
			match self.check(name, schema) {
				Ok(()) => report.kept.push(name.to_owned()),
				Err(reason) => report.rejected.push((name.to_owned(), reason)),
			}
		}
		report
	}
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn estimates_tokens_deterministically() {
		assert_eq!(estimate_tokens(""), 0);
		assert_eq!(estimate_tokens("abcd"), 1);
		assert_eq!(estimate_tokens("abcde"), 2);
		assert_eq!(estimate_value_tokens(&json!({"a": 1})), estimate_tokens("{\"a\":1}"));
	}

	#[test]
	fn deny_wins_and_allow_list_restricts() {
		let budget = ToolBudget {
			max_schema_tokens: 0,
			allow_tools:       vec!["read".to_owned()],
			deny_tools:        vec!["read".to_owned()],
		};
		assert_eq!(budget.check("read", &json!({})), Err(BudgetRejection::DenyListed));
		assert_eq!(budget.check("write", &json!({})), Err(BudgetRejection::NotAllowListed));
		let open = ToolBudget::default();
		assert!(open.check("anything", &json!({})).is_ok());
	}

	#[test]
	fn schema_budget_rejects_oversized_schemas() {
		let big = json!({"type": "object", "properties": {"x": {"description": "y".repeat(400)}}});
		let budget = ToolBudget { max_schema_tokens: 16, ..ToolBudget::default() };
		match budget.check("big", &big) {
			Err(BudgetRejection::SchemaTooLarge { estimated, max }) => {
				assert!(estimated > max);
				assert_eq!(max, 16);
			},
			other => panic!("expected SchemaTooLarge, got {other:?}"),
		}
		// 0 = unlimited.
		let unlimited = ToolBudget::default();
		assert!(unlimited.check("big", &big).is_ok());
	}

	#[test]
	fn filter_preserves_order_and_reports() {
		let budget = ToolBudget { deny_tools: vec!["evil".to_owned()], ..ToolBudget::default() };
		let a = json!({});
		let report = budget.filter([("read", &a), ("evil", &a), ("write", &a)]);
		assert_eq!(report.kept, ["read", "write"]);
		assert_eq!(report.rejected, [("evil".to_owned(), BudgetRejection::DenyListed)]);
	}
}
