//! How each line of a log starts: ISO 8601 local time with microseconds and the UTC offset, then the process id and the
//! source in brackets, e.g. `2001-02-03T00:49:16.123456-08:00 [pid 1234 xiu]`.
//!
//! std alone gives the wall clock; the offset comes from the OS: `SystemTimeToTzSpecificLocalTime` on Windows
//! (windows-sys) and `localtime_r`'s `tm_gmtoff` on Unix (libc).

/// `unix_micros` (microseconds since 1970, UTC) shown at `offset_secs` east of UTC:
/// `2001-02-03T00:49:16.123456-08:00`.
pub fn format(unix_micros: i64, offset_secs: i32) -> String {
    let local = unix_micros + i64::from(offset_secs) * 1_000_000;
    let secs = local.div_euclid(1_000_000);
    let micros = local.rem_euclid(1_000_000);
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let of_day = secs.rem_euclid(86_400);
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let off = offset_secs.unsigned_abs() / 60; // whole minutes, as ISO 8601 writes an offset
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{micros:06}{sign}{:02}:{:02}",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60,
        off / 60,
        off % 60
    )
}

/// A line's start for `source` in this process: `<stamp> [pid N source]`.
pub fn prefix(source: &str) -> String {
    format!("{} [pid {} {source}]", now(), std::process::id())
}

/// A log record's line after `prefix`: `<prefix> LEVEL target: message`, the message's further lines indented by
/// two spaces (so a multi-line message never reads as a dated line of its own).
pub fn record_line(prefix: &str, level: &str, target: &str, message: &str) -> String {
    let message = message.replace("\r\n", "\n").replace('\r', "\n");
    format!(
        "{prefix} {level} {target}: {}",
        message.replace('\n', "\n  ")
    )
}

/// One `log` record written as env_logger's format writes it (xiu-app's `init_log`): `record_line` after this
/// process's `prefix(source)`, one line feed at its end.
pub fn write_record(
    out: &mut dyn std::io::Write,
    source: &str,
    record: &log::Record<'_>,
) -> std::io::Result<()> {
    let message = record.args().to_string();
    writeln!(
        out,
        "{}",
        record_line(
            &prefix(source),
            record.level().as_str(),
            record.target(),
            &message
        )
    )
}

/// The time now in the logs' form (local, microseconds, its offset).
pub fn now() -> String {
    let micros = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    format(micros, local_offset(micros.div_euclid(1_000_000)))
}

/// This machine's offset east of UTC, in seconds, at `unix_secs` (its daylight saving time then counted).
#[cfg(unix)]
pub fn local_offset(unix_secs: i64) -> i32 {
    // `.ok()`: on 64-bit Linux time_t is i64 and the conversion cannot fail, and an irrefutable `let Ok(..) else`
    // is a lint (irrefutable_let_patterns) that CI's `-D warnings` refuses; on 32-bit time_t it can
    let Some(t) = libc::time_t::try_from(unix_secs).ok() else {
        return 0;
    };
    // SAFETY: `tm` is a plain C struct that localtime_r fills; both pointers are valid for the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return 0;
    }
    i32::try_from(tm.tm_gmtoff).unwrap_or(0)
}

/// This machine's offset east of UTC, in seconds, at `unix_secs` (its daylight saving time then counted): the UTC
/// time turned into the current zone's local time by Windows, and the two compared.
#[cfg(windows)]
pub fn local_offset(unix_secs: i64) -> i32 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTime;

    let (year, month, day) = civil_from_days(unix_secs.div_euclid(86_400));
    let of_day = unix_secs.rem_euclid(86_400);
    let (Ok(year), Ok(hour), Ok(minute), Ok(second)) = (
        u16::try_from(year),
        u16::try_from(of_day / 3600),
        u16::try_from(of_day % 3600 / 60),
        u16::try_from(of_day % 60),
    ) else {
        return 0;
    };
    let utc = SYSTEMTIME {
        wYear: year,
        wMonth: month as u16,
        wDayOfWeek: 0,
        wDay: day as u16,
        wHour: hour,
        wMinute: minute,
        wSecond: second,
        wMilliseconds: 0,
    };
    let mut local = SYSTEMTIME { ..utc };
    // SAFETY: a null zone is the current one; both SYSTEMTIMEs are valid for the call.
    if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) } == 0 {
        return 0;
    }
    let local_secs = days_from_civil(
        i64::from(local.wYear),
        u32::from(local.wMonth),
        u32::from(local.wDay),
    ) * 86_400
        + i64::from(local.wHour) * 3600
        + i64::from(local.wMinute) * 60
        + i64::from(local.wSecond);
    i32::try_from(local_secs - unix_secs).unwrap_or(0)
}

/// Neither Unix nor Windows: UTC.
#[cfg(not(any(unix, windows)))]
pub fn local_offset(_unix_secs: i64) -> i32 {
    0
}

