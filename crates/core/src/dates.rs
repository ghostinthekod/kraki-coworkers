//! Dates as the platform hands them around: ISO timestamps from the systems, ages in days.

/// The date part (YYYY-MM-DD) of an ISO timestamp; the whole string if it is shorter.
pub fn day(timestamp: &str) -> &str {
    timestamp.get(..10).unwrap_or(timestamp)
}

/// Whole days between an ISO date (YYYY-MM-DD...) and now.
pub fn age_days(date: &str) -> Option<i64> {
    let mut p = date.get(..10)?.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    Some(crate::token::now() as i64 / 86_400 - (days_from_civil(y, m, d) - days_from_civil(1970, 1, 1)))
}

/// Days since year 0 for a civil date (enough to subtract two dates).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let (y, m) = if m <= 2 { (y - 1, m + 12) } else { (y, m) };
    365 * y + y / 4 - y / 100 + y / 400 + (153 * (m - 3) + 2) / 5 + d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_ages() {
        assert_eq!(day("2026-09-01T10:00:00Z"), "2026-09-01");
        assert_eq!(day("2026"), "2026");
        assert_eq!(day("2026-09-0é"), "2026-09-0é", "never slices inside a character");
        let days_since_epoch = crate::token::now() as i64 / 86_400;
        assert_eq!(age_days("1970-01-01T00:00:00Z"), Some(days_since_epoch));
        assert_eq!(age_days("1970-03-01"), Some(days_since_epoch - 59));
        assert!(age_days("garbage").is_none());
    }
}
