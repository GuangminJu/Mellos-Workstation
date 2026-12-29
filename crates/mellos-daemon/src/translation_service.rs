//! Dual-lane translation service with SQLite LRU caching, single-flight deduplication,
//! glossary merging, technical span protection, and 1:1 placeholder restoration verification.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mellos_core::data::daemon_location::{translator_dir, user_glossary_path};
use mellos_core::data::glossary::Glossary;
use mellos_core::data::language::TranslationDirection;
use mellos_core::parse::glossary_parser::parse_glossary_toml;
use mellos_core::rules::translation::{
    TRANSLATION_PROMPT_VERSION, TRANSLATOR_MODEL_ID, TranslationCacheKey, build_translation_prompt,
    needs_translation, protect_spans, source_hash,
};
use mellos_store::db::StoreConnection;
use mellos_store::translation_cache::{
    DEFAULT_TRANSLATION_CACHE_MAX_BYTES, TranslationCacheRepository, TranslationCacheWrite,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::id_gen::now_timestamp_ms;
use crate::translator_worker::{ActiveTranslatorJobs, TranslatorLane, TranslatorLauncher};

/// Lane priority for local translation requests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationPriority {
    #[default]
    Interactive,
    Background,
}

/// One translated text item returned by `POST /api/v1/workspaces/{id}/translate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TranslatedItem {
    pub source_hash: String,
    pub translated_text: String,
    pub cached: bool,
}

type InFlightTx = watch::Sender<Option<Result<String, String>>>;

struct InFlightGuard {
    key: TranslationCacheKey,
    map: Arc<Mutex<BTreeMap<TranslationCacheKey, InFlightTx>>>,
    tx: Option<InFlightTx>,
}

impl InFlightGuard {
    fn finish(mut self, result: Result<String, String>) {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(result));
        }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            self.map
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&self.key);
            let _ = tx.send(Some(Err("translation cancelled".to_owned())));
        }
    }
}

/// Coordinates dual-lane local translation (`Interactive` + `Background`), SQLite LRU caching,
/// glossary loading, and single-flight deduplication.
#[derive(Debug)]
pub struct TranslationService {
    data_dir: PathBuf,
    store: Arc<Mutex<StoreConnection>>,
    interactive_lane: TranslatorLane,
    background_lane: TranslatorLane,
    active_jobs: Arc<ActiveTranslatorJobs>,
    in_flight: Arc<Mutex<BTreeMap<TranslationCacheKey, InFlightTx>>>,
    shutdown: watch::Receiver<bool>,
}

impl TranslationService {
    #[must_use]
    pub fn new(
        data_dir: PathBuf,
        store: Arc<Mutex<StoreConnection>>,
        launcher: Arc<dyn TranslatorLauncher>,
        shutdown: watch::Receiver<bool>,
    ) -> Self {
        let active_jobs = Arc::new(ActiveTranslatorJobs::default());
        let dir = translator_dir(&data_dir);
        let interactive_lane =
            TranslatorLane::new(dir.clone(), Arc::clone(&launcher), Arc::clone(&active_jobs));
        let background_lane = TranslatorLane::new(dir, launcher, Arc::clone(&active_jobs));
        Self {
            data_dir,
            store,
            interactive_lane,
            background_lane,
            active_jobs,
            in_flight: Arc::new(Mutex::new(BTreeMap::new())),
            shutdown,
        }
    }

    /// Synchronously terminates every live translator worker process tree.
    pub fn shutdown_all(&self) {
        self.active_jobs.terminate_all();
    }

    /// Loads `Glossary::builtin()` overlaid with optional `<data_dir>/glossary.toml`.
    /// Falls back gracefully to the built-in glossary if the user file is missing or invalid.
    #[must_use]
    pub fn load_glossary(&self) -> Glossary {
        let builtin = Glossary::builtin();
        let path = user_glossary_path(&self.data_dir);
        let Ok(raw) = fs::read_to_string(&path) else {
            return builtin;
        };
        let parsed = match parse_glossary_toml(&raw) {
            Ok(glossary) => glossary,
            Err(err) => {
                eprintln!(
                    "mellosd: ignoring invalid user glossary '{}': {err}",
                    path.display()
                );
                return builtin;
            }
        };
        match builtin.merge(&parsed) {
            Ok(merged) => merged,
            Err(err) => {
                eprintln!(
                    "mellosd: ignoring conflicting user glossary '{}': {err}",
                    path.display()
                );
                builtin
            }
        }
    }

    /// Synchronous cache lookup for one segment. Returns `Some(text)` if the segment needs no
    /// translation or is already cached in SQLite; `None` on cache miss.
    #[must_use]
    pub fn lookup_cached(&self, text: &str, direction: TranslationDirection) -> Option<String> {
        if !needs_translation(text, direction) {
            return Some(text.to_owned());
        }
        let glossary = self.load_glossary();
        let relevant = glossary.relevant_for(text, direction);
        let cache_key = TranslationCacheKey::compute(
            direction,
            text,
            TRANSLATOR_MODEL_ID,
            TRANSLATION_PROMPT_VERSION,
            relevant.fingerprint(),
        );
        self.read_cache(&cache_key)
    }