/// The (year, month, day) of `days` since 1970-01-01 (Howard Hinnant's civil_from_days).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// The days since 1970-01-01 of a (year, month, day) (Howard Hinnant's days_from_civil).
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_written_local_with_microseconds_and_its_offset() {
        // 2001-02-03T08:49:16.123456Z
        let at = 981_190_156_123_456;
        assert_eq!(format(at, -8 * 3600), "2001-02-03T00:49:16.123456-08:00");
        assert_eq!(format(at, 0), "2001-02-03T08:49:16.123456+00:00");
        assert_eq!(
            format(at, 5 * 3600 + 1800),
            "2001-02-03T14:19:16.123456+05:30"
        );
        assert_eq!(
            format(at - 123_456, -8 * 3600),
            "2001-02-03T00:49:16.000000-08:00"
        ); // always six digits
    }

    #[test]
    fn days_go_over_midnight_years_and_leap_days() {
        assert_eq!(format(0, 0), "1970-01-01T00:00:00.000000+00:00");
        assert_eq!(format(0, -3600), "1969-12-31T23:00:00.000000-01:00");
        assert_eq!(format(-1, 0), "1969-12-31T23:59:59.999999+00:00");
        // 29 February 2028, noon UTC
        assert_eq!(
            format(1_835_438_400_000_000, 0),
            "2028-02-29T12:00:00.000000+00:00"
        );
        for days in [-1_000_000, -1, 0, 1, 19_000, 20_791, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn a_records_line_has_the_prefix_level_and_target_and_its_further_lines_indented() {
        let prefix = "2001-02-03T00:49:16.123456-08:00 [pid 1234 xiu]";
        assert_eq!(
            record_line(prefix, "INFO", "xiu_app::window", "closed (exit code 0)"),
            "2001-02-03T00:49:16.123456-08:00 [pid 1234 xiu] INFO xiu_app::window: closed (exit code 0)"
        );
        assert_eq!(
            record_line(prefix, "WARN", "wgpu", "first\r\nsecond\nthird"),
            format!("{prefix} WARN wgpu: first\n  second\n  third")
        );
    }

    #[test]
    fn the_prefix_names_the_pid_and_the_source_after_the_stamp() {
        let line = prefix("xiu");
        let (stamp, rest) = line.split_once(' ').unwrap();
        assert_eq!(rest, format!("[pid {} xiu]", std::process::id()));
        let b = stamp.as_bytes();
        assert_eq!(
            stamp.len(),
            "2001-02-03T00:49:16.123456-08:00".len(),
            "{stamp}"
        );
        assert_eq!(
            (b[4], b[7], b[10], b[13], b[16], b[19]),
            (b'-', b'-', b'T', b':', b':', b'.')
        );
        assert!(b[26] == b'+' || b[26] == b'-', "{stamp}");
        assert!(stamp[20..26].bytes().all(|c| c.is_ascii_digit()), "{stamp}");
    }

    #[test]
    fn a_log_record_is_written_as_one_stamped_line_naming_the_source() {
        let mut out = Vec::new();
        let record = log::Record::builder()
            .args(format_args!("the first frame\nits size"))
            .level(log::Level::Info)
            .target("xiu_app::window")
            .build();
        write_record(&mut out, "xiu", &record).unwrap();
        let text = String::from_utf8(out).unwrap();
        let (stamp, rest) = text.split_once(' ').unwrap();
        assert_eq!(
            stamp.len(),
            "2001-02-03T00:49:16.123456-08:00".len(),
            "{text}"
        );
        assert_eq!(
            rest,
            format!(
                "[pid {}] INFO xiu_app::window: the first frame\n  its size\n",
                format_args!("{} xiu", std::process::id())
            )
        );
    }

    /// Windows' own word on this zone: GetTimeZoneInformation's standard and daylight offsets this year, against a
    /// January and a July instant (one of them in daylight saving time where the zone has it). An offset of 0 (UTC)
    /// in a zone that is not UTC fails.
    #[cfg(windows)]
    #[test]
    fn the_offset_is_the_zones_own_in_january_and_july() {
        use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};

        // SAFETY: a zeroed TIME_ZONE_INFORMATION is valid for the call to fill.
        let mut tz: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        let got = unsafe { GetTimeZoneInformation(&mut tz) };
        assert_ne!(got, u32::MAX, "GetTimeZoneInformation failed");
        let standard = -(tz.Bias + tz.StandardBias) * 60;
        let daylight = if tz.DaylightDate.wMonth == 0 {
            standard
        } else {
            -(tz.Bias + tz.DaylightBias) * 60
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let (year, _, _) = civil_from_days(now.div_euclid(86_400));
        let january = days_from_civil(year, 1, 15) * 86_400 + 12 * 3600;
        let july = days_from_civil(year, 7, 15) * 86_400 + 12 * 3600;
        let mut seen = [local_offset(january), local_offset(july)];
        let mut zone = [standard, daylight];
        seen.sort_unstable();
        zone.sort_unstable();
        assert_eq!(seen, zone);
    }

    /// Unix: the C library's own word (tm_gmtoff) for a January and a July instant, as the stamp reads it.
    #[cfg(unix)]
    #[test]
    fn the_offset_is_the_zones_own_in_january_and_july() {
        // 15 January and 15 July of a year at noon UTC, as i64 and as time_t (no conversion: time_t is i64 on 64-bit)
        let ats: [i64; 2] = [1_768_478_400, 1_784_116_800];
        let ts: [libc::time_t; 2] = [1_768_478_400, 1_784_116_800];
        for (at, t) in ats.into_iter().zip(ts) {
            // SAFETY: `tm` is a plain C struct that localtime_r fills.
            let mut tm: libc::tm = unsafe { std::mem::zeroed() };
            assert!(!unsafe { libc::localtime_r(&t, &mut tm) }.is_null());
            assert_eq!(Ok(local_offset(at)), i32::try_from(tm.tm_gmtoff));
        }
    }

    #[test]
    fn the_offset_is_whole_minutes_within_a_day() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        for at in [now, 1_796_374_156, 1_782_000_000] {
            let offset = local_offset(at);
            assert!(offset.abs() <= 14 * 3600 && offset % 60 == 0, "{offset}");
        }
    }
}
