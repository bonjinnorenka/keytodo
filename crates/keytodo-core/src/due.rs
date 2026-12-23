use std::fmt;

use jiff::{
    Timestamp,
    civil::{Date, DateTime},
    tz::TimeZone,
};

use crate::{Error, Result};

const KEY_FORMAT: &str = "%Y%m%dT%H%M%SZ";

/// タスクの期限。秒精度のUTC時刻として保持する。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Due(Timestamp);

impl Due {
    pub fn new(timestamp: Timestamp) -> Result<Self> {
        let year = timestamp.to_zoned(TimeZone::UTC).year();
        if !(0..=9999).contains(&year) {
            return Err(Error::Validation(format!("due year out of range: {year}")));
        }
        Timestamp::from_second(timestamp.as_nanosecond().div_euclid(1_000_000_000) as i64)
            .map(Self)
            .map_err(|e| Error::Validation(format!("due out of range: {e}")))
    }

    pub fn timestamp(self) -> Timestamp {
        self.0
    }

    pub(crate) fn to_key(self) -> String {
        self.0
            .to_zoned(TimeZone::UTC)
            .strftime(KEY_FORMAT)
            .to_string()
    }

    pub(crate) fn from_key(value: &str) -> Option<Self> {
        let datetime = DateTime::strptime(KEY_FORMAT, value).ok()?;
        Self::new(datetime.to_zoned(TimeZone::UTC).ok()?.timestamp()).ok()
    }
}

/// ISO 8601 (UTC)。
impl fmt::Display for Due {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// ユーザーが入力した期限。UTCへの変換にはタイムゾーンが必要。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueInput {
    /// 日付のみ。その日の23:59として扱う。
    Date(Date),
    /// オフセットなしの日時。
    Local(DateTime),
    /// 時刻が一意に定まる日時。
    Instant(Timestamp),
}

impl DueInput {
    pub(crate) fn resolve(self, time_zone: &TimeZone) -> Result<Due> {
        let local = match self {
            Self::Instant(timestamp) => return Due::new(timestamp),
            Self::Local(datetime) => datetime,
            Self::Date(date) => date.at(23, 59, 0, 0),
        };
        let zoned = local
            .to_zoned(time_zone.clone())
            .map_err(|e| Error::Validation(format!("due out of range: {e}")))?;
        Due::new(zoned.timestamp())
    }
}

/// `2026-12-24`、`2026-12-24T18:00`、`2026-12-24T18:00:00+09:00` の形式を受け付ける。
impl std::str::FromStr for DueInput {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        if let Ok(timestamp) = value.parse::<Timestamp>() {
            return Ok(Self::Instant(timestamp));
        }
        // jiffのDateは日時文字列の時刻部分を黙って捨てるため、日付のみの形式を先に判別する。
        if value.len() == 10 {
            if let Ok(date) = Date::strptime("%Y-%m-%d", value) {
                return Ok(Self::Date(date));
            }
        } else if value.contains(['T', 't', ' '])
            && !value.ends_with(['Z', 'z', ']'])
            && let Ok(datetime) = value.parse::<DateTime>()
        {
            return Ok(Self::Local(datetime));
        }
        Err(Error::Validation(format!(
            "due must be a date (2026-12-24) or a date-time (2026-12-24T18:00 or 2026-12-24T18:00:00+09:00): {value:?}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(value: &str, tz: &str) -> String {
        value
            .parse::<DueInput>()
            .unwrap()
            .resolve(&TimeZone::get(tz).unwrap())
            .unwrap()
            .to_key()
    }

    #[test]
    fn date_only_becomes_2359_in_the_configured_time_zone() {
        assert_eq!(resolve("2026-12-24", "Asia/Tokyo"), "20261224T145900Z");
        assert_eq!(resolve("2026-12-24", "UTC"), "20261224T235900Z");
        // 夏時間
        assert_eq!(
            resolve("2026-07-01", "America/New_York"),
            "20260702T035900Z"
        );
    }

    #[test]
    fn date_times_are_normalized_to_utc_seconds() {
        assert_eq!(
            resolve("2026-12-24T18:00", "Asia/Tokyo"),
            "20261224T090000Z"
        );
        assert_eq!(
            resolve("2026-12-24T18:00:30.9+09:00", "UTC"),
            "20261224T090030Z"
        );
        assert_eq!(
            resolve("2026-12-24T18:00:00Z", "Asia/Tokyo"),
            "20261224T180000Z"
        );
    }

    #[test]
    fn invalid_values_are_rejected() {
        for value in [
            "",
            "tomorrow",
            "2026-02-30",
            "2026-12-24T25:00",
            "20261224",
            "2026-12-24T18:00+25:99",
        ] {
            assert!(value.parse::<DueInput>().is_err(), "{value}");
        }
    }

    #[test]
    fn key_round_trip() {
        let due = Due::from_key("20261224T145900Z").unwrap();
        assert_eq!(due.to_key(), "20261224T145900Z");
        assert_eq!(due.to_string(), "2026-12-24T14:59:00Z");
        assert!(Due::from_key("20261324T145900Z").is_none());
    }
}
