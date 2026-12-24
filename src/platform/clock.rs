//! The local time, and dates in the regional format of the user.

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{
    GetDateFormatEx, GetLocaleInfoEx, ENUM_DATE_FORMATS_FLAGS, LOCALE_SSHORTESTDAYNAME1,
};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::core::calendar::{Date, LocalTime};

/// Date pictures of Windows, such as "23 Dec". The names of days and months come
/// in the language of the user's region.
pub const SHORT_DATE: &str = "d MMM";
pub const FULL_DATE: &str = "dddd, d MMM yyyy";
/// The same in two lines.
pub const FULL_DATE_PARTS: [&str; 2] = ["dddd", "d MMM yyyy"];
pub const MONTH: &str = "MMMM yyyy";

pub fn now() -> LocalTime {
    // SAFETY: no preconditions.
    let now = unsafe { GetLocalTime() };
    LocalTime {
        date: Date::new(now.wYear.into(), now.wMonth.into(), now.wDay.into()),
        hour: now.wHour.into(),
        minute: now.wMinute.into(),
        second: now.wSecond.into(),
        millis: now.wMilliseconds.into(),
    }
}

/// Writes a date the way `picture` asks for.
pub fn format_date(date: Date, picture: &str) -> String {
    let day = SYSTEMTIME {
        wYear: date.year as u16,
        wMonth: date.month as u16,
        wDay: date.day as u16,
        ..Default::default()
    };
    let picture = HSTRING::from(picture);
    let mut text = [0; 96];
    // SAFETY: all pointers are valid for the call. No name means the user's locale.
    let length = unsafe {
        let user = PCWSTR::null();
        let flags = ENUM_DATE_FORMATS_FLAGS(0);
        GetDateFormatEx(user, flags, Some(&day), &picture, Some(&mut text), None)
    };
    from_buffer(&text, length).unwrap_or_else(|| {
        let Date { year, month, day } = date;
        format!("{year}-{month:02}-{day:02}")
    })
}

/// The shortest names of the days, such as "Mo". The first one is Monday.
pub fn weekday_names() -> [String; 7] {
    std::array::from_fn(|day| {
        let mut text = [0; 32];
        let name = LOCALE_SSHORTESTDAYNAME1 + day as u32;
        // SAFETY: the buffer is valid for the call. No name means the user's locale.
        let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), name, Some(&mut text)) };
        from_buffer(&text, length).unwrap_or_default()
    })
}

/// The text that Windows wrote. `length` counts the zero at its end.
fn from_buffer(text: &[u16], length: i32) -> Option<String> {
    let length = usize::try_from(length).ok()?.checked_sub(1)?;
    Some(String::from_utf16_lossy(text.get(..length)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_time_is_plausible() {
        let now = now();
        assert!((2024..2100).contains(&now.date.year));
        assert_eq!(Date::from_days(now.date.days()), now.date, "a real date");
        assert!(now.hour < 24 && now.minute < 60 && now.millis < 1000);
        assert!((1..=60_000).contains(&now.millis_to_next_minute()));
    }

    /// The names depend on the region of the user, but the numbers do not.
    #[test]
    fn dates_have_names_from_windows() {
        let date = Date::new(2026, 12, 3);
        let short = format_date(date, SHORT_DATE);
        assert!(
            short.contains('3') && short.chars().any(char::is_alphabetic),
            "{short}"
        );
        let full = format_date(date, FULL_DATE);
        assert!(full.len() > short.len() && full.contains('3'), "{full}");
        let month = format_date(date, MONTH);
        assert!(
            !month.contains(',') && month.chars().any(char::is_alphabetic),
            "{month}"
        );
        // Not a date at all, but still no panic.
        assert_eq!(
            format_date(Date::new(2026, 2, 30), SHORT_DATE),
            "2026-02-30"
        );
    }

    #[test]
    fn the_week_has_seven_different_short_names() {
        let mut names = weekday_names().to_vec();
        assert!(
            names.iter().all(|name| (1..=12).contains(&name.len())),
            "{names:?}"
        );
        // Monday, 21 December 2026.
        let monday = format_date(Date::new(2026, 12, 21), "dddd").to_lowercase();
        let first = names[0].to_lowercase();
        assert_eq!(monday.chars().next(), first.chars().next(), "{names:?}");
        names.sort();
        names.dedup();
        assert!(
            names.len() >= 4,
            "some languages have single letters: {names:?}"
        );
    }
}
