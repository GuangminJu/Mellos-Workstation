use mellos_core::data::paths::{PathError, RelDirPath, RepoRoot};
use mellos_core::data::secret::{DaemonKey, SecretError, SessionToken};
use mellos_core::data::timestamp::{TimestampError, TimestampMs};

#[test]
fn repo_root_normalizes_windows_unc_and_posix_paths() {
    let win = RepoRoot::parse(r"c:\Projects\AGame\").expect("windows drive root");
    assert_eq!(win.as_str(), "C:/Projects/AGame");

    let drive_only = RepoRoot::parse(r"d:\").expect("drive root");
    assert_eq!(drive_only.as_str(), "D:/");

    let unc = RepoRoot::parse(r"\\fileserver\share\repos\agame\").expect("unc path");
    assert_eq!(unc.as_str(), "//fileserver/share/repos/agame");

    let posix = RepoRoot::parse("/srv/repos/agame/").expect("posix path");
    assert_eq!(posix.as_str(), "/srv/repos/agame");
}

#[test]
fn repo_root_rejects_relative_and_traversal_paths() {
    assert_eq!(RepoRoot::parse(""), Err(PathError::Empty));
    assert_eq!(
        RepoRoot::parse("relative/path"),
        Err(PathError::NotAbsolute)
    );
    assert_eq!(RepoRoot::parse("C:relative"), Err(PathError::NotAbsolute));
    assert_eq!(
        RepoRoot::parse(r"C:\Projects\..\Secret"),
        Err(PathError::ParentTraversal)
    );
    assert_eq!(
        RepoRoot::parse("/tmp/a\0b"),
        Err(PathError::ContainsNullByte)
    );
}

#[test]
fn relative_paths_normalize_windows_separators_and_reject_escapes() {
    let dir = RelDirPath::parse(r".\Source\GameCore\Combat\").expect("valid rel dir");
    assert_eq!(dir.as_str(), "Source/GameCore/Combat");
    assert_eq!(dir.depth(), 3);
    assert_eq!(dir.parent().expect("parent").as_str(), "Source/GameCore");

    let root = RelDirPath::parse(".").expect("root dot");
    assert!(root.is_root());
    assert_eq!(root.parent(), None);

    assert!(RelDirPath::parse("Source").unwrap().is_ancestor_of(&dir));
    assert!(!dir.is_ancestor_of(&dir));

    assert_eq!(
        RelDirPath::parse("Source/../../etc"),
        Err(PathError::ParentTraversal)
    );
    assert_eq!(
        RelDirPath::parse("Source/.MELLOS"),
        Err(PathError::ReservedControlDir {
            segment: ".MELLOS".to_owned()
        })
    );
    assert_eq!(
        RelDirPath::parse(".git./hooks"),
        Err(PathError::TrailingDotOrSpace {
            segment: ".git.".to_owned()
        })
    );
    assert_eq!(
        RelDirPath::parse("Source/nul.txt"),
        Err(PathError::DeviceName {
            segment: "nul.txt".to_owned()
        })
    );
    assert_eq!(
        RelDirPath::parse(r"C:\Windows\System32"),
        Err(PathError::AbsoluteNotAllowed)
    );
    assert_eq!(
        RelDirPath::parse("Source/stream:ads"),
        Err(PathError::ForbiddenChar { ch: ':' })
    );
}

#[test]
fn secrets_enforce_minimum_length_constant_time_match_and_never_leak_plaintext() {
    assert_eq!(SessionToken::parse("").unwrap_err(), SecretError::Empty);
    assert_eq!(
        SessionToken::parse("too-short").unwrap_err(),
        SecretError::TooShort { min_len: 16 }
    );
    assert_eq!(
        SessionToken::parse("has space in token 123456").unwrap_err(),
        SecretError::ContainsWhitespaceOrControl
    );

    let raw_token = "tok_super_secret_value_987654321";
    let token = SessionToken::parse(raw_token).expect("valid token");
    assert!(token.matches(raw_token));
    assert!(!token.matches("tok_super_secret_value_987654320"));
    assert!(!token.matches("tok_super_secret_value_9876543210"));
    assert!(!token.matches(""));

    let debug_token = format!("{token:?}");
    assert_eq!(debug_token, "SessionToken([REDACTED])");
    assert!(!debug_token.contains("super_secret"));
    assert!(!debug_token.contains("987654321"));

    let raw_key = "dkey_ultra_private_daemon_key_42";
    let key = DaemonKey::parse(raw_key).expect("valid daemon key");
    assert!(key.matches(raw_key));
    assert!(!key.matches("wrong_key"));

    let debug_key = format!("{key:?}");
    assert_eq!(debug_key, "DaemonKey([REDACTED])");
    assert!(!debug_key.contains("ultra_private"));
}

#[test]
fn timestamp_roundtrips_rfc3339_and_serializes_as_iso_string() {
    let ts = TimestampMs::parse_rfc3339("2026-12-19T03:15:30Z").expect("valid rfc3339");
    assert_eq!(ts.to_rfc3339(), "2026-12-19T03:15:30Z");
    assert_eq!(
        serde_json::to_string(&ts).expect("json timestamp"),
        "\"2026-12-19T03:15:30Z\""
    );

    let frac = TimestampMs::parse_rfc3339("2028-02-29T23:59:59.250Z").expect("leap day");
    assert_eq!(frac.to_rfc3339(), "2028-02-29T23:59:59.250Z");
    assert_eq!(
        serde_json::to_string(&frac).expect("json fractional timestamp"),
        "\"2028-02-29T23:59:59.250Z\""
    );

    assert!(matches!(
        TimestampMs::parse_rfc3339("2026-02-29T00:00:00Z"),
        Err(TimestampError::OutOfRange { .. })
    ));
    assert!(matches!(
        TimestampMs::parse_rfc3339("1969-12-31T23:59:59Z"),
        Err(TimestampError::BeforeUnixEpoch { .. })
    ));
}

#[test]
fn runtime_dir_is_the_named_one_or_mellos_under_local_app_data() {
    use mellos_core::data::daemon_location::{RuntimeDirUnknown, runtime_dir_from};
    use std::path::PathBuf;

    assert_eq!(
        runtime_dir_from(Some(r"C:\runtime"), Some(r"C:\local")),
        Ok(PathBuf::from(r"C:\runtime"))
    );
    assert_eq!(
        runtime_dir_from(Some("  "), Some(r"C:\local")),
        Ok(PathBuf::from(r"C:\local").join("mellos"))
    );
    assert_eq!(runtime_dir_from(None, None), Err(RuntimeDirUnknown));
}