    /// Translates one text segment through the full protect → cache → single-flight → worker →
    /// restore (+1 retry on placeholder corruption) → cache-put pipeline.
    pub async fn translate_text(
        &self,
        text: &str,
        direction: TranslationDirection,
        priority: TranslationPriority,
        refresh: bool,
    ) -> Result<TranslatedItem, String> {
        let hash = source_hash(text);
        if !needs_translation(text, direction) {
            return Ok(TranslatedItem {
                source_hash: hash,
                translated_text: text.to_owned(),
                cached: true,
            });
        }

        let glossary = self.load_glossary();
        let relevant = glossary.relevant_for(text, direction);
        let cache_key = TranslationCacheKey::compute(
            direction,
            text,
            TRANSLATOR_MODEL_ID,
            TRANSLATION_PROMPT_VERSION,
            relevant.fingerprint(),
        );

        if !refresh && let Some(hit) = self.read_cache(&cache_key) {
            return Ok(TranslatedItem {
                source_hash: hash,
                translated_text: hit,
                cached: true,
            });
        }

        if !refresh {
            let existing = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&cache_key)
                .map(watch::Sender::subscribe);
            if let Some(mut waiter) = existing {
                let res = waiter
                    .wait_for(Option::is_some)
                    .await
                    .map_err(|_| "in-flight translation cancelled".to_owned())?
                    .clone()
                    .unwrap_or_else(
                        || Err("in-flight translation produced no result".to_owned()),
                    )?;
                return Ok(TranslatedItem {
                    source_hash: hash,
                    translated_text: res,
                    cached: false,
                });
            }
        }

        let guard = if refresh {
            None
        } else {
            let (tx, _rx) = watch::channel(None);
            self.in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(cache_key.clone(), tx.clone());
            Some(InFlightGuard {
                key: cache_key.clone(),
                map: Arc::clone(&self.in_flight),
                tx: Some(tx),
            })
        };

        let result = self
            .run_protected_translation(text, direction, &relevant, priority)
            .await;

        if let Ok(ref translated) = result {
            self.write_cache(
                &cache_key,
                &hash,
                direction,
                relevant.fingerprint(),
                translated,
            );
        }

        if let Some(guard) = guard {
            guard.finish(result.clone());
        }

