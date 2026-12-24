//! Dates, months and minutes of the Gregorian calendar, as pure arithmetic.

/// A day. Months and days count from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Month {
    pub year: i32,
    pub month: u32,
}

/// The moment that a clock on the wall shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub date: Date,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
}

/// Six weeks hold every month, wherever it begins.
pub const WEEKS: usize = 6;

/// The years that Windows has names for.
const FIRST_YEAR: i32 = 1601;
const LAST_YEAR: i32 = 9999;

impl Date {
    pub const fn new(year: i32, month: u32, day: u32) -> Self {
        Self { year, month, day }
    }

    /// Days since 1 January 1970.
    ///
    /// The year begins in March here, so that a leap day is its last day. All
    /// months before it have the same length in every year.
    pub fn days(self) -> i64 {
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let (era, year) = (year.div_euclid(400), year.rem_euclid(400));
        let month = (i64::from(self.month) + 9) % 12;
        let day = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        era * 146_097 + year * 365 + year / 4 - year / 100 + day - 719_468
    }

    /// The date that is this many days after 1 January 1970.
    pub fn from_days(days: i64) -> Self {
        let days = days + 719_468;
        let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
        let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
        let day = day - (365 * year + year / 4 - year / 100);
        let month = (5 * day + 2) / 153;
        let day = day - (153 * month + 2) / 5 + 1;
        let month = if month < 10 { month + 3 } else { month - 9 };
        let year = era * 400 + year + i64::from(month <= 2);
        Self::new(year as i32, month as u32, day as u32)
    }

    /// 0 is Monday, and 6 is Sunday.
    pub fn weekday(self) -> usize {
        // 1 January 1970 was a Thursday.
        (self.days() + 3).rem_euclid(7) as usize
    }

    pub fn month(self) -> Month {
        Month::new(self.year, self.month)
    }
}

impl Month {
    pub const fn new(year: i32, month: u32) -> Self {
        Self { year, month }
    }

    pub fn first_day(self) -> Date {
        Date::new(self.year, self.month, 1)
    }

    pub fn next(self) -> Self {
        match self.month {
            12 if self.year >= LAST_YEAR => self,
            12 => Self::new(self.year + 1, 1),
            month => Self::new(self.year, month + 1),
        }
    }

    pub fn previous(self) -> Self {
        match self.month {
            1 if self.year <= FIRST_YEAR => self,
            1 => Self::new(self.year - 1, 12),
            month => Self::new(self.year, month - 1),
        }
    }

    /// The days of a calendar page, row by row. Each row begins with a Monday. The
    /// first and the last row may have days of the months around this one.
    pub fn page(self) -> [Date; 7 * WEEKS] {
        let first = self.first_day();
        let monday = first.days() - first.weekday() as i64;
        std::array::from_fn(|index| Date::from_days(monday + index as i64))
    }
}

/// The time as the digits of a clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reading {
    /// A clock with twice 12 hours has no zero before the 9.
    pub hour: [Option<u8>; 2],
    pub minute: [u8; 2],
    /// "AM" or "PM", if there is a need for it.
    pub half: Option<&'static str>,
}

impl Reading {
    pub fn hour_text(&self) -> String {
        self.hour.iter().flatten().map(u8::to_string).collect()
    }

    pub fn minute_text(&self) -> String {
        self.minute.iter().map(u8::to_string).collect()
    }
}

impl LocalTime {
    pub fn reading(&self, is_24h: bool) -> Reading {
        let digits = |number: u32| [(number / 10 % 10) as u8, (number % 10) as u8];
        let hour = match self.hour % 12 {
            _ if is_24h => self.hour,
            0 => 12,
            hour => hour,
        };
        let [tens, ones] = digits(hour);
        Reading {
            hour: [Some(tens).filter(|tens| is_24h || *tens > 0), Some(ones)],
            minute: digits(self.minute),
            half: (!is_24h).then_some(if self.hour < 12 { "AM" } else { "PM" }),
        }
    }

    /// "20:42", or "8:42 PM".
    pub fn clock(&self, is_24h: bool) -> String {
        let reading = self.reading(is_24h);
        let time = format!("{}:{}", reading.hour_text(), reading.minute_text());
        match reading.half {
            Some(half) => format!("{time} {half}"),
            None => time,
        }
    }

