use super::*;
#[test]
fn theme_follows_windows_changes() {
    let ctx = egui::Context::default();
    set_fonts(&ctx);
    let mut app = InstallerApp::new();
    assert_eq!(app.hostname, crate::hostname::DEFAULT.trim());
    assert_eq!(app.username, "ubuntu");
    assert!(crate::account::valid(&app.username));
    for theme in [egui::Theme::Light, egui::Theme::Dark, egui::Theme::Light] {
        let _ = ctx.run(
            egui::RawInput {
                system_theme: Some(theme),
                ..Default::default()
            },
            |ctx| {
                app.render(ctx);
                assert_eq!(ctx.theme(), theme);
                assert_eq!(ctx.style().visuals.dark_mode, theme == egui::Theme::Dark);
            },
        );
    }
}
#[test]
fn form_and_progress() {
    let mut app = InstallerApp::new();
    app.target = Some("COM7".into());
    app.password = "ExamplePass12".into();
    assert!(!app.can_start());
    app.password_again = app.password.clone();
    assert_eq!(app.can_start(), crate::programmer::bundled_available());
    #[cfg(feature = "bundled-firehose")]
    {
        assert!(app.can_start());
        app.select_programmer(PathBuf::from("missing.elf"));
        assert!(!app.can_start());
        app.use_bundled_programmer();
        assert!(app.can_start() && app.programmer_arg().is_none());
    }
    app.busy = true;
    app.events_tx
        .send(crate::Event::Progress(1, "LU0".into(), 0.5))
        .unwrap();
    app.drain_events();
    assert!(app.percent_label.contains("50.0%"));
    assert!(app.detail.contains("29.78 GiB"));
    assert_eq!(backup_bytes() as u64, 31977373696);
    assert!(!app.can_start());
    app.stage_started = Instant::now() - Duration::from_secs(150);
    assert!(app.stage_details(1).contains("02:30"));
}
#[test]
fn restore_uses_android_size_and_requires_loader_trust() {
    let mut app = InstallerApp::new();
    app.change_mode(Mode::Restore);
    app.stage_indeterminate = false;
    app.stage_fraction = 0.5;
    let expected = format!(
        "{:.2} GiB",
        crate::ANDROID.iter().sum::<u64>() as f64 / 262144.
    );
    assert!(app.stage_details(5).contains(&expected));
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("assets/firehose.elf");
    app.select_programmer(p.clone());
    assert!(app.programmer_arg().is_none());
    app.programmer_trusted = true;
    assert_eq!(
        app.programmer_arg().unwrap().1,
        crate::programmer::default_hash()
    );
    app.select_programmer(p.with_extension("txt"));
    assert!(!app.programmer_trusted && app.programmer_error.is_some() && !app.can_start());
}
#[test]
fn planned_transfer_bytes_only_change_ubuntu_writes() {
    let mut app = InstallerApp::new();
    app.events_tx
        .send(crate::Event::TransferBytes(600 << 20))
        .unwrap();
    app.drain_events();
    assert!(app.transfer_details(5, 0.5).contains("300.0 / 600.0 MiB"));
    assert!(app.transfer_details(1, 0.5).contains("29.78 GiB"));
    app.mode = Mode::Restore;
    assert!(app.transfer_details(5, 0.5).contains("29.78 GiB"));
}
#[test]
fn ubuntu_transfer_has_its_own_progress() {
    let mut app = InstallerApp::new();
    app.busy = true;
    for p in [0.0, 0.5, 0.999] {
        app.events_tx
            .send(crate::Event::Progress(5, "Ubuntu 전송 중".into(), p))
            .unwrap();
        app.drain_events();
        app.stage_started = Instant::now() - Duration::from_secs(540);
        assert!(!app.stage_indeterminate);
        let line = app.stage_details(5);
        assert!(line.contains("29.78 GiB"));
        if p == 0.5 {
            assert!(line.contains("14.89") && line.contains("MiB/s") && line.contains("09:00"));
            assert_eq!(app.percent_label, "50.0%");
        } else if p > 0.9 {
            assert_eq!(app.percent_label, "99.9%");
            assert!(line.contains("기기 응답 확인 중"));
        }
    }
    app.events_tx
        .send(crate::Event::Progress(6, "기기 검증".into(), 0.0))
        .unwrap();
    app.drain_events();
    assert_eq!(app.percent_label, "0.0%");
    assert!(!app.stage_details(6).contains("GiB"));
}
#[test]
fn layout_and_confirmation() {
    let ctx = egui::Context::default();
    set_fonts(&ctx);
    let mut app = InstallerApp::new();
    app.target = Some("COM7".into());
    let (tx, rx) = mpsc::channel();
    for size in [[940., 760.], [720., 650.]] {
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                ..Default::default()
            };
            let result = ctx.run(input, |ctx| app.render(ctx));
            let labels: Vec<_> = result
                .shapes
                .iter()
                .filter_map(|v| match &v.shape {
                    egui::Shape::Text(t) => Some((t.galley.text(), t.pos)),
                    _ => None,
                })
                .collect();
            for name in [
                "SM6225 Installer",
                "백업 및 설치 준비",
                "기존 Android 백업",
                "Android 복원",
                "Ubuntu 계정",
                "계정 이름",
                "비밀번호 확인",
            ] {
                let (_, pos) = labels
                    .iter()
                    .find(|(s, _)| s.contains(name))
                    .unwrap_or_else(|| panic!("missing {name}"));
                assert!(pos.x < size[0] && pos.y < size[1], "{name} {pos:?}");
            }
            if cfg!(feature = "standalone") {
                let (_, pos) = labels
                    .iter()
                    .find(|(s, _)| s.contains("보드 설치 후 자동 재부팅"))
                    .expect("missing standalone reboot option");
                assert!(pos.x < size[0] && pos.y < size[1], "reboot option {pos:?}");
            }
        }
    }
    app.change_mode(Mode::Restore);
    assert_eq!(app.step_names(), &RESTORE_STEPS);
    for size in [[940., 706.], [720., 650.]] {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
            ..Default::default()
        };
        let result = ctx.run(input, |ctx| app.render(ctx));
        let labels: Vec<_> = result
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some((text.galley.text(), text.pos)),
                _ => None,
            })
            .collect();
        for name in [
            "Android 복원",
            "Android 복원 백업 폴더",
            "Firehose 프로그래머",
            "별도 복원 작업 폴더",
        ] {
            let (_, pos) = labels
                .iter()
                .find(|(text, _)| text.contains(name))
                .unwrap_or_else(|| panic!("missing {name}"));
            assert!(pos.x < size[0] && pos.y < size[1], "{name} {pos:?}");
        }
    }
    app.busy = true;
    app.change_mode(Mode::Install);
    assert_eq!(app.mode, Mode::Restore);
    app.busy = false;
    app.change_mode(Mode::Install);
    app.busy = true;
    app.events_tx
        .send(crate::Event::Confirm(
            "12345678".into(),
            PathBuf::from("Android"),
            tx,
        ))
        .unwrap();
    app.drain_events();
    let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
    assert!(rx.try_recv().is_err());
    assert!(app.confirmation.is_some());
}

