//! Timing helpers for GPUI background tick loops (midnight rollover, etc.).

use std::time::Duration;

/// Cap per sleep, so waking from OS suspend re-checks the date within an hour.
pub(crate) const MAX_SLEEP_SPAN: Duration = Duration::from_secs(3600);

/// Time from now until the next local midnight (at least one second).
pub(crate) fn until_next_midnight() -> Duration {
    let now = chrono::Local::now();
    let midnight = (now.date_naive() + chrono::Days::new(1)).and_time(chrono::NaiveTime::MIN);
    (midnight - now.naive_local())
        .to_std()
        .unwrap_or_default()
        .max(Duration::from_secs(1))
}
