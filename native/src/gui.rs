use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::network::{Network, Ssh, Wifi};
use eframe::egui;
use zeroize::{Zeroize, Zeroizing};

#[path = "fluent.rs"]
mod fluent;
const SOFT: egui::Color32 = egui::Color32::GRAY;
const RED: egui::Color32 = egui::Color32::from_rgb(186, 55, 42);
const GREEN: egui::Color32 = egui::Color32::GREEN;
const STEPS: [&str; 7] = [
    if cfg!(feature = "standalone") {
        "자동 다운로드 및 기기 확인"
    } else {
        "기기와 패키지 확인"
    },
    "Android 전체 백업",
    "원본 대조 및 복원 검사",
    "Ubuntu 이미지 구성",
    "UFS 배치 전환",
    "시스템 기록",
    "기기 검증 및 재부팅",
];
const RESTORE_STEPS: [&str; 7] = [
    "패키지와 백업 확인",
    "전체 파일 해시",
    "기기 대조",
    "복원 모의 검사",
    "6-LUN 전환",
    "Android 기록",
    "기기 검증 및 재부팅",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Install,
    Restore,
}

pub fn run() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([940.0, 706.0])
            .with_icon(egui::IconData {
                rgba: include_bytes!(concat!(env!("OUT_DIR"), "/app.rgba")).to_vec(),
                width: 64,
                height: 64,
            })
            .with_min_inner_size([720.0, 650.0])
            .with_title(concat!(
                "SM6225 Installer ",
                env!("CARGO_PKG_VERSION"),
                " · Ubuntu"
            )),
        ..Default::default()
    };
    eframe::run_native(
        "SM6225 Installer · Ubuntu",
        options,
        Box::new(|cc| {
            set_fonts(&cc.egui_ctx);
            Ok(Box::new(InstallerApp::new()))
        }),
    )
    .map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok(())
}

fn set_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    #[cfg(target_os = "windows")]
    if let Ok(bytes) = std::fs::read(
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join("Fonts/malgun.ttf"),
    ) {
        fonts.font_data.insert(
            "malgun".to_owned(),
            egui::FontData::from_owned(bytes).into(),
        );
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, "malgun".to_owned());
        }
    }
    if let Some(dir) = std::env::var_os("SystemRoot") {
        if let Ok(bytes) = std::fs::read(PathBuf::from(dir).join("Fonts/segoeui.ttf")) {
            fonts
                .font_data
                .insert("segoe".into(), egui::FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "segoe".into());
        }
    }
    ctx.set_fonts(fonts);
    fluent::setup(ctx);
}

struct ConfirmDialog {
    serial: String,
    backup: PathBuf,
    wifi_summary: String,
    ssh_summary: String,
    reply: Sender<bool>,
}

struct InstallerApp {
    mode: Mode,
    hostname: String,
    username: String,
    auto_reboot: bool,
    output_folder: String,
    job_folder: String,
    existing_folder: String,
    restore_backup: String,
    programmer_path: Option<PathBuf>,
    programmer_hash: Option<String>,
    programmer_trusted: bool,
    programmer_error: Option<String>,
    restore_word: String,
    password: String,
    password_again: String,
    reveal_password: bool,
    wifi_enabled: bool,
    wifi_ssid: String,
    wifi_password: String,
    wifi_sae: bool,
    reveal_wifi_password: bool,
    ssh_enabled: bool,
    ssh_auth_public_key: bool,
    ssh_public_key: String,
    selected_wifi_summary: String,
    selected_ssh_summary: String,
    target: Option<String>,
    target_count: usize,
    last_scan: Instant,
    busy: bool,
    stage: Option<usize>,
    stage_started: Instant,
    stage_fraction: f32,
    transfer_bytes: Option<u64>,
    stage_indeterminate: bool,
    stage_label: String,
    percent_label: String,
    detail: String,
    error: Option<String>,
    finished: Option<(bool, String)>,
    confirmation: Option<ConfirmDialog>,
    events_tx: Sender<crate::Event>,
    events_rx: Receiver<crate::Event>,
    closing_prompt: bool,
}

