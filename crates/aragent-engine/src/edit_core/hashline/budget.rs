//! Cumulative expansion budget shared by parsing, clipboard expansion, apply,
//! and the prepared-section state of one `edit` call.
//!
//! Every charge happens *before* the allocation it pays for, so a small input
//! cannot make the tool clone or materialize gigabytes (e.g. one multi-MiB
//! register pasted a thousand times).
//!
//! Portions derived from oh-my-pi hashline (MIT).

/// Resolved edits one call may prepare across all its sections.
pub const MAX_BATCH_EXPANDED_EDITS: usize = 200_000;
/// Prepared text/register bytes one call may retain across its sections.
pub const MAX_BATCH_BYTES: usize = 24 * 1024 * 1024;
/// Named registers retained by one edit-tool session.
pub const MAX_SESSION_REGISTER_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Budget {
	edits: usize,
	bytes: usize,
}

impl Budget {
	pub fn charge_edits(&mut self, edits: usize) -> Result<(), String> {
		self.edits = self.edits.saturating_add(edits);
		if self.edits > MAX_BATCH_EXPANDED_EDITS {
			return Err(format!(
				"this call expands to more than {MAX_BATCH_EXPANDED_EDITS} edits across its sections; \
				 split it into smaller edit calls"
			));
		}
		Ok(())
	}

	pub fn charge_bytes(&mut self, bytes: usize) -> Result<(), String> {
		self.bytes = self.bytes.saturating_add(bytes);
		if self.bytes > MAX_BATCH_BYTES {
			return Err(format!(
				"this call would materialize more than {} MiB of file/register text across its \
				 sections; split it into smaller edit calls",
				MAX_BATCH_BYTES / (1024 * 1024)
			));
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::{Budget, MAX_BATCH_BYTES, MAX_BATCH_EXPANDED_EDITS};

	#[test]
	fn charge_edits_rejects_over_max_batch() {
		// Wave 3 W3-TESTS characterization: at-cap charges pass,
		// cumulative overflow is refused with the split-call guidance.
		let mut budget = Budget::default();
		assert!(budget.charge_edits(MAX_BATCH_EXPANDED_EDITS).is_ok());
		let error = budget
			.charge_edits(1)
			.expect_err("one edit over the cap must fail");
		assert!(error.contains("split it into smaller edit calls"), "{error}");
	}

	#[test]
	fn charge_bytes_rejects_over_max_batch() {
		let mut budget = Budget::default();
		assert!(budget.charge_bytes(MAX_BATCH_BYTES).is_ok());
		let error = budget
			.charge_bytes(1)
			.expect_err("one byte over the cap must fail");
		assert!(error.contains("MiB of file/register text"), "{error}");
		// Independent counters: edits still chargeable after bytes refuse.
		assert!(budget.charge_edits(1).is_ok());
	}
}
