use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use mellos_core::data::paths::RepoRoot;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::workspace::WorkspaceId;
use sha2::{Digest, Sha256};

static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Returns the current UTC wall-clock timestamp as `TimestampMs`.
#[must_use]
pub fn now_timestamp_ms() -> TimestampMs {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| u64::try_from(dur.as_millis()).unwrap_or(u64::MAX));
    TimestampMs::from_epoch_ms(millis)
}

/// Generates a cryptographically strong 256-bit random lowercase hex string (64 chars).
pub fn generate_secret_hex_256() -> Result<String, std::io::Error> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|err| std::io::Error::other(format!("OS CSPRNG failed: {err}")))?;
    Ok(encode_hex_lower(&bytes))
}

/// Generates a unique, sortable identifier with the given domain prefix (e.g. `msg`, `launch`).
#[must_use]
pub fn generate_prefixed_id(prefix: &str) -> String {
    let ts = now_timestamp_ms().as_epoch_ms();
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut rand_bytes = [0u8; 4];
    let _ = getrandom::getrandom(&mut rand_bytes);
    let rand_hex = encode_hex_lower(&rand_bytes);
    format!("{prefix}_{ts:013x}_{seq:04x}_{rand_hex}")
}

/// Generates a typed `NonEmptyText` identifier with the given prefix.
#[must_use]
pub fn generate_non_empty_id(prefix: &str) -> NonEmptyText {
    NonEmptyText::parse(&generate_prefixed_id(prefix))
        .expect("generated prefixed ID is always non-empty")
}

/// Deterministically derives a canonical `WorkspaceId` slug (`ws_<slug>_<hash8>`) from `RepoRoot`.
#[must_use]
pub fn workspace_id_for_root(root: &RepoRoot) -> WorkspaceId {
    let canonical = root.as_str();
    let normalized_for_hash = if cfg!(windows) {
        canonical.to_ascii_lowercase()
    } else {
        canonical.to_owned()
    };

    let digest = Sha256::digest(normalized_for_hash.as_bytes());
    let hash_prefix = encode_hex_lower(&digest[..4]);

    let basename = canonical
        .rsplit('/')
        .find(|seg| !seg.is_empty())
        .unwrap_or("workspace");
    let mut slug = String::new();
    for ch in basename.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == ' ') && !slug.ends_with('-') && !slug.is_empty()
        {
            slug.push('-');
        }
        if slug.len() >= 20 {
            break;
        }
    }
    let slug_trimmed = slug.trim_matches('-');
    let final_slug = if slug_trimmed.is_empty() {
        "repo"
    } else {
        slug_trimmed
    };

    WorkspaceId::parse(&format!("ws_{final_slug}_{hash_prefix}"))
        .expect("derived workspace slug is always valid")
}

#[must_use]
pub fn encode_hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_hex_is_64_hex_chars_and_unique() {
        let a = generate_secret_hex_256().expect("csprng a");
        let b = generate_secret_hex_256().expect("csprng b");
        assert_eq!(a.len(), 64);
        assert_eq!(b.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn workspace_id_is_deterministic_slug() {
        let root = RepoRoot::parse("C:/Projects/AGame").expect("valid repo root");
        let id1 = workspace_id_for_root(&root);
        let id2 = workspace_id_for_root(&root);
        assert_eq!(id1, id2);
        assert!(id1.as_str().starts_with("ws_agame_"));
    }
}
