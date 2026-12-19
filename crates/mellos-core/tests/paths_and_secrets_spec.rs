use mellos_core::data::paths::{DirSegment, PathError, RelDirPath, RelFilePath, RelGlob, RepoRoot};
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

    let file = RelFilePath::parse(r"Source\GameCore\Combat\Damage.cpp").expect("valid file");
    assert_eq!(file.as_str(), "Source/GameCore/Combat/Damage.cpp");
    assert_eq!(file.file_name(), "Damage.cpp");
    assert_eq!(file.extension(), Some("cpp"));
    assert_eq!(file.parent_dir(), dir);
    assert!(dir.contains_file(&file));

    assert_eq!(
        RelFilePath::parse("../outside.rs"),
        Err(PathError::ParentTraversal)
    );
    assert_eq!(
        RelFilePath::parse("Source/../../etc/passwd"),
        Err(PathError::ParentTraversal)
    );
    assert_eq!(
        RelFilePath::parse(".git/HEAD"),
        Err(PathError::ReservedControlDir {
            segment: ".git".to_owned()
        })
    );
    assert_eq!(
        RelFilePath::parse("Source/.GIT/config"),
        Err(PathError::ReservedControlDir {
            segment: ".GIT".to_owned()
        })
    );
    assert_eq!(
        RelFilePath::parse("Source/.mellos/node.toml"),
        Err(PathError::ReservedControlDir {
            segment: ".mellos".to_owned()
        })
    );
    assert_eq!(
        RelFilePath::parse("Source/.MELLOS/node.toml"),
        Err(PathError::ReservedControlDir {
            segment: ".MELLOS".to_owned()
        })
    );
    assert_eq!(
        RelFilePath::parse(".git./HEAD"),
        Err(PathError::TrailingDotOrSpace {
            segment: ".git.".to_owned()
        })
    );
    assert_eq!(
        RelFilePath::parse("Source/nul.txt"),
        Err(PathError::DeviceName {
            segment: "nul.txt".to_owned()
        })
    );
    assert_eq!(
        RelFilePath::parse("/etc/passwd"),
        Err(PathError::AbsoluteNotAllowed)
    );
    assert_eq!(
        RelFilePath::parse(r"C:\Windows\System32\cmd.exe"),
        Err(PathError::AbsoluteNotAllowed)
    );
    assert_eq!(
        RelFilePath::parse("Source/GameCore/"),
        Err(PathError::TrailingSlashOnFile)
    );
    assert_eq!(
        RelFilePath::parse("."),
        Err(PathError::RootNotAllowedForFile)
    );
    assert_eq!(
        RelFilePath::parse("Source/stream:ads.txt"),
        Err(PathError::ForbiddenChar { ch: ':' })
    );
}

#[test]
fn dir_segment_rejects_separators_and_reserved_names() {
    assert_eq!(DirSegment::parse("a/b"), Err(PathError::SeparatorInSegment));
    assert_eq!(
        DirSegment::parse(".mellos"),
        Err(PathError::ReservedControlDir {
            segment: ".mellos".to_owned()
        })
    );
    assert_eq!(DirSegment::parse(".."), Err(PathError::ParentTraversal));
    let seg = DirSegment::parse("Audio").expect("valid dir segment");
    assert_eq!(
        RelDirPath::parse("Source")
            .unwrap()
            .join_segment(&seg)
            .as_str(),
        "Source/Audio"
    );
}

#[test]
fn rel_glob_matches_wildcards_and_detects_child_subtree_invasion() {
    let header_glob = RelGlob::parse("Public/**/*.h").expect("valid glob");
    assert!(header_glob.matches_file(&RelFilePath::parse("Public/Core.h").unwrap()));
    assert!(header_glob.matches_file(&RelFilePath::parse("Public/Combat/Damage.h").unwrap()));
    assert!(!header_glob.matches_file(&RelFilePath::parse("Private/Damage.h").unwrap()));

    let char_class = RelGlob::parse("src/v[1-3]_?.rs").expect("char class glob");
    assert!(char_class.matches_file(&RelFilePath::parse("src/v2_a.rs").unwrap()));
    assert!(!char_class.matches_file(&RelFilePath::parse("src/v4_a.rs").unwrap()));

    let root = RelDirPath::root();
    let source = RelDirPath::parse("Source").unwrap();
    let game_core = RelDirPath::parse("Source/GameCore").unwrap();

    // Safe manager globs at Source/
    let cmake = RelGlob::parse("CMakeLists.txt").unwrap();
    let top_only = RelGlob::parse("*").unwrap();
    let docs_glob = RelGlob::parse("Docs/**/*.md").unwrap();
    assert!(!cmake.could_match_inside_dir(&source, &game_core));
    assert!(!top_only.could_match_inside_dir(&source, &game_core));
    assert!(!docs_glob.could_match_inside_dir(&source, &game_core));

    // Invading manager globs at Source/ (including Windows case-insensitive collision)
    assert!(
        RelGlob::parse("GameCore/**")
            .unwrap()
            .could_match_inside_dir(&source, &game_core)
    );
    assert!(
        RelGlob::parse("gamecore/Combat.cpp")
            .unwrap()
            .could_match_inside_dir(&source, &game_core)
    );
    assert!(
        RelGlob::parse("**/*.cpp")
            .unwrap()
            .could_match_inside_dir(&source, &game_core)
    );
    assert!(
        RelGlob::parse("*/CMakeLists.txt")
            .unwrap()
            .could_match_inside_dir(&source, &game_core)
    );
    assert!(
        RelGlob::parse("Source/GameCore/*.h")
            .unwrap()
            .could_match_inside_dir(&root, &game_core)
    );
    assert!(
        RelGlob::parse("Source/**/*.h")
            .unwrap()
            .could_match_inside_dir(&root, &game_core)
    );

    assert!(matches!(
        RelGlob::parse("src/[unclosed.rs"),
        Err(PathError::InvalidGlobSyntax { .. })
    ));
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