#[test]
fn restore_does_not_require_ubuntu_setup_fields() {
    let mut app = InstallerApp::new();
    app.mode = Mode::Restore;
    app.hostname.clear();
    app.username.clear();
    app.password.clear();
    app.password_again.clear();
    assert_eq!(app.step_names(), &RESTORE_STEPS);
    app.busy = true;
    app.change_mode(Mode::Install);
    assert_eq!(app.mode, Mode::Restore);
}

#[test]
fn restore_confirmation_stays_pending_until_explicit_approval() {
    let ctx = egui::Context::default();
    let mut app = InstallerApp::new();
    app.mode = Mode::Restore;
    app.busy = true;
    app.restore_backup = r"D:\AndroidBackup".into();
    let (tx, rx) = mpsc::channel();
    app.events_tx
        .send(crate::Event::Confirm(
            "serial".into(),
            PathBuf::from(r"D:\AndroidBackup"),
            tx,
        ))
        .unwrap();
    app.drain_events();
    let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
    assert!(rx.try_recv().is_err());
    assert!(app.confirmation.is_some());
    assert!(app.restore_word.is_empty());
}

#[test]
fn optional_network_defaults_off_and_wifi_secret_is_cleared() {
    let mut app = InstallerApp::new();
    assert!(!app.wifi_enabled);
    assert!(!app.ssh_enabled);
    assert_eq!(
        app.optional_hint().0,
        "선택 사항 · 기본값은 Wi-Fi와 SSH 모두 사용 안 함"
    );

    app.set_wifi_enabled(true);
    app.wifi_ssid = "Lab WiFi".into();
    app.wifi_password = "SamplePass 42".into();
    app.wifi_sae = true;
    let network = app.take_network();
    assert_eq!(network.profile(), Some("wifi"));
    assert!(network.validate().is_ok());
    drop(network);

    app.set_wifi_enabled(true);
    app.wifi_ssid = "Lab WiFi".into();
    app.wifi_password = "SamplePass 42".into();
    app.set_wifi_enabled(false);
    assert!(app.wifi_ssid.is_empty());
    assert!(app.wifi_password.is_empty());
}

