use mellos_core::data::language::TranslationDirection;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::rules::translation::TranslationCacheKey;
use rusqlite::{Connection, OptionalExtension, params};

use crate::db::run_in_savepoint;
use crate::error::StoreError;

/// Default total UTF-8 byte cap for persisted translations (64 MiB).
pub const DEFAULT_TRANSLATION_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;

/// Borrowed payload written into `translation_cache`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranslationCacheWrite<'a> {
    pub cache_key: &'a TranslationCacheKey,
    pub source_hash: &'a str,
    pub direction: TranslationDirection,
    pub model_id: &'a str,
    pub prompt_version: u32,
    pub glossary_fingerprint: &'a str,
    pub translated_text: &'a str,
    pub now: TimestampMs,
}

#[derive(Debug)]
pub struct TranslationCacheRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> TranslationCacheRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    /// Returns the cached translation and refreshes its `last_used_at_ms` on hit.
    pub fn get(
        &self,
        cache_key: &TranslationCacheKey,
        now: TimestampMs,
    ) -> Result<Option<String>, StoreError> {
        let now_ms = StoreError::encode_timestamp(now, "translation_cache", "last_used_at_ms")?;
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT translated_text FROM translation_cache WHERE cache_key = ?1",
                [cache_key.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if text.is_some() {
            self.conn.execute(
                "UPDATE translation_cache SET last_used_at_ms = ?1 WHERE cache_key = ?2",
                params![now_ms, cache_key.as_str()],
            )?;
        }
        Ok(text)
    }

    /// Atomically upserts one translation and evicts least-recently-used entries until
    /// `total_bytes() <= max_bytes`. An entry larger than `max_bytes` is not stored (any stale
    /// row for the same key is removed instead) so it neither loops forever nor wipes the cache.
    pub fn put(
        &self,
        entry: &TranslationCacheWrite<'_>,
        max_bytes: usize,
    ) -> Result<(), StoreError> {
        let entry_bytes =
            u64::try_from(entry.translated_text.len()).map_err(|_| StoreError::CorruptRecord {
                table: "translation_cache",
                column: "byte_len",
                detail: "translated_text length exceeds u64".to_owned(),
            })?;
        let max_bytes_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
        let byte_len = StoreError::encode_u64(entry_bytes, "translation_cache", "byte_len")?;
        let now_ms =
            StoreError::encode_timestamp(entry.now, "translation_cache", "last_used_at_ms")?;

        run_in_savepoint(self.conn, || {
            if entry_bytes > max_bytes_u64 {
                self.conn.execute(
                    "DELETE FROM translation_cache WHERE cache_key = ?1",
                    [entry.cache_key.as_str()],
                )?;
                return self.evict_excess(None, max_bytes_u64);
            }

            self.conn.execute(
                "INSERT INTO translation_cache (
                    cache_key, source_hash, direction, target_lang, model_id,
                    prompt_version, glossary_fingerprint, translated_text, byte_len, last_used_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(cache_key) DO UPDATE SET
                    source_hash = excluded.source_hash,
                    direction = excluded.direction,
                    target_lang = excluded.target_lang,
                    model_id = excluded.model_id,
                    prompt_version = excluded.prompt_version,
                    glossary_fingerprint = excluded.glossary_fingerprint,
                    translated_text = excluded.translated_text,
                    byte_len = excluded.byte_len,
                    last_used_at_ms = excluded.last_used_at_ms",
                params![
                    entry.cache_key.as_str(),
                    entry.source_hash,
                    entry.direction.as_str(),
                    entry.direction.target_language().tag(),
                    entry.model_id,
                    i64::from(entry.prompt_version),
                    entry.glossary_fingerprint,
                    entry.translated_text,
                    byte_len,
                    now_ms,
                ],
            )?;

            self.evict_excess(Some(entry.cache_key.as_str()), max_bytes_u64)
        })
    }

    pub fn total_bytes(&self) -> Result<u64, StoreError> {
        let raw: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(byte_len), 0) FROM translation_cache",
            [],
            |row| row.get(0),
        )?;
        StoreError::decode_u64(raw, "translation_cache", "byte_len")
    }

    fn evict_excess(&self, keep_key: Option<&str>, max_bytes: u64) -> Result<(), StoreError> {
        let mut excess = self.total_bytes()?.saturating_sub(max_bytes);
        if excess == 0 {
            return Ok(());
        }

        let mut victims = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT cache_key, byte_len FROM translation_cache
                 WHERE (?1 IS NULL OR cache_key != ?1)
                 ORDER BY last_used_at_ms ASC, cache_key ASC",
            )?;
            let mut rows = stmt.query([keep_key])?;
            while excess > 0 {
                let Some(row) = rows.next()? else {
                    break;
                };
                let victim_key: String = row.get(0)?;
                let raw_len: i64 = row.get(1)?;
                let victim_len = StoreError::decode_u64(raw_len, "translation_cache", "byte_len")?;
                victims.push(victim_key);
                excess = excess.saturating_sub(victim_len);
            }
        }

        let mut delete = self
            .conn
            .prepare("DELETE FROM translation_cache WHERE cache_key = ?1")?;
        for victim_key in &victims {
            delete.execute([victim_key.as_str()])?;
        }
        Ok(())
    }
}
