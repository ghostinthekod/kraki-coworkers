//! Dates and text as the tools hand them to the model.

pub use coworker_core::dates::{age_days, day};

/// `2026-09-27 01:28 UTC` from milliseconds since 1970 (Mattermost's `create_at`). Models misread
/// raw epoch numbers, so tools hand them dates.
pub fn utc_from_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rem / 3600, rem % 3600 / 60)
}

/// Plain text from simple HTML (search previews, page bodies).
pub fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#039;", "'").replace("&lt;", "<").replace("&gt;", ">").split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_milliseconds_become_utc_dates() {
        assert_eq!(utc_from_ms(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc_from_ms(1_790_386_080_000), "2026-09-26 01:28 UTC");
        assert_eq!(utc_from_ms(951_782_400_000), "2000-02-29 00:00 UTC");
    }


    #[test]
    fn html_becomes_plain_text() {
        assert_eq!(strip_html("<p>Procurement &amp; <b>security</b> review.</p>"), "Procurement & security review.");
    }
}
