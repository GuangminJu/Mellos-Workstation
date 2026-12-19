use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TimestampError {
    #[error("timestamp is not valid RFC 3339 UTC (expected YYYY-MM-DDTHH:MM:SS[.sss]Z): '{raw}'")]
    InvalidFormat { raw: String },
    #[error("timestamp date/time component out of range: '{raw}'")]
    OutOfRange { raw: String },
    #[error("timestamp predates Unix epoch (1970-01-01T00:00:00Z): '{raw}'")]
    BeforeUnixEpoch { raw: String },
}

/// Pure, clock-free Unix epoch milliseconds timestamp with RFC 3339 UTC parsing/formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimestampMs(u64);

impl Serialize for TimestampMs {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_rfc3339())
    }
}

impl TimestampMs {
    #[must_use]
    pub const fn from_epoch_ms(ms: u64) -> Self {
        Self(ms)
    }

    #[must_use]
    pub const fn as_epoch_ms(self) -> u64 {
        self.0
    }

    #[must_use]
    pub const fn is_expired_at(self, now: Self) -> bool {
        now.0 >= self.0
    }

    #[must_use]
    pub const fn is_after(self, earlier: Self) -> bool {
        self.0 > earlier.0
    }

    #[must_use]
    pub const fn checked_add_ms(self, delta_ms: u64) -> Option<Self> {
        match self.0.checked_add(delta_ms) {
            Some(total) => Some(Self(total)),
            None => None,
        }
    }

    /// Parses an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ` or `YYYY-MM-DDTHH:MM:SS.sssZ`).
    pub fn parse_rfc3339(raw: &str) -> Result<Self, TimestampError> {
        let s = raw.trim();
        let bytes = s.as_bytes();
        if bytes.len() < 20 || !bytes.ends_with(b"Z") {
            return Err(TimestampError::InvalidFormat {
                raw: raw.to_owned(),
            });
        }
        if bytes[4] != b'-'
            || bytes[7] != b'-'
            || (bytes[10] != b'T' && bytes[10] != b't')
            || bytes[13] != b':'
            || bytes[16] != b':'
        {
            return Err(TimestampError::InvalidFormat {
                raw: raw.to_owned(),
            });
        }

        let year = parse_digits(&s[0..4], raw)?;
        let month = parse_digits(&s[5..7], raw)?;
        let day = parse_digits(&s[8..10], raw)?;
        let hour = parse_digits(&s[11..13], raw)?;
        let minute = parse_digits(&s[14..16], raw)?;
        let second = parse_digits(&s[17..19], raw)?;

        let millis: u64 = if bytes.len() == 20 {
            0
        } else if bytes[19] == b'.' {
            let frac = &s[20..bytes.len() - 1];
            if frac.is_empty() || frac.len() > 9 || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return Err(TimestampError::InvalidFormat {
                    raw: raw.to_owned(),
                });
            }
            let padded = format!("{frac:0<3}");
            parse_digits(&padded[0..3], raw)?
        } else {
            return Err(TimestampError::InvalidFormat {
                raw: raw.to_owned(),
            });
        };

        if year < 1970 {
            return Err(TimestampError::BeforeUnixEpoch {
                raw: raw.to_owned(),
            });
        }
        if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
            return Err(TimestampError::OutOfRange {
                raw: raw.to_owned(),
            });
        }
        let max_day = days_in_month(year, month);
        if day < 1 || day > max_day {
            return Err(TimestampError::OutOfRange {
                raw: raw.to_owned(),
            });
        }

        let days = days_from_civil(year.cast_signed(), month, day);
        if days < 0 {
            return Err(TimestampError::BeforeUnixEpoch {
                raw: raw.to_owned(),
            });
        }
        let total_secs = days
            .cast_unsigned()
            .checked_mul(86_400)
            .and_then(|d| d.checked_add(hour * 3_600 + minute * 60 + second))
            .ok_or_else(|| TimestampError::OutOfRange {
                raw: raw.to_owned(),
            })?;
        let total_ms = total_secs
            .checked_mul(1_000)
            .and_then(|ms| ms.checked_add(millis))
            .ok_or_else(|| TimestampError::OutOfRange {
                raw: raw.to_owned(),
            })?;
        Ok(Self(total_ms))
    }

    /// Formats as canonical RFC 3339 UTC string (`YYYY-MM-DDTHH:MM:SSZ` or `.sssZ` if sub-second).
    #[must_use]
    pub fn to_rfc3339(self) -> String {
        let total_secs = self.0 / 1_000;
        let millis = self.0 % 1_000;
        let days = (total_secs / 86_400).cast_signed();
        let rem = total_secs % 86_400;
        let hour = rem / 3_600;
        let minute = (rem % 3_600) / 60;
        let second = rem % 60;
        let (year, month, day) = civil_from_days(days);
        if millis == 0 {
            format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
        } else {
            format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
        }
    }
}

fn parse_digits(slice: &str, raw: &str) -> Result<u64, TimestampError> {
    if !slice.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TimestampError::InvalidFormat {
            raw: raw.to_owned(),
        });
    }
    slice
        .parse::<u64>()
        .map_err(|_| TimestampError::InvalidFormat {
            raw: raw.to_owned(),
        })
}

const fn is_leap_year(year: u64) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

const fn days_in_month(year: u64, month: u64) -> u64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Howard Hinnant's Euclidean civil-to-days algorithm (days since 1970-01-01).
const fn days_from_civil(year: i64, month: u64, day: u64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400).cast_unsigned();
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe.cast_signed() - 719_468
}

/// Howard Hinnant's Euclidean days-to-civil algorithm (days since 1970-01-01).
const fn civil_from_days(days_since_epoch: i64) -> (i64, u64, u64) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097).cast_unsigned();
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe.cast_signed() + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d)
}