impl InstallerApp {
    fn new() -> Self {
        let (events_tx, events_rx) = mpsc::channel();
        Self {
            mode: Mode::Install,
            output_folder: dirs_home(),
            hostname: crate::hostname::DEFAULT.trim().to_owned(),
            username: "ubuntu".to_owned(),
            auto_reboot: cfg!(feature = "standalone"),
            job_folder: String::new(),
            existing_folder: String::new(),
            restore_backup: String::new(),
            programmer_path: None,
            programmer_hash: None,
            programmer_trusted: false,
            programmer_error: None,
            restore_word: String::new(),
            password: String::new(),
            password_again: String::new(),
            reveal_password: false,
            wifi_enabled: false,
            wifi_ssid: String::new(),
            wifi_password: String::new(),
            wifi_sae: false,
            reveal_wifi_password: false,
            ssh_enabled: false,
            ssh_auth_public_key: false,
            ssh_public_key: String::new(),
            selected_wifi_summary: "Wi-Fi 사용 안 함".to_owned(),
            selected_ssh_summary: "SSH 사용 안 함".to_owned(),
            target: None,
            target_count: 0,
            last_scan: Instant::now() - Duration::from_secs(5),
            busy: false,
            stage: None,
            stage_started: Instant::now(),
            stage_fraction: 0.0,
            transfer_bytes: None,
            stage_indeterminate: false,
            stage_label: "마이크로 USB로 9008 기기 한 대를 연결하세요.".to_owned(),
            percent_label: "기기 검색 중".to_owned(),
            detail: "백업 검증을 마친 뒤 설치 여부를 선택합니다.".to_owned(),
            error: None,
            finished: None,
            confirmation: None,
            events_tx,
            events_rx,
            closing_prompt: false,
        }
    }

    fn scan_targets(&mut self) {
        if self.busy || self.last_scan.elapsed() < Duration::from_millis(1500) {
            return;
        }
        self.last_scan = Instant::now();
        match crate::transport::targets() {
            Ok(ports) => {
                self.target_count = ports.len();
                self.target = if ports.len() == 1 {
                    ports[0].split_whitespace().next().map(str::to_owned)
                } else {
                    None
                };
                if self.stage.is_some() || self.error.is_some() {
                    return;
                }
                if self.target.is_some() {
                    self.stage_label = format!(
                        "9008 기기 연결됨 · {}",
                        self.target.as_deref().unwrap_or("")
                    );
                    self.percent_label = "준비 완료".to_owned();
                } else if self.target_count > 1 {
                    self.stage_label =
                        "9008 기기가 여러 대 연결되어 있습니다. 한 대만 연결하세요.".to_owned();
                    self.percent_label = "연결 확인 필요".to_owned();
                } else {
                    self.stage_label = "마이크로 USB로 9008 기기 한 대를 연결하세요.".to_owned();
                    self.percent_label = "9008 대기 중".to_owned();
                }
            }
            Err(err) => {
                self.target = None;
                self.target_count = 0;
                self.stage_label = format!("기기 검색 오류: {err}");
                self.percent_label = "검색 오류".to_owned();
            }
        }
    }

    fn validation(&self) -> (&'static str, egui::Color32) {
        if self.password.is_empty() && self.password_again.is_empty() {
            return ("영문 키보드로 입력 가능한 10~72자", SOFT);
        }
        let valid = (10..=72).contains(&self.password.chars().count())
            && self.password.is_ascii()
            && self.password.chars().all(|ch| !ch.is_control());
        if !valid {
            return ("영문 키보드로 입력 가능한 10~72자를 입력하세요.", RED);
        }
        if self.password_again.is_empty() {
            return ("같은 비밀번호를 한 번 더 입력하세요.", SOFT);
        }
        if self.password != self.password_again {
            return ("두 비밀번호가 일치하지 않습니다.", RED);
        }
        ("비밀번호가 일치합니다.", GREEN)
    }