    /// Until another minute begins. Never 0.
    pub fn millis_to_next_minute(&self) -> u32 {
        // A leap second would count from 60.
        let passed = self.second.min(59) * 1000 + self.millis.min(999);
        60_000 - passed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn is_leap(year: i32) -> bool {
        year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
    }

    /// Counts one day after the other, the way a person would.
    #[test]
    fn dates_and_day_numbers_agree_for_centuries() {
        let mut date = Date::new(1600, 1, 1);
        let mut days = date.days();
        while date.year < 2801 {
            assert_eq!((date.days(), Date::from_days(days)), (days, date));
            let length = match date.month {
                2 if is_leap(date.year) => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            date = match (date.month, date.day) {
                (12, 31) => Date::new(date.year + 1, 1, 1),
                (month, day) if day == length => Date::new(date.year, month + 1, 1),
                (month, day) => Date::new(date.year, month, day + 1),
            };
            days += 1;
        }
        assert_eq!(Date::new(1970, 1, 1).days(), 0);
        assert_eq!(Date::new(2000, 3, 1).days(), 11_017);
    }

    #[test]
    fn leap_days_exist_only_in_leap_years() {
        for (year, last) in [
            (1900, 28), // divisible by 100
            (2000, 29), // divisible by 400
            (2023, 28),
            (2024, 29),
            (2026, 28),
            (2100, 28),
        ] {
            let eve = Date::from_days(Date::new(year, 3, 1).days() - 1);
            assert_eq!(eve, Date::new(year, 2, last));
        }
    }

    #[test]
    fn weekdays_count_from_monday() {
        for (date, weekday) in [
            (Date::new(1970, 1, 1), 3),
            (Date::new(2000, 1, 1), 5),
            (Date::new(2024, 2, 29), 3),
            (Date::new(2026, 12, 21), 0),
            (Date::new(2026, 12, 23), 2),
            (Date::new(2026, 12, 27), 6),
            (Date::new(1601, 1, 1), 0),
        ] {
            assert_eq!(date.weekday(), weekday, "{date:?}");
        }
    }

    #[test]
    fn months_wrap_around_the_year() {
        let december = Month::new(2026, 12);
        assert_eq!(december.next(), Month::new(2027, 1));
        assert_eq!(december.next().previous(), december);
        assert_eq!(december.previous(), Month::new(2026, 11));
        let mut month = december;
        (0..30).for_each(|_| month = month.next());
        assert_eq!(month, Month::new(2029, 6));
        (0..30).for_each(|_| month = month.previous());
        assert_eq!(month, december);
        // Windows cannot name what is beyond.
        let (first, last) = (Month::new(1601, 1), Month::new(9999, 12));
        assert_eq!((first.previous(), last.next()), (first, last));
    }

    #[test]
    fn a_page_shows_the_whole_month_and_begins_with_a_monday() {
        let mut month = Month::new(1999, 1);
        while month.year < 2032 {
            let page = month.page();
            for (index, date) in page.iter().enumerate() {
                assert_eq!(date.weekday(), index % 7, "{date:?}");
            }
            for pair in page.windows(2) {
                assert_eq!(pair[1].days(), pair[0].days() + 1);
            }
            let own = page.iter().filter(|date| date.month() == month);
            let length = month.next().first_day().days() - month.first_day().days();
            assert_eq!(own.count() as i64, length, "{month:?}");
            let first = page.iter().position(|date| *date == month.first_day());
            assert!(first.unwrap() < 7, "in the first row");
            month = month.next();
        }
    }

    #[test]
    fn pages_have_the_right_days_around_the_month() {
        // December 2026 begins on a Tuesday.
        let page = Month::new(2026, 12).page();
        assert_eq!(page[0], Date::new(2026, 11, 30));
        assert_eq!(page[1], Date::new(2026, 12, 1));
        assert_eq!(page[23], Date::new(2026, 12, 23), "a Wednesday");
        assert_eq!(page[41], Date::new(2027, 1, 10));
        // February 2027 has exactly four weeks, from Monday to Sunday.
        let page = Month::new(2027, 2).page();
        assert_eq!(page[0], Date::new(2027, 2, 1));
        assert_eq!(page[27], Date::new(2027, 2, 28));
        assert_eq!(page[28], Date::new(2027, 3, 1));
        // A leap day.
        let page = Month::new(2028, 2).page();
        assert_eq!(page[1], Date::new(2028, 2, 1));
        assert_eq!(page[29], Date::new(2028, 2, 29));
    }

    fn at(hour: u32, minute: u32, second: u32, millis: u32) -> LocalTime {
        LocalTime {
            date: Date::new(2026, 12, 23),
            hour,
            minute,
            second,
            millis,
        }
    }

    #[test]
    fn the_clock_has_24_or_twice_12_hours() {
        for (hour, minute, day, half) in [
            (0, 0, "00:00", "12:00 AM"),
            (1, 5, "01:05", "1:05 AM"),
            (11, 59, "11:59", "11:59 AM"),
            (12, 0, "12:00", "12:00 PM"),
            (13, 7, "13:07", "1:07 PM"),
            (20, 42, "20:42", "8:42 PM"),
            (23, 59, "23:59", "11:59 PM"),
        ] {
            let time = at(hour, minute, 0, 0);
            assert_eq!(time.clock(true), day);
            assert_eq!(time.clock(false), half);
            let (reading, digits) = (time.reading(true), time.reading(false));
            let text = format!("{}:{}", reading.hour_text(), reading.minute_text());
            assert_eq!((text.as_str(), reading.half), (day, None));
            assert_eq!(digits.half, half.split(' ').next_back());
        }
    }

    /// The clock wakes up once a minute, when the minute is over.
    #[test]
    fn the_next_minute_begins_after_the_rest_of_this_one() {
        for (second, millis, left) in [
            (0, 0, 60_000),
            (0, 1, 59_999),
            (30, 500, 29_500),
            (59, 999, 1),
            (60, 0, 1_000), // a leap second
        ] {
            assert_eq!(at(20, 42, second, millis).millis_to_next_minute(), left);
        }
    }
}