#[test]
fn selected_ssh_authentication_is_preserved_for_confirmation() {
    let mut app = InstallerApp::new();
    app.set_ssh_enabled(true);
    app.ssh_auth_public_key = false;
    let network = app.take_network();
    assert!(matches!(network.ssh, Some(Ssh::Password)));
    assert!(network.validate().is_ok());
}

#[test]
fn username_defaults_and_blocks_invalid_accounts() {
    let mut app = InstallerApp::new();
    assert_eq!(app.username, "ubuntu");
    assert!(crate::account::valid(&app.username));
    app.username = "lab_user-2".into();
    assert!(crate::account::valid(&app.username));
    app.username = "root".into();
    assert!(!crate::account::valid(&app.username));
    app.target = Some("COM7".into());
    app.password = "ExamplePass12".into();
    app.password_again = app.password.clone();
    assert!(!app.can_start());
}

#[test]
fn standalone_auto_reboot_defaults_on_and_completion_separates_windows_from_ubuntu() {
    let app = InstallerApp::new();
    assert_eq!(app.auto_reboot, cfg!(feature = "standalone"));
    if cfg!(feature = "standalone") {
        assert!(auto_reboot_summary(app.auto_reboot).contains("60초"));
        let message = install_completion_message("ubuntu", true);
        assert!(message.contains("Windows 설치기"));
        assert!(message.contains("Ubuntu 초기 설정 완료를 뜻하지 않습니다"));
        assert!(message.contains("60초 안내 후 자동 재부팅"));
        assert!(message.contains("sudo shutdown -c"));
        assert!(install_completion_message("ubuntu", false).contains("자동 재부팅은 하지 않습니다"));
    }
}

#[test]
fn standalone_final_approval_displays_reboot_and_destructive_safety_details() {
    if !cfg!(feature = "standalone") {
        return;
    }
    let ctx = egui::Context::default();
    let mut app = InstallerApp::new();
    app.busy = true;
    let (tx, _rx) = mpsc::channel();
    app.confirmation = Some(ConfirmDialog {
        serial: "serial".into(),
        backup: PathBuf::from(r"C:\SM6225\backup"),
        wifi_summary: "Wi-Fi 사용 안 함".into(),
        ssh_summary: "SSH 사용 안 함".into(),
        reply: tx,
    });
    let mut rendered_frames = Vec::new();
    for frame in 0..4 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(940.0, 760.0),
            )),
            time: Some(frame as f64 / 60.0),
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| app.render(ctx));
        rendered_frames.push(
            out.shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    let text = rendered_frames.join(" ");
    assert!(text.contains("첫 부팅 동작"));
    assert!(text.contains("60초 안내 후 자동 재부팅"));
    assert!(text.contains("sudo shutdown -c"));
    assert!(text.contains("UFS 저장 공간을 초기화"));
    assert!(text.contains("USB를 유지하세요"));
    assert!(text.contains("Ubuntu 설치 진행"));
    assert!(text.contains("설치 취소"));
}