    fn can_start(&self) -> bool {
        let programmer_ready = if let Some(path) = &self.programmer_path {
            path.is_file() && self.programmer_trusted && self.programmer_hash.is_some()
        } else {
            crate::programmer::bundled_available()
        };
        let mode_ready = match self.mode {
            Mode::Install => {
                crate::hostname::valid(&self.hostname)
                    && crate::account::valid(&self.username)
                    && (10..=72).contains(&self.password.chars().count())
                    && self.password.is_ascii()
                    && self.password.chars().all(|ch| !ch.is_control())
                    && self.password == self.password_again
                    && self.optional_fields_valid()
            }
            Mode::Restore => {
                PathBuf::from(&self.restore_backup).is_dir()
                    && self.restore_paths_separate()
                    && self.restore_output_empty()
            }
        };
        self.target.is_some()
            && mode_ready
            && PathBuf::from(&self.output_folder).is_dir()
            && programmer_ready
            && self.programmer_error.is_none()
            && !self.busy
    }

    fn step_names(&self) -> &'static [&'static str; 7] {
        match self.mode {
            Mode::Install => &STEPS,
            Mode::Restore => &RESTORE_STEPS,
        }
    }

    fn restore_paths_separate(&self) -> bool {
        let Ok(work) = PathBuf::from(&self.output_folder).canonicalize() else {
            return false;
        };
        let Ok(backup) = PathBuf::from(&self.restore_backup).canonicalize() else {
            return false;
        };
        !work.starts_with(&backup) && !backup.starts_with(&work)
    }

    fn restore_output_empty(&self) -> bool {
        std::fs::read_dir(&self.output_folder)
            .ok()
            .is_some_and(|mut entries| entries.next().is_none())
    }

    fn change_mode(&mut self, mode: Mode) {
        if !self.busy {
            self.mode = mode;
            self.stage = None;
            self.error = None;
            self.finished = None;
            self.confirmation = None;
            self.restore_word.clear();
        }
    }

    fn programmer_arg(&self) -> Option<(PathBuf, String)> {
        match (&self.programmer_path, &self.programmer_hash) {
            (Some(path), Some(hash)) if self.programmer_trusted => {
                Some((path.clone(), hash.clone()))
            }
            _ => None,
        }
    }

    fn select_programmer(&mut self, path: PathBuf) {
        self.programmer_path = None;
        self.programmer_hash = None;
        self.programmer_trusted = false;
        self.programmer_error = None;
        let is_elf = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("elf") || extension.eq_ignore_ascii_case("efi")
            });
        if !is_elf {
            self.programmer_error =
                Some("Firehose는 .elf 또는 ELF 형식 .efi여야 합니다.".to_owned());
            return;
        }
        match crate::programmer::inspect(&path) {
            Ok(hash) => {
                self.programmer_path = Some(path);
                self.programmer_hash = Some(hash);
            }
            Err(err) => self.programmer_error = Some(format!("Firehose 확인 실패: {err}")),
        }
    }

    fn browse_programmer(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Firehose ELF", &["elf", "efi"])
            .pick_file()
        {
            self.select_programmer(path);
        }
    }

    fn use_bundled_programmer(&mut self) {
        self.programmer_path = None;
        self.programmer_hash = None;
        self.programmer_trusted = false;
        self.programmer_error = None;
    }

    fn browse_restore_backup(&mut self) {
        let mut dialog = rfd::FileDialog::new();
        if !self.restore_backup.trim().is_empty() {
            dialog = dialog.set_directory(&self.restore_backup);
        } else if PathBuf::from(&self.output_folder).is_dir() {
            dialog = dialog.set_directory(&self.output_folder);
        }
        if let Some(path) = dialog.pick_folder() {
            self.restore_backup = path.to_string_lossy().into_owned();
        }
    }

    fn optional_fields_valid(&self) -> bool {
        self.optional_hint().1 != RED
    }

    fn ssh_public_key_enabled(&self) -> bool {
        self.ssh_auth_public_key
    }

    fn optional_hint(&self) -> (&'static str, egui::Color32) {
        if self.wifi_enabled {
            if !(1..=32).contains(&self.wifi_ssid.len()) || self.wifi_ssid.trim().is_empty() {
                return ("Wi-Fi 이름(SSID)은 1~32바이트여야 합니다.", RED);
            }
            if self
                .wifi_ssid
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
            {
                return ("Wi-Fi 이름(SSID)에 제어 문자는 사용할 수 없습니다.", RED);
            }
            if !(8..=63).contains(&self.wifi_password.len())
                || !self
                    .wifi_password
                    .chars()
                    .all(|ch| ch.is_ascii_graphic() || ch == ' ')
            {
                return ("Wi-Fi 비밀번호는 영문 키보드로 8~63자를 입력하세요.", RED);
            }
        }
        if self.ssh_enabled && self.ssh_auth_public_key && !valid_public_key(&self.ssh_public_key) {
            return ("Ed25519, RSA 또는 ECDSA 공개키 한 줄을 입력하세요.", RED);
        }
        if !self.wifi_enabled && !self.ssh_enabled {
            return ("선택 사항 · 기본값은 Wi-Fi와 SSH 모두 사용 안 함", SOFT);
        }
        ("선택한 연결 설정을 설치 이미지에 적용합니다.", GREEN)
    }

    fn take_network(&mut self) -> Network {
        Network {
            wifi: self.wifi_enabled.then(|| Wifi {
                ssid: std::mem::take(&mut self.wifi_ssid),
                password: Zeroizing::new(std::mem::take(&mut self.wifi_password)),
                sae: self.wifi_sae,
            }),
            ssh: self.ssh_enabled.then(|| {
                if self.ssh_public_key_enabled() {
                    Ssh::PublicKey(std::mem::take(&mut self.ssh_public_key))
                } else {
                    Ssh::Password
                }
            }),
        }
    }

    fn set_wifi_enabled(&mut self, enabled: bool) {
        self.wifi_enabled = enabled;
        if !enabled {
            self.wifi_ssid.clear();
            self.wifi_password.zeroize();
            self.wifi_password.clear();
            self.reveal_wifi_password = false;
        }
    }

    fn set_ssh_enabled(&mut self, enabled: bool) {
        self.ssh_enabled = enabled;
        if !enabled {
            self.ssh_public_key.clear();
            self.ssh_auth_public_key = false;
        }
    }

    fn restore_network(&mut self, network: Network) {
        if let Some(mut wifi) = network.wifi {
            self.wifi_enabled = true;
            self.wifi_ssid = std::mem::take(&mut wifi.ssid);
            self.wifi_password = std::mem::take(&mut *wifi.password);
            self.wifi_sae = wifi.sae;
        }
        if let Some(ssh) = network.ssh {
            self.ssh_enabled = true;
            match ssh {
                Ssh::Password => self.ssh_public_key.clear(),
                Ssh::PublicKey(key) => self.ssh_public_key = key,
            }
        }
    }

    fn begin(&mut self) {
        if self.mode == Mode::Restore {
            self.begin_restore();
            return;
        }
        let dest = PathBuf::from(self.output_folder.trim());
        if !self.can_start() || !dest.is_dir() {
            return;
        }
        let existing = if self.existing_folder.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(self.existing_folder.trim()))
        };
        let hostname = self.hostname.clone();
        let username = self.username.clone();
        let auto_reboot = self.auto_reboot;
        let programmer = self.programmer_arg();
        let network = self.take_network();
        self.selected_wifi_summary = network.wifi.as_ref().map_or_else(
            || "Wi-Fi 사용 안 함".to_owned(),
            |wifi| {
                format!(
                    "Wi-Fi · {} · {}",
                    wifi.ssid,
                    if wifi.sae {
                        "WPA3-Personal"
                    } else {
                        "WPA2-Personal"
                    }
                )
            },
        );
        self.selected_ssh_summary = network.ssh.as_ref().map_or_else(
            || "SSH 사용 안 함".to_owned(),
            |ssh| match ssh {
                Ssh::Password => format!("SSH · {} 암호 인증", username),
                Ssh::PublicKey(key) => format!(
                    "SSH · {} 공개키 인증 · {}",
                    username,
                    public_key_algorithm(key).unwrap_or("공개키")
                ),
            },
        );
        if let Err(err) = network.validate() {
            self.restore_network(network);
            self.error = Some(format!("{err}"));
            return;
        }
        let password = Zeroizing::new(std::mem::take(&mut self.password));
        self.reveal_password = false;
        self.reveal_wifi_password = false;
        self.job_folder.clear();
        self.password_again.zeroize();
        self.password_again.clear();
        self.busy = true;
        self.transfer_bytes = None;
        self.error = None;
        self.finished = None;
        self.stage = None;
        self.percent_label = "시작 중".to_owned();
        self.detail = "전원과 USB 연결을 유지하세요.".to_owned();
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let result = std::panic::catch_unwind(|| {
                crate::install(
                    dest,
                    existing,
                    password,
                    network,
                    hostname,
                    username,
                    auto_reboot,
                    programmer,
                    tx.clone(),
                )
            })
            .unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "작업 중 예외가 발생했습니다. 전원과 연결을 유지하세요."
                ))
            });
            let finished = match result {
                Ok(installed) => Ok(installed),
                Err(err) => Err(format!("{err:#}")),
            };
            let _ = tx.send(crate::Event::Finished(finished));
        });
    }

    fn begin_restore(&mut self) {
        let dest = PathBuf::from(self.output_folder.trim());
        let backup = PathBuf::from(self.restore_backup.trim());
        if !self.can_start() || !dest.is_dir() || !backup.is_dir() {
            return;
        }
        let programmer = self.programmer_arg();
        self.busy = true;
        self.error = None;
        self.finished = None;
        self.confirmation = None;
        self.restore_word.clear();
        self.stage = None;
        self.stage_label = "Android 복원 준비".to_owned();
        self.percent_label = "시작 중".to_owned();
        self.detail = "기기와 백업을 대조한 뒤 복원을 승인합니다.".to_owned();
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let result = std::panic::catch_unwind(|| {
                crate::job::restore(dest, backup, programmer, tx.clone())
            })
            .unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "복원 중 예외가 발생했습니다. 기기 전원과 USB 연결을 유지하세요."
                ))
            });
            let finished = match result {
                Ok(restored) => Ok(restored),
                Err(err) => Err(format!("{err:#}")),
            };
            let _ = tx.send(crate::Event::Finished(finished));
        });
    }

    fn drain_events(&mut self) {
        loop {
            match self.events_rx.try_recv() {
                Ok(crate::Event::TransferBytes(bytes)) => {
                    self.transfer_bytes = Some(bytes);
                    self.stage_started = Instant::now();
                }
                Ok(crate::Event::Progress(stage, label, fraction)) => {
                    if self.stage != Some(stage) {
                        self.stage = Some(stage);
                        self.stage_started = Instant::now();
                    }
                    self.stage_label = label;
                    self.stage_indeterminate = fraction < 0.0;
                    self.stage_fraction = fraction.clamp(0.0, 1.0);
                    self.percent_label = if fraction < 0.0 {
                        "진행 중".to_owned()
                    } else {
                        format!("{:.1}%", (fraction.clamp(0.0, 1.0) * 1000.0).floor() / 10.0)
                    };
                    self.detail = self.stage_details(stage);
                }
                Ok(crate::Event::Folder(path)) => {
                    self.job_folder = path.to_string_lossy().into_owned();
                }
                Ok(crate::Event::Confirm(serial, backup, reply)) => {
                    self.confirmation = Some(ConfirmDialog {
                        serial,
                        backup,
                        wifi_summary: self.selected_wifi_summary.clone(),
                        ssh_summary: self.selected_ssh_summary.clone(),
                        reply,
                    });
                }
                Ok(crate::Event::Finished(result)) => {
                    self.busy = false;
                    self.confirmation = None;
                    match result {
                        Ok(installed) => {
                            self.finished = Some((
                                installed,
                                if self.mode == Mode::Restore {
                                    if installed {
                                        format!("Android 복원이 끝났습니다. 전원과 연결을 유지하고 Android 시작 화면을 확인하세요. 복원 백업: {}", self.restore_backup)
                                    } else {
                                        "복원이 취소되었습니다. 기기는 9008 모드에 유지됩니다."
                                            .to_owned()
                                    }
                                } else if installed {
                                    if cfg!(feature = "standalone") {
                                        install_completion_message(&self.username, self.auto_reboot)
                                    } else {
                                        format!("설치 및 기기 검증이 끝났습니다. 전원과 연결을 유지하고 본체의 Ubuntu 로그인 후 인터넷에 연결해 자동 설정 완료를 확인하세요. 계정 이름은 {}입니다.", self.username)
                                    }
                                } else {
                                    "설치가 취소되었습니다. 기기 기록은 변경하지 않았습니다."
                                        .to_owned()
                                },
                            ));
                            self.percent_label =
                                if installed { "완료" } else { "취소됨" }.to_owned();
                            self.detail = if installed && self.mode == Mode::Restore {
                                "Android 6-LUN 복원 검증 완료"
                            } else if installed {
                                "Ubuntu 기록 검증 완료"
                            } else {
                                "기기는 9008 모드에 유지됩니다."
                            }
                            .to_owned();
                        }
                        Err(message) => {
                            self.error = Some(if self.mode == Mode::Restore {
                                format!("{message}\n\n기기 전환 뒤 작업이 중단됐다면 기기를 다시 9008 모드로 진입시키세요. 같은 Android 백업 폴더를 선택하고 백업 식별 정보(device.json)를 확인한 뒤 복원을 다시 시작하세요. 복원 원본은 별도 보관하세요.")
                            } else {
                                message
                            });
                            self.percent_label = "중지됨".to_owned();
                            self.detail = if self.mode == Mode::Restore {
                                "복원 상태가 불확실하면 전원과 USB를 유지하고 다시 9008에 진입하세요.".to_owned()
                            } else {
                                "기기 상태를 확인하고 전원과 연결을 유지하세요.".to_owned()
                            };
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
    }

    fn transfer_details(&self, stage: usize, fraction: f32) -> String {
        let total = if stage == 5 && self.mode == Mode::Install {
            self.transfer_bytes
                .unwrap_or_else(|| crate::UBUNTU.iter().sum::<u64>() * 4096) as f64
        } else {
            backup_bytes()
        };
        let bytes = (fraction.max(0.0) as f64 * total).min(total);
        let elapsed = self.stage_started.elapsed().as_secs_f64();
        let mut detail = if total < 1_073_741_824.0 {
            format!(
                "{:.1} / {:.1} MiB",
                bytes / 1_048_576.0,
                total / 1_048_576.0
            )
        } else {
            format!(
                "{:.2} / {:.2} GiB",
                bytes / 1_073_741_824.0,
                total / 1_073_741_824.0
            )
        };
        if stage == 5 && fraction >= 0.999 && fraction < 1.0 {
            detail.push_str("    ·    기기 응답 확인 중");
        } else if elapsed >= 3.0 && bytes > 0.0 && bytes < total {
            let rate = bytes / elapsed;
            detail.push_str(&format!(
                "    ·    평균 {:.1} MiB/s    ·    약 {} 남음",
                rate / 1_048_576.0,
                duration(((total - bytes) / rate).round().max(1.) as u64)
            ));
        }
        detail
    }

    fn stage_details(&self, stage: usize) -> String {
        if stage == 5 && self.stage_indeterminate {
            return format!(
                "전송량 조회 불가    ·    경과 {}",
                duration(self.stage_started.elapsed().as_secs())
            );
        }
        if stage == 1 || stage == 5 {
            let details = self.transfer_details(stage, self.stage_fraction);
            if stage == 5 {
                format!("예상 전송량  {details}")
            } else {
                details
            }
        } else {
            format!(
                "{} / 7  ·  {}  ·  경과 {}",
                stage + 1,
                self.step_names()[stage.min(6)],
                duration(self.stage_started.elapsed().as_secs())
            )
        }
    }

    fn browse_output(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_directory(&self.output_folder)
            .pick_folder()
        {
            self.output_folder = path.to_string_lossy().into_owned();
        }
    }

    fn browse_existing(&mut self) {
        let mut dialog = rfd::FileDialog::new();
        if !self.existing_folder.trim().is_empty() {
            dialog = dialog.set_directory(&self.existing_folder);
        }
        if let Some(path) = dialog.pick_folder() {
            self.existing_folder = path.to_string_lossy().into_owned();
        }
    }

    fn draw_confirmation(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.confirmation.as_ref() else {
            return;
        };
        let mut answer = None;
        egui::Window::new(if self.mode == Mode::Restore {
            "Android 복원 확인"
        } else {
            "기기 전체 초기화 확인"
        })
            .collapsible(false)
            .resizable(false)
            .vscroll(self.mode == Mode::Restore)
            .max_height((ctx.screen_rect().height() - 96.0).max(320.0))
            .default_width(520.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                if self.mode == Mode::Restore {
                    ui.heading("Android 백업을 복원할까요?");
                    ui.add_space(8.0);
                    ui.label(format!("9008 기기   {}", dialog.serial));
                    ui.label(format!("Android 백업   {}", dialog.backup.display()));
                    ui.label(format!("별도 작업 폴더   {}", self.output_folder));
                    if let Some(path) = &self.programmer_path {
                        ui.label(format!("Firehose   {}", path.display()));
                        ui.label(format!("SHA-256   {}", self.programmer_hash.as_deref().unwrap_or("확인 불가")));
                        ui.label("선택한 Firehose 출처 신뢰 확인됨");
                    } else {
                        ui.label("Firehose   동봉본");
                    }
                    ui.add_space(8.0);
                    ui.colored_label(
                        if ctx.style().visuals.dark_mode { egui::Color32::LIGHT_RED } else { RED },
                        "복원하면 기기의 현재 파티션과 사용자 데이터가 지워지고 Android 백업을 기록합니다.",
                    );
                    ui.label("전환 후 중단되면 기기를 다시 9008 모드로 진입시키고 같은 백업 폴더를 선택하세요.");
                    ui.add_space(8.0);
                    ui.label("계속하려면 아래에 ‘복원’을 입력하세요.");
                    ui.add(egui::TextEdit::singleline(&mut self.restore_word).hint_text("복원"));
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("복원 취소").clicked() { answer = Some(false); }
                        ui.add_space(8.0);
                        if ui.add_enabled(self.restore_word == "복원", egui::Button::new(egui::RichText::new("Android 복원 진행").color(egui::Color32::WHITE)).fill(RED).min_size(egui::vec2(180.0, 38.0))).clicked() {
                            answer = Some(true);
                        }
                    });
                } else {
                    egui::ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 360.0).clamp(170.0, 310.0))
                    .show(ui, |ui| {
                    ui.label(format!("칩 식별자   {}", dialog.serial));
                    ui.label(format!("Android 전체 백업 검증 완료\n{}", dialog.backup.display()));
                    ui.add_space(6.0);
                    ui.label(&dialog.wifi_summary);
                    ui.label(format!("Ubuntu 계정   {}    ·    호스트명   {}", self.username, self.hostname));
                    if cfg!(feature="standalone"){
                        if !self.wifi_enabled && self.selected_wifi_summary.contains("사용 안 함"){
                            ui.label("Wi-Fi를 설정하지 않았다면 유선 인터넷을 연결하세요.");
                        }
                    }
                    ui.label(&dialog.ssh_summary);
                    if let Some(path) = &self.programmer_path {
                        ui.label(format!("Firehose   {}", path.display()));
                        ui.label(format!("SHA-256   {}", self.programmer_hash.as_deref().unwrap_or("확인 불가")));
                        ui.label("선택한 Firehose 출처 신뢰 확인됨");
                    } else {
                        ui.label("Firehose   동봉본");
                    }
                    });
                    ui.separator();
                    ui.colored_label(
                        if ctx.style().visuals.dark_mode { egui::Color32::LIGHT_RED } else { RED },
                        "승인하면 UFS 저장 공간을 초기화합니다. Android와 모든 사용자 데이터가 삭제됩니다.",
                    );
                    ui.strong("승인 후 전원과 USB를 유지하세요. 설치를 중단하면 부팅할 수 없게 될 수 있습니다.");
                    if cfg!(feature = "standalone") {
                        ui.add_space(5.0);
                        ui.label(format!("첫 부팅 동작   {}", auto_reboot_summary(self.auto_reboot)));
                        if self.auto_reboot {
                            ui.label("기록 후에도 본체에서 약 25~30분간 설치가 이어집니다. 전원과 인터넷을 유지하세요.");
                            ui.label("재부팅 예고가 뜨면 sudo shutdown -c 명령으로 예약만 취소할 수 있습니다.");
                        } else {
                            ui.label("Windows 설치기 완료 뒤에도 Ubuntu 초기 설정이 이어집니다. 자동 재부팅은 하지 않으며 설정 완료 후 직접 재부팅하세요.");
                        }
                    }
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if ui.button("설치 취소").clicked() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                            answer = Some(false);
                        }
                        ui.add_space(8.0);
                        if ui.add(egui::Button::new(egui::RichText::new("Ubuntu 설치 진행").color(egui::Color32::WHITE)).fill(RED).min_size(egui::vec2(170.0, 38.0))).clicked() {
                            answer = Some(true);
                        }
                    });
                }
            });
        if let Some(value) = answer {
            if let Some(dialog) = self.confirmation.take() {
                let _ = dialog.reply.send(value);
            }
        }
    }
}

