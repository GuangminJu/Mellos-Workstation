use mellos_win_shell::registry_menu::{
    DIRECTORY_POPUP_KEY_NAME, DIRECTORY_SHELL_KEY_NAME, ExecutablePath, MenuInstallConfig,
    RegistryBasePath, ShellConfigError, build_context_menu_plan, uninstall_subkeys,
};

#[test]
fn boundary_parsing_rejects_malformed_paths_and_registry_bases() {
    assert_eq!(
        ExecutablePath::parse_str("   "),
        Err(ShellConfigError::EmptyExecutablePath)
    );
    assert!(matches!(
        ExecutablePath::parse_str(r#"C:\bad"quote\mellos.exe"#),
        Err(ShellConfigError::ForbiddenPathChar { ch: '"' })
    ));
    assert_eq!(
        ExecutablePath::parse_str(r"C:\Program Files\Mellos\"),
        Err(ShellConfigError::TrailingBackslashInExecutablePath)
    );
    assert_eq!(
        ExecutablePath::parse_str("C:\\Program Files\\Mellos\\  "),
        Err(ShellConfigError::TrailingBackslashInExecutablePath)
    );

    assert_eq!(
        RegistryBasePath::parse(""),
        Err(ShellConfigError::EmptyRegistryBasePath)
    );
    assert_eq!(
        RegistryBasePath::parse(r"\Software\Classes"),
        Err(ShellConfigError::MalformedRegistryBasePath)
    );
    assert_eq!(
        RegistryBasePath::parse(r"Software\\Classes"),
        Err(ShellConfigError::MalformedRegistryBasePath)
    );
    assert_eq!(
        RegistryBasePath::parse(r"Software\..\Classes"),
        Err(ShellConfigError::MalformedRegistryBasePath)
    );
}

#[cfg(windows)]
#[test]
fn boundary_parsing_rejects_non_utf8_executable_path() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    // Unpaired UTF-16 surrogate produces a non-UTF-8 OsString on Windows.
    let invalid_wide: [u16; 4] = [u16::from(b'C'), u16::from(b':'), u16::from(b'\\'), 0xD800];
    let bad_path = PathBuf::from(OsString::from_wide(&invalid_wide));
    assert_eq!(
        ExecutablePath::parse(&bad_path),
        Err(ShellConfigError::NonUtf8ExecutablePath)
    );
}

#[test]
fn context_menu_plan_defaults_to_open_only_without_icon_and_tracks_prune_keys() {
    let exe = ExecutablePath::parse_str(r"C:\Program Files\Mellos\mellos-open.exe").unwrap();
    let config = MenuInstallConfig::for_current_user(exe);
    let plan = build_context_menu_plan(&config);

    assert_eq!(plan.base_path.as_str(), r"Software\Classes");
    assert_eq!(plan.verbs.len(), 2);
    assert_eq!(plan.prune_subkeys.len(), 2);
    assert_eq!(plan.uninstall_subkeys.len(), 4);
    assert_eq!(plan.uninstall_subkeys, uninstall_subkeys(&plan.base_path));

    let subkeys: Vec<&str> = plan.verbs.iter().map(|v| v.verb_subkey.as_str()).collect();
    assert!(subkeys.contains(&r"Software\Classes\Directory\shell\MellosOpen"));
    assert!(subkeys.contains(&r"Software\Classes\Directory\Background\shell\MellosOpen"));

    assert!(
        plan.prune_subkeys
            .iter()
            .any(|k| k == r"Software\Classes\Directory\shell\MellosOpenPopup")
    );
    assert!(
        plan.prune_subkeys
            .iter()
            .any(|k| k == r"Software\Classes\Directory\Background\shell\MellosOpenPopup")
    );

    let open_verb = plan
        .verbs
        .iter()
        .find(|v| v.verb_subkey.ends_with(DIRECTORY_SHELL_KEY_NAME))
        .unwrap();
    assert_eq!(
        open_verb.command_line,
        r#""C:\Program Files\Mellos\mellos-open.exe" "%V.""#
    );
    assert_eq!(open_verb.icon_value, None);
}

#[test]
fn context_menu_plan_supports_explicit_icon_path_and_popup_entry() {
    let exe = ExecutablePath::parse_str(r"C:\Program Files\Mellos\mellos-open.exe").unwrap();
    let icon = ExecutablePath::parse_str(r"C:\Program Files\Mellos\mellos-desktop.exe").unwrap();
    let config = MenuInstallConfig::for_current_user(exe)
        .with_icon_path(Some(icon))
        .with_popup_entry(true);
    let plan = build_context_menu_plan(&config);

    assert_eq!(plan.verbs.len(), 4);
    assert_eq!(plan.prune_subkeys, Vec::<String>::new());
    assert_eq!(plan.uninstall_subkeys.len(), 4);

    let popup_verb = plan
        .verbs
        .iter()
        .find(|v| v.verb_subkey.ends_with(DIRECTORY_POPUP_KEY_NAME))
        .unwrap();
    assert_eq!(
        popup_verb.command_line,
        r#""C:\Program Files\Mellos\mellos-open.exe" "%V." --popup"#
    );
    assert_eq!(
        popup_verb.icon_value.as_deref(),
        Some(r"C:\Program Files\Mellos\mellos-desktop.exe,0")
    );
}

#[cfg(windows)]
mod windows_hkcu_tests {
    use std::io::ErrorKind;

    use mellos_core::data::text::NonEmptyText;
    use mellos_win_shell::registry_menu::{
        ExecutablePath, MenuInstallConfig, RegistryBasePath, build_context_menu_plan,
        inspect_context_menu, install_context_menu, uninstall_context_menu,
    };
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

    // RAII cleanup guard ensuring zero registry residue even if an assertion fails.
    struct ScratchGuard(String);

    impl Drop for ScratchGuard {
        fn drop(&mut self) {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let _ = hkcu.delete_subkey_all(&self.0);
        }
    }

    fn scratch_base(case_name: &str) -> (RegistryBasePath, ScratchGuard) {
        let root = format!(
            r"Software\MellosWorkstationTest\pid_{}_{case_name}",
            std::process::id()
        );
        let base = RegistryBasePath::parse(&root).unwrap();
        (base, ScratchGuard(root))
    }

    #[test]
    fn real_hkcu_install_inspect_and_uninstall_on_isolated_scratch_subkey() {
        let (base, _guard) = scratch_base("install_uninstall");
        let exe = ExecutablePath::parse_str(r"C:\MellosTest\mellos-open.exe").unwrap();
        let icon = ExecutablePath::parse_str(r"C:\MellosTest\mellos-desktop.exe").unwrap();
        let config = MenuInstallConfig::for_current_user(exe)
            .with_base_path(base.clone())
            .with_icon_path(Some(icon))
            .with_popup_entry(true);

        let before = inspect_context_menu(&config).unwrap();
        assert!(!before.fully_installed);
        assert_eq!(before.missing_subkeys.len(), 4);
        assert_eq!(before.stale_subkeys, Vec::<String>::new());

        let installed = install_context_menu(&config).unwrap();
        assert_eq!(installed.installed_subkeys.len(), 8);

        let after_install = inspect_context_menu(&config).unwrap();
        assert!(after_install.fully_installed);
        assert_eq!(after_install.present_subkeys.len(), 4);
        assert_eq!(after_install.missing_subkeys, Vec::<String>::new());
        assert_eq!(after_install.stale_subkeys, Vec::<String>::new());

        let uninstalled = uninstall_context_menu(&base).unwrap();
        assert_eq!(uninstalled.removed_subkeys.len(), 4);
        assert_eq!(uninstalled.already_absent_subkeys, Vec::<String>::new());

        let after_uninstall = inspect_context_menu(&config).unwrap();
        assert!(!after_uninstall.fully_installed);
        assert_eq!(after_uninstall.present_subkeys, Vec::<String>::new());

        // Second uninstall is cleanly idempotent.
        let second_uninstall = uninstall_context_menu(&base).unwrap();
        assert_eq!(second_uninstall.removed_subkeys, Vec::<String>::new());
        assert_eq!(second_uninstall.already_absent_subkeys.len(), 4);
    }

    #[test]
    fn reinstall_clears_stale_icon_value_and_prunes_disabled_popup_keys() {
        let (base, _guard) = scratch_base("reinstall_cleanup");
        let exe = ExecutablePath::parse_str(r"C:\MellosTest\mellos-open.exe").unwrap();
        let icon = ExecutablePath::parse_str(r"C:\MellosTest\mellos-desktop.exe").unwrap();

        let with_icon_and_popup = MenuInstallConfig::for_current_user(exe.clone())
            .with_base_path(base.clone())
            .with_icon_path(Some(icon))
            .with_popup_entry(true);
        install_context_menu(&with_icon_and_popup).unwrap();

        let without_icon_and_popup = MenuInstallConfig::for_current_user(exe)
            .with_base_path(base)
            .with_icon_path(None)
            .with_popup_entry(false);

        // Before reinstalling, inspect catches both Icon drift and stale popup keys.
        let drifted = inspect_context_menu(&without_icon_and_popup).unwrap();
        assert!(!drifted.fully_installed);
        assert_eq!(drifted.missing_subkeys.len(), 2);
        assert_eq!(drifted.stale_subkeys.len(), 2);

        // Reinstalling removes both the old Icon value and the disabled popup subkeys.
        install_context_menu(&without_icon_and_popup).unwrap();
        let clean = inspect_context_menu(&without_icon_and_popup).unwrap();
        assert!(clean.fully_installed);
        assert_eq!(clean.present_subkeys.len(), 2);
        assert_eq!(clean.missing_subkeys, Vec::<String>::new());
        assert_eq!(clean.stale_subkeys, Vec::<String>::new());

        let plan = build_context_menu_plan(&without_icon_and_popup);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for verb in &plan.verbs {
            let key = hkcu
                .open_subkey_with_flags(&verb.verb_subkey, KEY_READ)
                .unwrap();
            let err = key.get_value::<String, _>("Icon").unwrap_err();
            assert_eq!(err.kind(), ErrorKind::NotFound);
        }
    }

    #[test]
    fn inspect_detects_display_label_icon_and_command_drift() {
        let (base, _guard) = scratch_base("inspect_drift");
        let exe = ExecutablePath::parse_str(r"C:\MellosTest\mellos-open.exe").unwrap();
        let icon = ExecutablePath::parse_str(r"C:\MellosTest\mellos-desktop.exe").unwrap();
        let config = MenuInstallConfig::for_current_user(exe)
            .with_base_path(base)
            .with_icon_path(Some(icon));

        install_context_menu(&config).unwrap();
        assert!(inspect_context_menu(&config).unwrap().fully_installed);

        // Expecting a different label reports drift.
        let different_label = config.clone().with_labels(
            NonEmptyText::parse("Custom Mellos Label").unwrap(),
            config.popup_label.clone(),
        );
        let label_status = inspect_context_menu(&different_label).unwrap();
        assert!(!label_status.fully_installed);
        assert_eq!(label_status.missing_subkeys.len(), 2);

        // Expecting a different icon path reports drift.
        let other_icon = ExecutablePath::parse_str(r"C:\Other\mellos-desktop.exe").unwrap();
        let different_icon = config.clone().with_icon_path(Some(other_icon));
        let icon_status = inspect_context_menu(&different_icon).unwrap();
        assert!(!icon_status.fully_installed);
        assert_eq!(icon_status.missing_subkeys.len(), 2);

        // Tampering with one verb's Icon value in HKCU reports that verb as drifted.
        let plan = build_context_menu_plan(&config);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let first_verb = &plan.verbs[0];
        let key = hkcu
            .open_subkey_with_flags(&first_verb.verb_subkey, KEY_WRITE)
            .unwrap();
        key.set_value("Icon", &r"C:\Wrong\icon.exe,0").unwrap();

        let tampered_icon = inspect_context_menu(&config).unwrap();
        assert!(!tampered_icon.fully_installed);
        assert_eq!(tampered_icon.present_subkeys.len(), 1);
        assert_eq!(
            tampered_icon.missing_subkeys,
            vec![first_verb.verb_subkey.clone()]
        );

        // Restore Icon, then tamper with command line.
        key.set_value("Icon", first_verb.icon_value.as_ref().unwrap())
            .unwrap();
        let cmd_key = hkcu
            .open_subkey_with_flags(&first_verb.command_subkey, KEY_WRITE)
            .unwrap();
        cmd_key
            .set_value("", &r#""C:\Wrong\mellos.exe" "%V""#)
            .unwrap();

        let tampered_cmd = inspect_context_menu(&config).unwrap();
        assert!(!tampered_cmd.fully_installed);
        assert_eq!(tampered_cmd.present_subkeys.len(), 1);
        assert_eq!(
            tampered_cmd.missing_subkeys,
            vec![first_verb.verb_subkey.clone()]
        );
    }
}
