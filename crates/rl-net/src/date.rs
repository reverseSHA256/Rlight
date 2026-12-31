//! Date parsing for cookies (RFC 6265 rules) and HTTP dates.
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

/// Seconds since the epoch.
pub fn parse(s: &str) -> Option<f64> {
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    for t in s.split(|c: char| !(c.is_ascii_alphanumeric() || c == ':')).filter(|t| !t.is_empty()) {
        let digits = t.bytes().take_while(u8::is_ascii_digit).count();
        if time.is_none() && t.contains(':') {
            let mut p = t.split(':').map(|x| x.parse::<i64>().ok());
            if let (Some(Some(h)), Some(Some(m)), Some(Some(s))) = (p.next(), p.next(), p.next()) {
                if h > 23 || m > 59 || s > 60 { return None }
                time = Some(h * 3600 + m * 60 + s);
            }
        } else if day.is_none() && (1..=2).contains(&digits) {
            day = t[..digits].parse::<i64>().ok();
        } else if month.is_none() && digits == 0 && t.len() >= 3 && t.is_ascii() {
            let k = t[..3].to_ascii_lowercase();
            month = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|m| *m == k).map(|p| p as i64 + 1);
        } else if year.is_none() && (digits == 2 || digits == 4) {
            year = t[..digits].parse::<i64>().ok().map(|y| if digits == 4 { y } else if y >= 70 { 1900 + y } else { 2000 + y });
        }
    }
    let (time, d, m, y) = (time?, day?, month?, year?);
    if !(1..=31).contains(&d) || y < 1601 { return None }
    Some((days_from_civil(y, m, d) * 86400 + time) as f64)
}
