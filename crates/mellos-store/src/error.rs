use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("unsupported database schema version {found} (max supported: {supported})")]
    UnsupportedSchemaVersion { found: u32, supported: u32 },
    #[error("corrupt stored record in table '{table}', column '{column}': {detail}")]
    CorruptRecord {
        table: &'static str,
        column: &'static str,
        detail: String,
    },
    #[error("json serialization/deserialization failed for '{context}': {source}")]
    Json {
        context: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("requested record not found in '{table}'")]
    NotFound { table: &'static str },
}
