use std::{
	sync::{
		Arc, Weak,
		atomic::{AtomicU8, Ordering},
	},
	time::{Duration, Instant},
};

use anyhow::{Error, Result};
use tokio::sync::Notify;

#[derive(Debug, Clone, Copy)]
#[repr(u8)]
pub enum AbortReason {
	Unknown = 1,
	Timeout = 2,
	Signal  = 3,
	User    = 4,
}

impl TryFrom<u8> for AbortReason {
	type Error = ();

	fn try_from(value: u8) -> std::result::Result<Self, ()> {
		match value {
			0 => Err(()),
			2 => Ok(Self::Timeout),
			3 => Ok(Self::Signal),
			4 => Ok(Self::User),
			_ => Ok(Self::Unknown),
		}
	}
}

#[derive(Default)]
struct Flag {
	reason:   AtomicU8,
	notifier: Notify,
}

impl Flag {
	fn cause(&self) -> Option<AbortReason> {
		self.reason.load(Ordering::Relaxed).try_into().ok()
	}

	async fn wait(&self) -> AbortReason {
		if let Some(reason) = self.cause() {
			return reason;
		}
		let notified = self.notifier.notified();
		tokio::pin!(notified);
		// Arm the notification *before* re-checking `cause`: `enable` registers
		// this waiter now, so an `abort()` + `notify_waiters()` landing after
		// the check below wakes the future instead of being lost. Without
		// pinning/enabling first, `notify_waiters` could fire while no waiter
		// is registered and `await` would then hang despite `cause()` being set.
		let _ = notified.as_mut().enable();
		if let Some(reason) = self.cause() {
			return reason;
		}
		notified.await;
		self.cause().unwrap_or(AbortReason::Unknown)
	}

	fn abort(&self, reason: AbortReason) {
		// First abort wins: only the caller that flips the sentinel 0 to a
		// reason notifies waiters; later aborts keep the original reason.
		if self
			.reason
			.compare_exchange(0, reason as u8, Ordering::SeqCst, Ordering::SeqCst)
			.is_ok()
		{
			self.notifier.notify_waiters();
		}
	}
}

#[derive(Clone, Default)]
pub struct CancelToken {
	deadline: Option<Instant>,
	flag:     Option<Arc<Flag>>,
}

impl From<()> for CancelToken {
	fn from((): ()) -> Self {
		Self::default()
	}
}

impl CancelToken {
	#[must_use]
	pub fn new(timeout_ms: Option<u32>) -> Self {
		// `Some(0)` disables the timeout (same convention as
		// `ShellExecuteOptions`/`ShellRunOptions::timeout_ms`).
		Self::with_timeout(
			timeout_ms
				.filter(|ms| *ms > 0)
				.map(|ms| Duration::from_millis(u64::from(ms))),
		)
	}

	#[must_use]
	pub fn with_timeout(timeout: Option<Duration>) -> Self {
		Self { deadline: timeout.map(|duration| Instant::now() + duration), flag: None }
	}

	/// Arms the call timeout (if any), keeping an earlier existing
	/// deadline: the run aborts at whichever fires first. `Some(0)`
	/// disables the per-call timeout instead of arming an already
	/// expired deadline.
	pub fn tighten_timeout_ms(&mut self, timeout_ms: Option<u32>) {
		if let Some(ms) = timeout_ms.filter(|ms| *ms > 0) {
			let candidate = Instant::now() + Duration::from_millis(u64::from(ms));
			self.deadline = Some(match self.deadline {
				Some(existing) if existing < candidate => existing,
				_ => candidate,
			});
		}
	}

	pub fn heartbeat(&self) -> Result<()> {
		if let Some(flag) = &self.flag
			&& let Some(reason) = flag.cause()
		{
			return Err(Error::msg(format!("Aborted: {reason:?}")));
		}
		if let Some(deadline) = self.deadline
			&& deadline < Instant::now()
		{
			return Err(Error::msg("Aborted: Timeout"));
		}
		Ok(())
	}

