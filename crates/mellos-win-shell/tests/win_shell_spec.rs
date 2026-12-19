use mellos_core::data::text::NonEmptyText;
use mellos_win_shell::ide_snippets::{
    IdeKind, SnippetFormat, generate_all_ide_snippets, generate_rider_snippet,
    generate_visual_studio_snippet, generate_vscode_snippet,
};
use mellos_win_shell::registry_menu::{
    DIRECTORY_POPUP_KEY_NAME, DIRECTORY_SHELL_KEY_NAME, ExecutablePath, MenuInstallConfig,
    RegistryBasePath, ShellConfigError, build_context_menu_plan,
};
use mellos_win_shell::window_focus::{
    FocusOutcome, WindowDescriptor, WindowFocusError, WindowQuery, WindowQueryError, WindowSystem,
    focus_matching_window, select_matching_window,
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

#[test]
fn context_menu_plan_generates_exact_hkcu_directory_and_background_verbs() {
    let exe = ExecutablePath::parse_str(r"C:\Program Files\Mellos\mellos.exe").unwrap();
    let config = MenuInstallConfig::for_current_user(exe);
    let plan = build_context_menu_plan(&config);

    assert_eq!(plan.base_path.as_str(), r"Software\Classes");
    assert_eq!(plan.verbs.len(), 4);

    let subkeys: Vec<&str> = plan.verbs.iter().map(|v| v.verb_subkey.as_str()).collect();
    assert!(subkeys.contains(&r"Software\Classes\Directory\shell\MellosOpen"));
    assert!(subkeys.contains(&r"Software\Classes\Directory\Background\shell\MellosOpen"));
    assert!(subkeys.contains(&r"Software\Classes\Directory\shell\MellosOpenPopup"));
    assert!(subkeys.contains(&r"Software\Classes\Directory\Background\shell\MellosOpenPopup"));

    let open_verb = plan
        .verbs
        .iter()
        .find(|v| v.verb_subkey.ends_with(DIRECTORY_SHELL_KEY_NAME))
        .unwrap();
    assert_eq!(
        open_verb.command_line,
        r#""C:\Program Files\Mellos\mellos.exe" open "%V" --from-explorer"#
    );

    let popup_verb = plan
        .verbs
        .iter()
        .find(|v| v.verb_subkey.ends_with(DIRECTORY_POPUP_KEY_NAME))
        .unwrap();
    assert_eq!(
        popup_verb.command_line,
        r#""C:\Program Files\Mellos\mellos.exe" open "%V" --popup --from-explorer"#
    );

    // Disabling popup removes popup entries from install while keeping them in uninstall_subkeys.
    let no_popup_plan = build_context_menu_plan(&config.with_popup_entry(false));
    assert_eq!(no_popup_plan.verbs.len(), 2);
    assert_eq!(no_popup_plan.uninstall_subkeys.len(), 4);
}

#[cfg(windows)]
#[test]
fn real_hkcu_install_inspect_and_uninstall_on_isolated_scratch_subkey() {
    use mellos_win_shell::registry_menu::{
        inspect_context_menu, install_context_menu, uninstall_context_menu,
    };
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    // RAII cleanup guard ensuring zero registry residue even if an assertion fails.
    struct ScratchGuard(String);
    impl Drop for ScratchGuard {
        fn drop(&mut self) {
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let _ = hkcu.delete_subkey_all(&self.0);
        }
    }

    let scratch_root = format!(r"Software\MellosWorkstationTest\pid_{}", std::process::id());
    let base = RegistryBasePath::parse(&scratch_root).unwrap();
    let exe = ExecutablePath::parse_str(r"C:\MellosTest\mellos.exe").unwrap();
    let config = MenuInstallConfig::for_current_user(exe).with_base_path(base.clone());
    let _guard = ScratchGuard(scratch_root);

    let before = inspect_context_menu(&config).unwrap();
    assert!(!before.fully_installed);

    let installed = install_context_menu(&config).unwrap();
    assert_eq!(installed.installed_subkeys.len(), 8);

    let after_install = inspect_context_menu(&config).unwrap();
    assert!(after_install.fully_installed);
    assert_eq!(after_install.present_subkeys.len(), 4);
    assert_eq!(after_install.missing_subkeys.len(), 0);

    let uninstalled = uninstall_context_menu(&base).unwrap();
    assert_eq!(uninstalled.removed_subkeys.len(), 4);
    assert_eq!(uninstalled.already_absent_subkeys.len(), 0);

    let after_uninstall = inspect_context_menu(&config).unwrap();
    assert!(!after_uninstall.fully_installed);
    assert_eq!(after_uninstall.present_subkeys.len(), 0);

    // Second uninstall is cleanly idempotent.
    let second_uninstall = uninstall_context_menu(&base).unwrap();
    assert_eq!(second_uninstall.removed_subkeys.len(), 0);
    assert_eq!(second_uninstall.already_absent_subkeys.len(), 4);
}

#[test]
fn ide_snippets_cover_vscode_rider_and_visual_studio_with_popup_flag() {
    let exe = ExecutablePath::parse_str(r"C:\Tools\Mellos & Co\mellos.exe").unwrap();
    let all = generate_all_ide_snippets(&exe);
    assert_eq!(all.len(), 3);

    let vscode = generate_vscode_snippet(&exe);
    assert_eq!(vscode.ide, IdeKind::VsCode);
    assert_eq!(vscode.format, SnippetFormat::Json);
    let parsed_json: serde_json::Value = serde_json::from_str(&vscode.content).unwrap();
    let tasks = parsed_json["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0]["command"], r"C:\Tools\Mellos & Co\mellos.exe");
    assert_eq!(
        tasks[0]["args"],
        serde_json::json!(["open", "${fileDirname}", "--popup"])
    );

    let rider = generate_rider_snippet(&exe);
    assert_eq!(rider.ide, IdeKind::JetBrainsRider);
    assert_eq!(rider.format, SnippetFormat::Xml);
    assert!(
        rider
            .content
            .contains(r"C:\Tools\Mellos &amp; Co\mellos.exe")
    );
    assert!(rider.content.contains(r"&quot;$FileDir$&quot; --popup"));

    let vs = generate_visual_studio_snippet(&exe);
    assert_eq!(vs.ide, IdeKind::VisualStudio);
    assert!(vs.content.contains(r#"open "$(ItemDir)" --popup"#));
    assert!(vs.content.contains(r"C:\Tools\Mellos & Co\mellos.exe"));
}

struct FakeWindowSystem {
    windows: Vec<WindowDescriptor>,
    grant_foreground: bool,
}

impl WindowSystem for FakeWindowSystem {
    fn list_top_level_windows(&self) -> Result<Vec<WindowDescriptor>, WindowFocusError> {
        Ok(self.windows.clone())
    }

    fn activate_window(&self, _window: &WindowDescriptor) -> Result<bool, WindowFocusError> {
        Ok(self.grant_foreground)
    }
}

#[test]
fn window_focus_selects_visible_window_and_reports_explicit_outcomes() {
    assert_eq!(
        WindowQuery::new(None, None),
        Err(WindowQueryError::EmptyQuery)
    );

    let windows = vec![
        WindowDescriptor {
            handle_id: 1,
            process_id: 100,
            title: "Mellos Workstation".to_owned(),
            visible: false,
            minimized: false,
        },
        WindowDescriptor {
            handle_id: 2,
            process_id: 100,
            title: "Mellos Workstation - AGame".to_owned(),
            visible: true,
            minimized: true,
        },
        WindowDescriptor {
            handle_id: 3,
            process_id: 200,
            title: "Other Editor".to_owned(),
            visible: true,
            minimized: false,
        },
    ];

    let query = WindowQuery::by_title(NonEmptyText::parse("mellos workstation").unwrap());
    let picked = select_matching_window(&windows, &query).unwrap();
    assert_eq!(picked.handle_id, 2);

    let fake_ok = FakeWindowSystem {
        windows: windows.clone(),
        grant_foreground: true,
    };
    let outcome = focus_matching_window(&fake_ok, &query).unwrap();
    assert_eq!(
        outcome,
        FocusOutcome::Activated {
            handle_id: 2,
            process_id: 100,
            title: "Mellos Workstation - AGame".to_owned(),
            restored_from_minimized: true,
        }
    );

    let fake_denied = FakeWindowSystem {
        windows,
        grant_foreground: false,
    };
    assert!(matches!(
        focus_matching_window(&fake_denied, &query).unwrap(),
        FocusOutcome::ForegroundDenied { handle_id: 2, .. }
    ));

    let missing_query = WindowQuery::by_pid(9999);
    assert_eq!(
        focus_matching_window(&fake_denied, &missing_query).unwrap(),
        FocusOutcome::NotFound
    );
}