        result.map(|translated_text| TranslatedItem {
            source_hash: hash,
            translated_text,
            cached: false,
        })
    }

    async fn run_protected_translation(
        &self,
        text: &str,
        direction: TranslationDirection,
        relevant: &mellos_core::data::glossary::RelevantGlossary,
        priority: TranslationPriority,
    ) -> Result<String, String> {
        let protected = protect_spans(text);
        let prompt = build_translation_prompt(protected.text(), direction, relevant);
        let lane = match priority {
            TranslationPriority::Interactive => &self.interactive_lane,
            TranslationPriority::Background => &self.background_lane,
        };

        let first_raw = lane.translate(&prompt, self.shutdown.clone()).await?;
        match protected.restore(&first_raw) {
            Ok(restored) => Ok(restored),
            Err(first_err) => {
                // Retry once when placeholder tokens were dropped or corrupted.
                let retry_prompt = format!(
                    "{prompt}\n\nIMPORTANT: Your previous attempt corrupted a placeholder ({first_err}). \
                     Preserve every placeholder token verbatim."
                );
                let second_raw = lane.translate(&retry_prompt, self.shutdown.clone()).await?;
                protected.restore(&second_raw).map_err(|second_err| {
                    format!("translation corrupted protected spans after retry: {second_err}")
                })
            }
        }
    }

    fn read_cache(&self, cache_key: &TranslationCacheKey) -> Option<String> {
        let guard = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        TranslationCacheRepository::new(guard.conn())
            .get(cache_key, now_timestamp_ms())
            .ok()
            .flatten()
    }

    fn write_cache(
        &self,
        cache_key: &TranslationCacheKey,
        src_hash: &str,
        direction: TranslationDirection,
        glossary_fingerprint: &str,
        translated_text: &str,
    ) {
        let guard = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let write = TranslationCacheWrite {
            cache_key,
            source_hash: src_hash,
            direction,
            model_id: TRANSLATOR_MODEL_ID,
            prompt_version: TRANSLATION_PROMPT_VERSION,
            glossary_fingerprint,
            translated_text,
            now: now_timestamp_ms(),
        };
        if let Err(err) = TranslationCacheRepository::new(guard.conn())
            .put(&write, DEFAULT_TRANSLATION_CACHE_MAX_BYTES)
        {
            eprintln!("mellosd: failed caching translation: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use mellos_adapters::adapter::LaunchSpec;
    use mellos_core::data::language::BossLanguage;
    use mellos_core::data::node::AgentKind;

    use super::*;

    #[derive(Debug)]
    struct ScriptLauncher {
        script: PathBuf,
    }

    impl TranslatorLauncher for ScriptLauncher {
        fn worker_launch(&self, translator_dir: &Path) -> LaunchSpec {
            let (program, args) = if cfg!(windows) {
                (
                    PathBuf::from("powershell.exe"),
                    vec![
                        "-NoProfile".to_owned(),
                        "-ExecutionPolicy".to_owned(),
                        "Bypass".to_owned(),
                        "-File".to_owned(),
                        self.script.display().to_string(),
                    ],
                )
            } else {
                (PathBuf::from("sh"), vec![self.script.display().to_string()])
            };
            LaunchSpec {
                agent: AgentKind::Agy,
                program,
                args,
                working_dir: translator_dir.to_path_buf(),
                env: BTreeMap::new(),
                secret_env: Vec::new(),
            }
        }

        fn cleanup_launch(&self, _: &Path, _: &str) -> Option<LaunchSpec> {
            None
        }
    }

    fn write_placeholder_retry_stub(dir: &Path) -> PathBuf {
        let script = dir.join(if cfg!(windows) {
            "retry_stub.ps1"
        } else {
            "retry_stub.sh"
        });
        if cfg!(windows) {
            fs::write(
                &script,
                r#"
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$okToken = [string][char]0x27E6 + 'M0' + [string][char]0x27E7
$prefix = [string][char]0x5DF2 + [string][char]0x7FFB + [string][char]0x8BD1 + ': '
[Console]::Out.WriteLine('{"event":"init","conversation_id":"conv-retry-1"}')
$turn = 0
while ($null -ne ($line = [Console]::In.ReadLine())) {
    $turn++
    $obj = $line | ConvertFrom-Json
    $content = [string]$obj.message.content
    if ($content -match "ALWAYS_CORRUPT") {
        $resp = "broken without placeholder"
    } elseif ($content -match "CORRUPT_ONCE" -and -not ($content -match "IMPORTANT:")) {
        $resp = "missing token on first try"
    } else {
        $resp = $prefix + $okToken
    }
    $out = @{
        event = "result"
        result = @{
            status = "SUCCESS"
            conversation_id = "conv-retry-1"
            response = $resp
            usage = @{ input_tokens = 100 }
            num_turns = $turn
        }
    } | ConvertTo-Json -Compress
    [Console]::Out.WriteLine($out)
    [Console]::Out.Flush()
}
"#,
            )
            .expect("write retry stub");
        } else {
            fs::write(
                &script,
                "#!/bin/sh\necho '{\"event\":\"init\",\"conversation_id\":\"conv-retry-1\"}'\nturn=0\nwhile IFS= read -r line; do\n  turn=$((turn+1))\n  case \"$line\" in\n    *ALWAYS_CORRUPT*) resp='broken' ;;\n    *IMPORTANT:*) resp='已翻译: ⟦M0⟧' ;;\n    *CORRUPT_ONCE*) resp='missing' ;;\n    *) resp='已翻译: ⟦M0⟧' ;;\n  esac\n  echo \"{\\\"event\\\":\\\"result\\\",\\\"result\\\":{\\\"status\\\":\\\"SUCCESS\\\",\\\"conversation_id\\\":\\\"conv-retry-1\\\",\\\"response\\\":\\\"$resp\\\",\\\"usage\\\":{\\\"input_tokens\\\":100},\\\"num_turns\\\":$turn}}\"\ndone\n",
            )
            .expect("write sh stub");
        }
        script
    }

    #[tokio::test]
    async fn placeholder_corruption_retries_once_and_never_caches_dirty_output() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(Mutex::new(StoreConnection::open_in_memory().expect("db")));
        let script = write_placeholder_retry_stub(dir.path());
        let (_tx, rx) = watch::channel(false);
        let svc = TranslationService::new(
            dir.path().to_path_buf(),
            Arc::clone(&store),
            Arc::new(ScriptLauncher { script }),
            rx,
        );
        let to_zh = TranslationDirection::ToBoss(BossLanguage::SimplifiedChinese);

        // 1. Corrupt once -> retries and succeeds, then hits cache on repeat.
        let ok = svc
            .translate_text(
                "CORRUPT_ONCE check `foo()`",
                to_zh,
                TranslationPriority::Interactive,
                false,
            )
            .await
            .expect("retry succeeds");
        assert!(!ok.cached);
        assert_eq!(ok.translated_text, "已翻译: `foo()`");

        let cached = svc
            .translate_text(
                "CORRUPT_ONCE check `foo()`",
                to_zh,
                TranslationPriority::Interactive,
                false,
            )
            .await
            .expect("cached hit");
        assert!(cached.cached);
        assert_eq!(cached.translated_text, "已翻译: `foo()`");

        // 2. Always corrupt -> fails after retry and must NOT cache dirty output.
        let failed = svc
            .translate_text(
                "ALWAYS_CORRUPT check `bar()`",
                to_zh,
                TranslationPriority::Interactive,
                false,
            )
            .await;
        assert!(failed.is_err());
        assert_eq!(
            svc.lookup_cached("ALWAYS_CORRUPT check `bar()`", to_zh),
            None
        );

        // 3. Invalid user glossary gracefully degrades to built-in default.
        fs::write(user_glossary_path(dir.path()), "not valid toml = [").expect("bad glossary");
        assert_eq!(svc.load_glossary(), Glossary::builtin());

        svc.shutdown_all();
    }
}