impl eframe::App for InstallerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();
        self.scan_targets();
        self.render(ctx);
    }
}
impl InstallerApp {
    fn render(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.closing_prompt {
                self.closing_prompt = true;
            }
        }

        self.surface(ctx);
        self.draw_confirmation(ctx);
        if self.closing_prompt {
            egui::Window::new("설치기 닫기")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    if self.busy {
                        ui.heading("작업 중에는 설치기를 닫을 수 없습니다.");
                        if self.confirmation.is_some() {
                            ui.label("아직 기기 기록 전입니다. 계속하지 않으려면 설치 확인창에서 ‘설치 취소’를 선택하세요.");
                        } else if self.stage.is_some_and(|stage| stage >= 4) {
                            ui.label("UFS 전환·기록·기기 검증 중입니다. 전원과 USB를 유지하고 작업을 중단하지 마세요.");
                        } else {
                            ui.label("백업 또는 설치 준비가 진행 중입니다. 전원과 USB 연결을 유지하고 이 창을 열어 두세요.");
                        }
                    } else {
                        ui.label("설치기를 닫으시겠습니까?");
                    }
                    ui.horizontal(|ui| {
                        if ui.button("계속 사용").clicked() {
                            self.closing_prompt = false;
                        }
                        if !self.busy && ui.button("닫기").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                });
        }
        if let Some((installed, message)) = &self.finished {
            let title = if *installed {
                if self.mode == Mode::Install && cfg!(feature = "standalone") {
                    "기록 완료 · Ubuntu 설정 진행 중"
                } else {
                    "설치 완료"
                }
            } else {
                "설치 취소"
            };
            let mut close = false;
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .default_width(500.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(message.as_str());
                    if ui.button("확인").clicked() {
                        close = true;
                    }
                });
            if close {
                self.finished = None;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

fn dirs_home() -> String {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .to_string_lossy()
        .into_owned()
}

fn public_key_algorithm(key: &str) -> Option<&'static str> {
    let algorithm = key.split_ascii_whitespace().next()?;
    match algorithm {
        "ssh-ed25519" => Some("Ed25519"),
        "ssh-rsa" => Some("RSA"),
        "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521" => Some("ECDSA"),
        _ => None,
    }
}

fn auto_reboot_summary(enabled: bool) -> &'static str {
    if enabled {
        "켬 · Ubuntu 보드 검증 뒤 60초 안내 후 자동 재부팅"
    } else {
        "끔 · Ubuntu 설정 완료 뒤 직접 재부팅"
    }
}

