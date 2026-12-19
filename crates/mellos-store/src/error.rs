use mellos_core::data::timestamp::TimestampMs;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(
        "unsupported database schema version {found} (this build reads {current} and migrates from {oldest})"
    )]
    UnsupportedSchemaVersion {
        found: u32,
        oldest: u32,
        current: u32,
    },
    #[error("corrupt stored record in table '{table}', column '{column}': {detail}")]
    CorruptRecord {
        table: &'static str,
        column: &'static str,
        detail: String,
    },
    #[error("requested record not found in '{table}'")]
    NotFound { table: &'static str },
}

impl StoreError {
    pub(crate) fn decode_u64(
        raw: i64,
        table: &'static str,
        column: &'static str,
    ) -> Result<u64, Self> {
        u64::try_from(raw).map_err(|_| Self::CorruptRecord {
            table,
            column,
            detail: format!("negative integer value {raw} cannot be decoded as unsigned"),
        })
    }

    pub(crate) fn decode_timestamp(
        raw: i64,
        table: &'static str,
        column: &'static str,
    ) -> Result<TimestampMs, Self> {
        Ok(TimestampMs::from_epoch_ms(Self::decode_u64(
            raw, table, column,
        )?))
    }

    pub(crate) fn encode_u64(
        value: u64,
        table: &'static str,
        column: &'static str,
    ) -> Result<i64, Self> {
        i64::try_from(value).map_err(|_| Self::CorruptRecord {
            table,
            column,
            detail: format!("unsigned value {value} exceeds SQLite i64 range"),
        })
    }

    pub(crate) fn encode_timestamp(
        ts: TimestampMs,
        table: &'static str,
        column: &'static str,
    ) -> Result<i64, Self> {
        Self::encode_u64(ts.as_epoch_ms(), table, column)
    }
}
