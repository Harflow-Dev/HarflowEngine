//! The second-precise local time that names a backup, `YYYYmmdd-HHMMSS`.
//!
//! The standard library has no local time zone and this workspace forbids unsafe code, so the
//! local time comes from `/bin/date`; when that cannot be run or does not answer in the expected
//! shape, UTC from the system clock is used.
use std::{
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

fn is_stamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 15
        && bytes[8] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(at, byte)| at == 8 || byte.is_ascii_digit())
}

fn local() -> Option<String> {
    let output = Command::new("/bin/date")
        .arg("+%Y%m%d-%H%M%S")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (output.status.success() && is_stamp(text)).then(|| text.to_owned())
}

/// The proleptic Gregorian date of a day count since 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

pub fn utc_stamp(seconds: i64) -> String {
    let (year, month, day) = civil(seconds.div_euclid(86_400));
    let within = seconds.rem_euclid(86_400);
    let (hour, minute, second) = (within / 3600, within % 3600 / 60, within % 60);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

pub fn backup_stamp() -> String {
    local().unwrap_or_else(|| {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(0));
        utc_stamp(seconds)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_conversion_matches_known_instants() {
        assert_eq!(utc_stamp(0), "19700101-000000");
        assert_eq!(utc_stamp(1_700_000_000), "20231114-221320");
        assert_eq!(utc_stamp(951_782_400), "20000229-000000");
    }

    #[test]
    fn the_stamp_has_the_backup_shape() {
        assert!(is_stamp(&backup_stamp()));
        assert!(!is_stamp("2026-12-13 17:44"));
    }
}