	pub async fn wait(&self) -> AbortReason {
		if let Some(flag) = self.flag.as_ref().and_then(|flag| flag.cause()) {
			return flag;
		}

		let by_flag = async {
			let Some(flag) = self.flag.as_ref() else {
				return std::future::pending().await;
			};
			flag.wait().await
		};

		let by_timeout = async {
			let Some(deadline) = self.deadline else {
				return std::future::pending().await;
			};
			tokio::time::sleep_until(deadline.into()).await;
			AbortReason::Timeout
		};

		tokio::select! {
			reason = by_flag => reason,
			reason = by_timeout => reason,
		}
	}

	pub fn abort_token(&self) -> AbortToken {
		AbortToken(self.flag.as_ref().map(Arc::downgrade))
	}

	pub fn emplace_abort_token(&mut self) -> AbortToken {
		AbortToken(Some(Arc::downgrade(self.flag.get_or_insert_default())))
	}

	#[must_use]
	pub fn aborted(&self) -> bool {
		if let Some(flag) = &self.flag
			&& flag.cause().is_some()
		{
			return true;
		}
		if let Some(deadline) = self.deadline
			&& deadline < Instant::now()
		{
			return true;
		}
		false
	}
}

#[derive(Clone, Default)]
pub struct AbortToken(Option<Weak<Flag>>);

impl AbortToken {
	/// Whether both tokens point at the same abort flag. Used to clear the
	/// shared token only when it still belongs to the run that is finishing.
	#[must_use]
	pub fn same_flag(&self, other: &Self) -> bool {
		match (&self.0, &other.0) {
			(Some(a), Some(b)) => Weak::ptr_eq(a, b),
			_ => false,
		}
	}

	pub fn abort(&self, reason: AbortReason) {
		if let Some(flag) = &self.0
			&& let Some(flag) = flag.upgrade()
		{
			flag.abort(reason);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn first_abort_reason_wins() {
		let flag = Flag::default();
		flag.abort(AbortReason::Timeout);
		flag.abort(AbortReason::User);
		assert!(
			matches!(flag.cause(), Some(AbortReason::Timeout)),
			"the first abort reason must not be overwritten by a later abort",
		);
	}

	#[test]
	fn tighten_timeout_ms_keeps_earlier_deadline() {
		let mut token = CancelToken::new(Some(60_000));
		let original = token.deadline.expect("deadline armed");
		token.tighten_timeout_ms(Some(60_000));
		assert_eq!(token.deadline, Some(original), "a later candidate must not extend the deadline");
		token.tighten_timeout_ms(None);
		assert_eq!(token.deadline, Some(original), "None must be a no-op");
		token.tighten_timeout_ms(Some(0));
		assert_eq!(token.deadline, Some(original), "Some(0) disables the per-call timeout");
		let mut unlimited = CancelToken::new(Some(0));
		assert_eq!(unlimited.deadline, None, "Some(0) never arms an expired deadline");
		unlimited.tighten_timeout_ms(Some(0));
		assert_eq!(unlimited.deadline, None);
		let mut short = CancelToken::new(Some(60_000));
		short.tighten_timeout_ms(Some(1));
		assert!(
			short.deadline.expect("armed") < original,
			"an earlier candidate must tighten the deadline"
		);
	}

	#[tokio::test]
	async fn wait_returns_first_abort_reason() {
		let flag = Arc::new(Flag::default());
		let waiter = {
			let flag = Arc::clone(&flag);
			tokio::spawn(async move { flag.wait().await })
		};
		flag.abort(AbortReason::Signal);
		flag.abort(AbortReason::User);
		let reason = waiter.await.expect("waiter task");
		assert!(
			matches!(reason, AbortReason::Signal),
			"wait must resolve with the first abort reason, got {reason:?}",
		);
	}
}