fn install_completion_message(username: &str, auto_reboot: bool) -> String {
    let next = if auto_reboot {
        "검증이 끝나면 60초 안내 후 자동 재부팅합니다. 재부팅 예고가 뜨면 sudo shutdown -c 명령으로 예약만 취소할 수 있습니다."
    } else {
        "자동 재부팅은 하지 않습니다. READY를 확인한 뒤 직접 재부팅하세요."
    };
    format!(
        "Windows 설치기의 기록 완료는 Ubuntu 초기 설정 완료를 뜻하지 않습니다.\n\n로그인 화면이 떠도 약 25~30분간 설치가 이어질 수 있습니다. 전원과 인터넷을 유지하세요.\n\n{} 계정에서 완료 확인\nsudo test -f /var/lib/sm6225-setup/ready && echo READY\n\n{}",
        username, next
    )
}

fn valid_public_key(key: &str) -> bool {
    crate::network::public_line(key).is_ok()
}

impl Drop for InstallerApp {
    fn drop(&mut self) {
        self.password.zeroize();
        self.password_again.zeroize();
        self.wifi_password.zeroize();
    }
}

fn duration(seconds: u64) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn backup_bytes() -> f64 {
    crate::ANDROID
        .iter()
        .map(|sectors| *sectors as f64 * 4096.0)
        .sum()
}

#[cfg(test)]
#[path = "gui_preview.rs"]
mod preview;
#[cfg(test)]
#[path = "gui_checks.rs"]
mod tests;
