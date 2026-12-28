use anyhow::{anyhow, bail, ensure, Context, Result};
use regex::Regex;
use roxmltree::Document;
use serde_json::Value;
use serialport::{SerialPortType, UsbPortInfo};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};
use wait_timeout::ChildExt;

const BLOCK: u64 = 4096;

fn port_identity(name: &str, usb: &UsbPortInfo) -> String {
    format!(
        "{name} VID_{:04X}&PID_{:04X} serial={} manufacturer={} product={}",
        usb.vid,
        usb.pid,
        usb.serial_number.as_deref().unwrap_or(""),
        usb.manufacturer.as_deref().unwrap_or(""),
        usb.product.as_deref().unwrap_or("")
    )
}

pub fn targets() -> Result<Vec<String>> {
    let mut found = Vec::new();
    for p in serialport::available_ports().context("COM 포트 검색 실패")? {
        if let SerialPortType::UsbPort(usb) = p.port_type {
            if usb.vid == 0x05c6 && usb.pid == 0x9008 {
                found.push(port_identity(&p.port_name, &usb));
            }
        }
    }
    found.sort();
    Ok(found)
}

fn target_port(identity: &str) -> Result<&str> {
    identity
        .split_once(' ')
        .map(|p| p.0)
        .ok_or_else(|| anyhow!("잘못된 COM 식별 정보"))
}

fn digest_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?im)^[ \t]*([a-f0-9]{64})[ \t]*\r?$").unwrap())
}

fn parse_digest(output: &str) -> Result<String> {
    let hits: Vec<_> = digest_pattern().captures_iter(output).collect();
    ensure!(hits.len() == 1, "QDL에서 SHA-256 값을 받지 못했습니다.");
    Ok(hits[0][1].to_ascii_lowercase())
}

fn as_u64(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

fn valid_uid(uid: &str) -> bool {
    let s = uid.trim().to_ascii_lowercase();
    !matches!(s.as_str(), "" | "0" | "none" | "0x0" | "unknown")
        && !Regex::new(r"^(?:0x)?0+$").unwrap().is_match(&s)
}

fn decode_info(messages: &[String]) -> Result<(String, u64)> {
    for text in messages {
        let Some(start) = text.find('{') else {
            continue;
        };
        let Ok(root) = serde_json::from_str::<Value>(&text[start..]) else {
            continue;
        };
        let Some(info) = root.get("storage_info") else {
            continue;
        };
        let (Some(block_size), Some(total)) = (
            info.get("block_size").and_then(as_u64),
            info.get("total_blocks").and_then(as_u64),
        ) else {
            continue;
        };
        ensure!(block_size == BLOCK, "4096바이트 UFS가 아닙니다.");
        let uid = info
            .get("serial_num")
            .or_else(|| info.get("serial_number"))
            .and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
            .unwrap_or_default()
            .trim()
            .to_owned();
        ensure!(valid_uid(&uid), "UFS 일련번호를 확인할 수 없습니다.");
        let memory_type = info
            .get("memory_type")
            .and_then(Value::as_str)
            .unwrap_or("ufs");
        ensure!(
            memory_type.eq_ignore_ascii_case("ufs"),
            "UFS 장치가 아닙니다."
        );
        return Ok((uid, total));
    }
    bail!("Firehose가 UFS 용량 정보를 제공하지 않았습니다.")
}

fn check_response(messages: &[String], lun: usize) -> Result<(String, u64)> {
    let values = decode_info(messages)?;
    static CURRENT: OnceLock<Regex> = OnceLock::new();
    static LOCK: OnceLock<Regex> = OnceLock::new();
    let current = CURRENT.get_or_init(|| {
        Regex::new(r"(?i)UFS Current LUN Number:\s*=\s*(0x[0-9a-f]+|\d+)").unwrap()
    });
    let lock = LOCK
        .get_or_init(|| Regex::new(r"(?i)UFS bConfigDescrLock:\s*=?\s*(0x[0-9a-f]+|\d+)").unwrap());
    for text in messages {
        if let Some(m) = current.captures(text) {
            ensure!(parse_num(&m[1])? == lun as u64, "다른 LU의 용량 응답");
        }
        if let Some(m) = lock.captures(text) {
            ensure!(parse_num(&m[1])? == 0, "UFS 구성 잠금이 설정됨");
        }
    }
    Ok(values)
}

fn parse_num(s: &str) -> Result<u64> {
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Ok(u64::from_str_radix(hex, 16)?)
    } else {
        Ok(s.parse()?)
    }
}

fn geometry(port: &str, lun: usize) -> Result<(String, u64)> {
    let mut com = serialport::new(port, 115200)
        .timeout(Duration::from_millis(300))
        .open()
        .with_context(|| format!("{port} 열기 실패"))?;
    com.set_timeout(Duration::from_millis(300))?;
    let request = format!(
        "<?xml version=\"1.0\" ?><data><getstorageinfo physical_partition_number=\"{lun}\" /></data>"
    );
    com.write_all(request.as_bytes())?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut buf = Vec::new();
    let mut messages = Vec::new();
    let mut chunk = [0u8; 4096];
    while Instant::now() < deadline {
        match com.read(&mut chunk) {
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e.into()),
        }
        ensure!(buf.len() < 262144, "저장소 응답 한도 초과");
        while let Some(at) = find_bytes(&buf, b"</data>") {
            let raw: Vec<u8> = buf.drain(..at + 7).collect();
            let body = String::from_utf8_lossy(&raw).into_owned();
            let body = body.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
            let doc = Document::parse(body).context("Firehose XML 응답 파싱 실패")?;
            let root = doc.root_element();
            for node in root.children().filter(|n| n.is_element()) {
                match node.tag_name().name() {
                    "log" => messages.push(node.attribute("value").unwrap_or_default().to_owned()),
                    "response" => {
                        ensure!(
                            node.attribute("value") == Some("ACK"),
                            "UFS 정보 요청 거절 LU{lun}"
                        );
                        return check_response(&messages, lun);
                    }
                    _ => {}
                }
            }
        }
    }
    bail!("LU{lun} 용량 응답 시간 초과")
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn normalized_hash(hash: &str) -> Result<String> {
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "Firehose SHA-256 형식 오류"
    );
    Ok(hash.to_ascii_lowercase())
}

fn file_hash(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "Firehose 파일이 안전하지 않습니다."
    );
    let mut file = fs::File::open(path)?;
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let mut buf = [0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

fn selected_programmer(folder: &Path, expected: &str) -> Result<()> {
    let expected = normalized_hash(expected)?;
    ensure!(
        file_hash(&folder.join("firehose.elf"))? == expected,
        "작업 폴더 Firehose 해시 불일치"
    );
    Ok(())
}

fn default_programmer_hash() -> Result<&'static str> {
    crate::pins::FILES
        .iter()
        .find(|(name, _)| *name == "firehose.elf")
        .map(|(_, hash)| *hash)
        .ok_or_else(|| anyhow!("기본 Firehose SHA-256 누락"))
}

fn dryrun_programmer(folder: &Path, name: &str, selected_hash: &str) -> Result<&'static str> {
    let candidates: &[&str] = if name == "sm6225-android-restore-program.xml" {
        &["sm6225-firehose.elf", "firehose.elf"]
    } else {
        &["firehose.elf"]
    };
    let selected = normalized_hash(selected_hash)?;
    let default = default_programmer_hash()?.to_owned();
    for candidate in candidates {
        let path = folder.join(candidate);
        if path.exists() && !path.is_symlink() {
            let actual = file_hash(&path)?;
            if actual == selected || actual == default {
                return Ok(if *candidate == "firehose.elf" {
                    "firehose.elf"
                } else {
                    "sm6225-firehose.elf"
                });
            }
        }
    }
    bail!("복원 모의 실행용 Firehose 해시 불일치")
}

// The writer also sends protocol messages. Only a successful QDL summary can
// complete this estimate. Verification remains a separate operation.
fn transfer_fraction(sent: u64, total: u64) -> f32 {
    ((sent as f64 / total.max(1) as f64) as f32).min(0.999)
}

fn wait_for_writer(
    child: &mut std::process::Child,
    total: u64,
    report: &mut dyn FnMut(f32),
) -> std::io::Result<std::process::ExitStatus> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::{GetProcessIoCounters, IO_COUNTERS};
    let mut high = 0;
    let mut unavailable = false;
    let mut io = IO_COUNTERS::default();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        // Observe the specific child we launched, without opening the 9008 port.
        if unsafe { GetProcessIoCounters(child.as_raw_handle(), &mut io) } != 0 {
            if unavailable || io.WriteTransferCount > high {
                high = high.max(io.WriteTransferCount);
                report(transfer_fraction(high, total));
                unavailable = false;
            }
        } else if !unavailable && high == 0 {
            report(-1.0);
            unavailable = true;
        }
        thread::sleep(Duration::from_millis(400));
    }
}

fn spawn_qdl(
    assets: &Path,
    folder: &Path,
    args: &[String],
    timeout: Option<Duration>,
    progress: Option<&mut dyn FnMut(f32)>,
    progress_total: u64,
) -> Result<String> {
    let exe = assets.join("qdl.exe");
    let mut command = Command::new(&exe);
    command
        .arg("--color=never")
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("QDL 실행 실패: {}", exe.display()))?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out_thread = thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stdout.read_to_end(&mut b);
        b
    });
    let err_thread = thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stderr.read_to_end(&mut b);
        b
    });
    let status = if let Some(limit) = timeout {
        match child.wait_timeout(limit)? {
            Some(s) => s,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("QDL 시간 초과");
            }
        }
    } else if let Some(report) = progress {
        ensure!(progress_total > 0, "전송 예상량이 없습니다.");
        wait_for_writer(&mut child, progress_total, report)?
    } else {
        child.wait()?
    };
    let mut output = out_thread
        .join()
        .map_err(|_| anyhow!("QDL stdout 수집 실패"))?;
    output.extend(
        err_thread
            .join()
            .map_err(|_| anyhow!("QDL stderr 수집 실패"))?,
    );
    let text = String::from_utf8_lossy(&output).replace('\r', "\n");
    ensure!(
        status.success() && !text.contains("ERR:"),
        "QDL 종료 {}\n{}",
        status.code().unwrap_or(-1),
        tail(&text, 420)
    );
    Ok(text)
}

fn tail(s: &str, max: usize) -> &str {
    if s.len() <= max {
        s
    } else {
        let start = s
            .char_indices()
            .find(|(i, _)| s.len() - *i <= max)
            .map(|(i, _)| i)
            .unwrap_or(0);
        &s[start..]
    }
}

#[cfg(test)]
fn prepare_firehose(folder: &Path) -> Result<()> {
    let local = folder.join("firehose.elf");
    ensure!(local.is_file(), "작업 폴더의 Firehose가 없습니다.");
    ensure!(
        !fs::symlink_metadata(&local)?.file_type().is_symlink(),
        "Firehose 복사본이 심볼릭 링크입니다."
    );
    let expected = crate::pins::FILES
        .iter()
        .find(|(name, _)| *name == "firehose.elf")
        .map(|(_, hash)| *hash)
        .ok_or_else(|| anyhow!("Firehose 고정 해시 누락"))?;
    let bytes = fs::read(&local)?;
    use sha2::{Digest, Sha256};
    ensure!(
        hex::encode(Sha256::digest(bytes)) == expected,
        "Firehose 복사본 검증 실패"
    );
    Ok(())
}

#[cfg(test)]
fn run(
    assets: &Path,
    folder: &Path,
    args: &[String],
    dry: bool,
    reset: bool,
    timeout: Option<Duration>,
) -> Result<String> {
    if folder.canonicalize()? != assets.canonicalize()? {
        prepare_firehose(folder)?;
    }
    run_with_programmer(
        assets,
        folder,
        args,
        dry,
        reset,
        timeout,
        "firehose.elf",
        None,
        0,
    )
}

fn run_with_programmer(
    assets: &Path,
    folder: &Path,
    args: &[String],
    dry: bool,
    reset: bool,
    timeout: Option<Duration>,
    programmer: &str,
    progress: Option<&mut dyn FnMut(f32)>,
    progress_total: u64,
) -> Result<String> {
    let mut full = Vec::new();
    if dry {
        full.push("--dry-run".to_owned());
    }
    if !reset {
        full.push("--skip-reset".to_owned());
    }
    full.extend([
        "--backend=qud".to_owned(),
        "--storage=ufs".to_owned(),
        programmer.to_owned(),
    ]);
    full.extend_from_slice(args);
    spawn_qdl(assets, folder, &full, timeout, progress, progress_total)
}

#[cfg(test)]
pub fn rehearsal(assets: &Path, folder: &Path, sizes: &[u64], name: &str) -> Result<()> {
    let profile = if sizes == crate::UBUNTU {
        "ufs4.xml"
    } else {
        "ufs6.xml"
    };
    let profile_args = vec![profile.to_owned()];
    let provisioning = run(
        assets,
        assets,
        &profile_args,
        true,
        false,
        Some(Duration::from_secs(120)),
    )?;
    ensure!(
        provisioning.contains("UFS provisioning succeeded"),
        "UFS 모의 실행 실패"
    );
    let programmer = if folder.canonicalize()? != assets.canonicalize()?
        && name == "sm6225-android-restore-program.xml"
    {
        "sm6225-firehose.elf"
    } else {
        "firehose.elf"
    };
    if folder.canonicalize()? != assets.canonicalize()? && programmer == "firehose.elf" {
        prepare_firehose(folder)?;
    }
    let reply = run_with_programmer(
        assets,
        folder,
        &[name.to_owned()],
        true,
        false,
        Some(Duration::from_secs(3600)),
        programmer,
        None,
        0,
    )?;
    let count = crate::chunks(sizes).len();
    ensure!(
        reply.contains(&format!("flashed {count} partitions")),
        "QDL 기록 구간 수 불일치\n{}",
        tail(&reply, 220)
    );
    Ok(())
}

fn classify_restore_layout(first: &[u64], extra: Option<[u64; 2]>) -> Result<Vec<u64>> {
    const LEGACY_4: [u64; 4] = [7_794_688, 2048, 2048, 8192];
    if first == LEGACY_4 || first == crate::UBUNTU {
        ensure!(extra.is_none(), "4-LUN 용량 응답에 추가 LU가 포함됨");
        return Ok(first.to_vec());
    }
    ensure!(first.len() == 4, "지원하지 않는 복원 전 LUN 구성");
    let extra = extra.context("6-LUN Android 용량 응답 누락")?;
    let mut six = first.to_vec();
    six.extend(extra);
    ensure!(six == crate::ANDROID, "지원하지 않는 UFS LUN 구성");
    Ok(six)
}

pub fn rehearsal_selected(
    assets: &Path,
    runtime: &Path,
    folder: &Path,
    sizes: &[u64],
    name: &str,
    programmer_hash: &str,
) -> Result<()> {
    ensure!(
        sizes == crate::ANDROID || sizes == crate::UBUNTU,
        "선택된 QDL 모의 실행 크기 오류"
    );
    ensure!(
        matches!(
            name,
            "restore.xml"
                | "program.xml"
                | "program-full.xml"
                | "sm6225-android-restore-program.xml"
        ),
        "QDL 모의 실행 계획 오류"
    );
    selected_programmer(runtime, programmer_hash)?;
    let profile = if sizes == crate::ANDROID {
        "ufs6.xml"
    } else {
        "ufs4.xml"
    };
    let provisioning = run_with_programmer(
        assets,
        runtime,
        &[profile.to_owned()],
        true,
        false,
        Some(Duration::from_secs(120)),
        "firehose.elf",
        None,
        0,
    )?;
    ensure!(
        provisioning.contains("UFS provisioning succeeded"),
        "UFS 모의 실행 실패"
    );
    rehearsal_selected_plan(
        assets,
        runtime,
        folder,
        sizes,
        name,
        crate::chunks(sizes).len(),
        programmer_hash,
    )
}

pub fn rehearsal_selected_plan(
    assets: &Path,
    runtime: &Path,
    folder: &Path,
    sizes: &[u64],
    name: &str,
    expected_count: usize,
    programmer_hash: &str,
) -> Result<()> {
    ensure!(
        sizes == crate::ANDROID || sizes == crate::UBUNTU,
        "선택된 QDL 모의 실행 크기 오류"
    );
    ensure!(
        matches!(
            name,
            "restore.xml"
                | "program.xml"
                | "program-full.xml"
                | "sm6225-android-restore-program.xml"
        ),
        "QDL 모의 실행 계획 오류"
    );
    ensure!(expected_count > 0, "QDL 모의 실행 구간이 없습니다.");
    selected_programmer(runtime, programmer_hash)?;
    let programmer = dryrun_programmer(folder, name, programmer_hash)?;
    let reply = run_with_programmer(
        assets,
        folder,
        &[name.to_owned()],
        true,
        false,
        Some(Duration::from_secs(3600)),
        programmer,
        None,
        0,
    )?;
    ensure!(
        reply.contains(&format!("flashed {expected_count} partitions")),
        "QDL 기록 구간 수 불일치\n{}",
        tail(&reply, 220)
    );
    Ok(())
}

// Only the initial post-provision probe may see an unstable first block.
// The callbacks expose single-sector reads and identity checks only.
fn verify_end(
    lun: usize,
    sectors: u64,
    initial: bool,
    mut read: impl FnMut(u64) -> Result<String>,
    mut identity: impl FnMut() -> Result<()>,
) -> Result<bool> {
    let last = sectors.checked_sub(1).context("빈 LUN")?;
    let expected = format!("ERR: getsha256digest failed for {sectors}+0x1");
    let mut probe = || -> Result<(String, String)> {
        let before = read(last)?;
        let err = read(sectors)
            .err()
            .ok_or_else(|| anyhow!("LU{lun} 범위 초과 섹터가 읽혔습니다."))?;
        let detail = format!("{err:#}");
        let mut errors = detail
            .lines()
            .map(str::trim)
            .filter(|s| s.starts_with("ERR:"));
        ensure!(
            errors.next() == Some(expected.as_str()) && errors.next().is_none(),
            "LU{lun} 범위 끝을 확인하지 못했습니다: {detail}"
        );
        let after = read(last)?;
        identity()?;
        Ok((before, after))
    };
    let (first, after) = probe()?;
    if first == after {
        return Ok(false);
    }
    ensure!(initial, "LU{lun} 마지막 블록 재검증 실패");
    let (before_retry, after_retry) = probe()?;
    ensure!(
        after == before_retry && before_retry == after_retry,
        "LU{lun} 마지막 블록 반복 확인 실패. 기록 중단"
    );
    Ok(true)
}

pub struct Device {
    pub serial: String,
    pub uid: String,
    pub anchor: String,
    assets: PathBuf,
    runtime: PathBuf,
    programmer_hash: String,
    port: String,
    transition: Option<Vec<u64>>,
    previous_layout: Option<Vec<u64>>,
    boundaries: Option<Vec<u64>>,
    rechecked: Vec<usize>,
    restore_ready: bool,
    android_ready: bool,
    android_provision_attempted: bool,
    android_program_attempted: bool,
    ubuntu_provision_attempted: bool,
    ubuntu_program_attempted: bool,
}

impl Device {
    pub fn new(assets: &Path, runtime: &Path, programmer_hash: &str) -> Result<Self> {
        let programmer_hash = normalized_hash(programmer_hash)?;
        selected_programmer(runtime, &programmer_hash)?;
        let current = targets()?;
        ensure!(current.len() == 1, "9008 모드 기기 한 대만 연결하세요.");
        Ok(Self {
            serial: String::new(),
            uid: String::new(),
            anchor: String::new(),
            assets: assets.to_path_buf(),
            runtime: runtime.to_path_buf(),
            programmer_hash,
            port: current[0].clone(),
            transition: None,
            previous_layout: None,
            boundaries: None,
            rechecked: Vec::new(),
            restore_ready: false,
            android_ready: false,
            android_provision_attempted: false,
            android_program_attempted: false,
            ubuntu_provision_attempted: false,
            ubuntu_program_attempted: false,
        })
    }

    fn same(&self) -> Result<()> {
        ensure!(
            targets()? == [self.port.clone()],
            "연결 장치가 변경되었습니다. 작업을 중지합니다."
        );
        Ok(())
    }

    fn selected_runtime(&self) -> Result<()> {
        selected_programmer(&self.runtime, &self.programmer_hash)
    }

    fn selected_folder(&self, folder: &Path) -> Result<()> {
        selected_programmer(folder, &self.programmer_hash)
    }

    fn selected_run(
        &self,
        folder: &Path,
        args: &[String],
        dry: bool,
        reset: bool,
        timeout: Option<Duration>,
        progress: Option<&mut dyn FnMut(f32)>,
        progress_total: u64,
    ) -> Result<String> {
        self.same()?;
        self.selected_runtime()?;
        if folder != self.runtime {
            self.selected_folder(folder)?;
        }
        run_with_programmer(
            &self.assets,
            folder,
            args,
            dry,
            reset,
            timeout,
            "firehose.elf",
            progress,
            progress_total,
        )
    }

    pub fn start(&mut self) -> Result<()> {
        self.same()?;
        self.selected_runtime()?;
        let output = spawn_qdl(
            &self.assets,
            &self.runtime,
            &["chipinfo".into(), "--backend=qud".into()],
            Some(Duration::from_secs(40)),
            None,
            0,
        )?;
        static SERIAL: OnceLock<Regex> = OnceLock::new();
        let re = SERIAL
            .get_or_init(|| Regex::new(r"Chip serial number:\s*0x([a-fA-F0-9]{8})\b").unwrap());
        let m = re
            .captures(&output)
            .ok_or_else(|| anyhow!("Sahara 칩 일련번호를 읽을 수 없습니다."))?;
        ensure!(
            u32::from_str_radix(&m[1], 16)? != 0,
            "Sahara 칩 일련번호를 읽을 수 없습니다."
        );
        self.serial = m[1].to_ascii_uppercase();
        self.anchor = self.digest(0, 1, 1)?;
        self.check(&crate::ANDROID)?;
        Ok(())
    }

    fn read_geometry(&mut self, lun: usize) -> Result<u64> {
        self.same()?;
        let (uid, count) = geometry(target_port(&self.port)?, lun)?;
        if self.uid.is_empty() {
            self.uid = uid.clone();
        }
        ensure!(self.uid == uid, "UFS 식별값 변경");
        Ok(count)
    }

    fn prove_initial_end(&self, lun: usize, sectors: u64) -> Result<()> {
        verify_end(
            lun,
            sectors,
            false,
            |sector| self.digest(lun, sector, 1),
            || {
                self.same()?;
                let (uid, count) = geometry(target_port(&self.port)?, lun)?;
                ensure!(uid == self.uid, "경계 검사 중 UFS 변경");
                ensure!(count == sectors, "초기 LU{lun} 용량 변경");
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn start_restore(&mut self, expected_chip: &str, expected_ufs: &str) -> Result<Vec<u64>> {
        self.same()?;
        self.selected_runtime()?;
        let expected_chip = expected_chip
            .trim()
            .strip_prefix("0x")
            .or_else(|| expected_chip.trim().strip_prefix("0X"))
            .unwrap_or(expected_chip.trim())
            .to_ascii_uppercase();
        ensure!(
            expected_chip.len() == 8
                && expected_chip.bytes().all(|b| b.is_ascii_hexdigit())
                && u32::from_str_radix(&expected_chip, 16)? != 0,
            "기대 칩 일련번호 오류"
        );
        static SERIAL: OnceLock<Regex> = OnceLock::new();
        let re = SERIAL
            .get_or_init(|| Regex::new(r"Chip serial number:\s*0x([a-fA-F0-9]{8})\b").unwrap());
        let output = spawn_qdl(
            &self.assets,
            &self.runtime,
            &["chipinfo".into(), "--backend=qud".into()],
            Some(Duration::from_secs(40)),
            None,
            0,
        )?;
        let m = re
            .captures(&output)
            .ok_or_else(|| anyhow!("Sahara 칩 일련번호를 읽을 수 없습니다."))?;
        let serial = m[1].to_ascii_uppercase();
        ensure!(
            serial == expected_chip,
            "연결 칩이 선택한 Android 백업과 다릅니다."
        );
        self.serial = serial;
        self.anchor = self.digest(0, 1, 1)?;

        self.uid.clear();
        let first = (0..4)
            .map(|lun| self.read_geometry(lun))
            .collect::<Result<Vec<_>>>()?;
        let layout = if first == [7_794_688, 2048, 2048, 8192] || first == crate::UBUNTU {
            classify_restore_layout(&first, None)?
        } else {
            let extra = [self.read_geometry(4)?, self.read_geometry(5)?];
            classify_restore_layout(&first, Some(extra))?
        };
        ensure!(
            self.uid.eq_ignore_ascii_case(expected_ufs.trim()),
            "연결 UFS가 선택한 Android 백업과 다릅니다."
        );
        for lun in [0usize, 3] {
            self.prove_initial_end(lun, layout[lun])?;
        }
        self.previous_layout = Some(layout.clone());
        self.boundaries = None;
        self.restore_ready = true;
        Ok(layout)
    }

    fn check_boundaries(&mut self, sizes: &[u64]) -> Result<()> {
        let initial = self.boundaries.is_none() && self.transition.as_deref() == Some(sizes);
        for (lun, &n) in sizes.iter().enumerate() {
            let repeated = verify_end(
                lun,
                n,
                initial,
                |sector| self.digest(lun, sector, 1),
                || {
                    self.same()?;
                    let (uid, count) = geometry(target_port(&self.port)?, lun)?;
                    ensure!(uid == self.uid, "경계 검사 중 UFS 변경");
                    let old = self
                        .previous_layout
                        .as_ref()
                        .and_then(|v| v.get(lun))
                        .copied()
                        .or_else(|| {
                            if sizes == crate::UBUNTU {
                                crate::ANDROID.get(lun).copied()
                            } else {
                                crate::UBUNTU.get(lun).copied()
                            }
                        });
                    ensure!(
                        count == n || count == 0 || old == Some(count),
                        "경계 검사 중 LU{lun} 용량 변경"
                    );
                    Ok(())
                },
            )?;
            if repeated {
                self.rechecked.push(lun);
            }
        }
        self.boundaries = Some(sizes.to_vec());
        Ok(())
    }

    pub fn check(&mut self, sizes: &[u64]) -> Result<()> {
        let after = self.transition.as_deref() == Some(sizes);
        let mut stale = false;
        for (lun, &expected) in sizes.iter().enumerate() {
            self.same()?;
            let (uid, count) = geometry(target_port(&self.port)?, lun)?;
            if self.uid.is_empty() {
                self.uid = uid.clone();
            }
            ensure!(self.uid == uid, "UFS 식별값 변경");
            if after && count != expected {
                let default_old = if sizes == crate::UBUNTU {
                    &crate::ANDROID[..]
                } else {
                    &crate::UBUNTU[..]
                };
                let old = self.previous_layout.as_deref().unwrap_or(default_old);
                ensure!(
                    count == 0 || old.get(lun).is_some_and(|v| *v == count),
                    "알 수 없는 전환 후 용량 LU{lun}: {count}"
                );
                stale = true;
                continue;
            }
            if !after && lun == 0 && count == crate::UBUNTU[0] && sizes == crate::ANDROID {
                bail!("이미 4-LUN 구성입니다. 순정 신규 설치 대상에서 제외했습니다. 저장소 변경은 없습니다.");
            }
            ensure!(
                count == expected,
                "지원하지 않는 LU{lun} 용량 {count} / 예상 {expected}"
            );
        }
        if after && (self.boundaries.as_deref() != Some(sizes) || stale) {
            self.check_boundaries(sizes)?;
        }
        Ok(())
    }

    pub fn digest(&self, lun: usize, start: u64, count: u64) -> Result<String> {
        self.same()?;
        let out = self.selected_run(
            &self.runtime,
            &["sha256".into(), format!("{lun}/{start}+{count}")],
            false,
            false,
            Some(Duration::from_secs(240)),
            None,
            0,
        )?;
        parse_digest(&out)
    }

    pub fn read(&self, folder: &Path, lun: usize, count: u64) -> Result<()> {
        self.same()?;
        self.selected_folder(folder)?;
        let filename = format!("lun{lun}.img");
        ensure!(!folder.join(&filename).exists(), "기존 백업 덮어쓰기 금지");
        self.selected_run(
            folder,
            &["read".into(), format!("{lun}/0+{count}"), filename],
            false,
            false,
            Some(Duration::from_secs(7200)),
            None,
            0,
        )?;
        Ok(())
    }

    pub fn provision(&mut self) -> Result<Vec<usize>> {
        self.same()?;
        self.check(&crate::ANDROID)?;
        ensure!(
            !self.ubuntu_provision_attempted && !self.android_provision_attempted,
            "UFS 프로비저닝은 재시도하지 않습니다."
        );
        self.ubuntu_provision_attempted = true;
        let text = self.selected_run(
            &self.runtime,
            &["ufs4.xml".into()],
            false,
            false,
            None,
            None,
            0,
        )?;
        ensure!(
            text.contains("UFS provisioning succeeded"),
            "UFS 전환 결과 확인 필요"
        );
        self.transition = Some(crate::UBUNTU.to_vec());
        self.previous_layout = Some(crate::ANDROID.to_vec());
        self.boundaries = None;
        self.check(&crate::UBUNTU)?;
        Ok(std::mem::take(&mut self.rechecked))
    }

    pub fn provision_android(&mut self, previous: &[u64]) -> Result<Vec<usize>> {
        ensure!(self.restore_ready, "Android 복원 대상을 먼저 확인하세요.");
        ensure!(
            self.previous_layout.as_deref() == Some(previous),
            "복원 전 LUN 구성이 변경되었습니다."
        );
        ensure!(
            previous == crate::ANDROID
                || previous == [7_794_688, 2048, 2048, 8192]
                || previous == crate::UBUNTU,
            "지원하지 않는 복원 전 LUN 구성"
        );
        self.same()?;
        self.check(previous)?;
        if previous == crate::ANDROID {
            self.android_ready = true;
            return Ok(std::mem::take(&mut self.rechecked));
        }
        ensure!(
            !self.android_provision_attempted,
            "Android 프로비저닝은 재시도하지 않습니다."
        );
        self.android_provision_attempted = true;
        let text = self.selected_run(
            &self.runtime,
            &["ufs6.xml".into()],
            false,
            false,
            None,
            None,
            0,
        )?;
        ensure!(
            text.contains("UFS provisioning succeeded"),
            "Android UFS 전환 결과 확인 필요"
        );
        self.transition = Some(crate::ANDROID.to_vec());
        self.previous_layout = Some(previous.to_vec());
        self.boundaries = None;
        self.check(&crate::ANDROID)?;
        self.android_ready = true;
        Ok(std::mem::take(&mut self.rechecked))
    }

    pub fn program_sparse(
        &mut self,
        folder: &Path,
        expected_count: usize,
        selected_bytes: u64,
        mut report: impl FnMut(f32),
    ) -> Result<()> {
        ensure!(
            !self.ubuntu_program_attempted,
            "Ubuntu 기록은 재시도하지 않습니다."
        );
        ensure!(
            expected_count > 0
                && selected_bytes > 0
                && selected_bytes <= crate::UBUNTU.iter().sum::<u64>() * BLOCK,
            "Ubuntu 전송 계획 크기 오류"
        );
        self.same()?;
        self.check(&crate::UBUNTU)?;
        self.ubuntu_program_attempted = true;
        self.program_plan(
            folder,
            "program.xml",
            expected_count,
            selected_bytes,
            true,
            &mut report,
        )
    }

    fn program_plan(
        &self,
        folder: &Path,
        plan: &str,
        expected_count: usize,
        selected_bytes: u64,
        require_boot_lun: bool,
        report: &mut dyn FnMut(f32),
    ) -> Result<()> {
        let text = self.selected_run(
            folder,
            &[plan.to_owned()],
            false,
            false,
            None,
            Some(report),
            selected_bytes,
        )?;
        let summary_ok = if expected_count == 1 {
            text.contains("flashed 1 partition")
        } else {
            text.contains(&format!("flashed {expected_count} partitions"))
        };
        ensure!(
            summary_ok && (!require_boot_lun || text.contains("partition 1 is now bootable")),
            "기록 수 또는 부트 LUN 확인 실패\n{}",
            tail(&text, 300)
        );
        report(1.0);
        Ok(())
    }

    pub fn repair_skipped_chunks(
        &mut self,
        folder: &Path,
        count: usize,
        sectors: u64,
        mut report: impl FnMut(f32),
    ) -> Result<()> {
        ensure!(
            self.ubuntu_program_attempted
                && count > 0
                && count <= crate::UBUNTU[0].div_ceil(65_536) as usize
                && (1..=crate::UBUNTU[0]).contains(&sectors),
            "허용되지 않은 LU0 복구 계획"
        );
        self.same()?;
        self.check(&crate::UBUNTU)?;
        self.program_plan(
            folder,
            "repair-lu0.xml",
            count,
            sectors * BLOCK,
            false,
            &mut report,
        )
    }

    pub fn program_android(&mut self, folder: &Path, mut report: impl FnMut(f32)) -> Result<()> {
        ensure!(
            self.restore_ready && self.android_ready,
            "Android UFS 구성을 먼저 확인하세요."
        );
        ensure!(
            !self.android_program_attempted,
            "Android 기록은 재시도하지 않습니다."
        );
        self.same()?;
        self.check(&crate::ANDROID)?;
        self.selected_folder(folder)?;
        self.android_program_attempted = true;
        let text = self.selected_run(
            folder,
            &["restore.xml".into()],
            false,
            false,
            None,
            Some(&mut report),
            crate::ANDROID.iter().sum::<u64>() * BLOCK,
        )?;
        let count = crate::chunks(&crate::ANDROID).len();
        ensure!(count == 125, "Android 복원 계획 구간 수 오류");
        ensure!(
            text.contains(&format!("flashed {count} partitions"))
                && text.contains("partition 1 is now bootable"),
            "Android 기록 구간 수 또는 부트 LUN 확인 실패\n{}",
            tail(&text, 300)
        );
        report(1.0);
        Ok(())
    }

    pub fn reset(&self) -> Result<()> {
        self.same()?;
        self.selected_run(
            &self.runtime,
            &["reset".into()],
            false,
            true,
            Some(Duration::from_secs(40)),
            None,
            0,
        )?;
        for _ in 0..25 {
            thread::sleep(Duration::from_millis(600));
            if targets()?.is_empty() {
                return Ok(());
            }
        }
        bail!("리셋을 보냈지만 9008 연결이 남아 있습니다. 장치 상태를 확인하세요.")
    }
}

#[cfg(test)]
mod tests {
    use super::{check_response, classify_restore_layout, decode_info, parse_digest, verify_end};

    #[test]
    fn restore_layouts_are_exact_and_bounded() {
        let legacy = [7_794_688, 2048, 2048, 8192];
        assert_eq!(classify_restore_layout(&legacy, None).unwrap(), legacy);
        assert_eq!(
            classify_restore_layout(&crate::UBUNTU, None).unwrap(),
            crate::UBUNTU
        );
        let first = &crate::ANDROID[..4];
        assert_eq!(
            classify_restore_layout(first, Some([crate::ANDROID[4], crate::ANDROID[5]])).unwrap(),
            crate::ANDROID
        );
        assert!(classify_restore_layout(first, Some([crate::ANDROID[4], 0])).is_err());
        assert!(classify_restore_layout(&[7_794_687, 2048, 2048, 8192], None).is_err());
        assert!(classify_restore_layout(&legacy, Some([0, 0])).is_err());
    }

    #[test]
    fn selected_hash_requires_sha256_hex() {
        assert!(super::normalized_hash(&"a".repeat(64)).is_ok());
        assert!(super::normalized_hash(&"g".repeat(64)).is_err());
        assert!(super::normalized_hash(&"a".repeat(63)).is_err());
    }

    #[test]
    fn transfer_only_finishes_after_summary() {
        let bytes = crate::UBUNTU.iter().sum::<u64>() * super::BLOCK;
        assert_eq!(super::transfer_fraction(0, bytes), 0.0);
        assert_eq!(super::transfer_fraction(bytes / 2, bytes), 0.5);
        assert_eq!(super::transfer_fraction(bytes, bytes), 0.999);
        assert_eq!(super::transfer_fraction(bytes + 65536, bytes), 0.999);
    }

    #[test]
    fn progress_test_writer() {
        if std::env::var_os("SM_TEST_PROGRESS_CHILD").is_none() {
            return;
        }
        use std::io::Write;
        for _ in 0..4 {
            std::io::stdout().write_all(&vec![b'x'; 262144]).unwrap();
            std::io::stdout().flush().unwrap();
            std::thread::sleep(super::Duration::from_millis(350));
        }
    }

    #[test]
    fn child_writes_report_live_progress() {
        let mut child = super::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "transport::tests::progress_test_writer",
                "--nocapture",
            ])
            .env("SM_TEST_PROGRESS_CHILD", "1")
            .stdout(super::Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdout.take().unwrap();
        let drain =
            std::thread::spawn(move || std::io::copy(&mut pipe, &mut std::io::sink()).unwrap());
        let mut samples = Vec::new();
        let exit = super::wait_for_writer(&mut child, 1 << 20, &mut |v| samples.push(v)).unwrap();
        assert!(exit.success());
        assert!(drain.join().unwrap() >= 1 << 20);
        assert!(samples.len() >= 2 && samples.windows(2).all(|w| w[0] <= w[1]));
        assert!(samples.iter().any(|v| *v > 0.10 && *v < 0.95));
        assert!(samples.iter().all(|v| *v >= 0.0 && *v < 1.0));
    }

    fn simulate(
        samples: &[&str],
        initial: bool,
        changed: usize,
    ) -> (Option<bool>, Vec<u64>, usize) {
        let mut trace = vec![];
        let mut checked = 0;
        let mut seq = samples.iter();
        let r = verify_end(
            1,
            2048,
            initial,
            |sector| {
                trace.push(sector);
                match *seq.next().expect("unexpected read") {
                    "-" => anyhow::bail!("QDL 종료 1\nERR: getsha256digest failed for 2048+0x1\n"),
                    "!" => anyhow::bail!("timeout"),
                    "?" => {
                        anyhow::bail!("ERR: getsha256digest failed for 2048+0x1\nERR: transport")
                    }
                    "x" => anyhow::bail!("ERR: getsha256digest failed for 2049+0x1"),
                    digest => Ok(digest.to_owned()),
                }
            },
            || {
                checked += 1;
                anyhow::ensure!(checked != changed, "device changed");
                Ok(())
            },
        );
        (r.ok(), trace, checked)
    }

    #[test]
    fn matching_end_never_retried() {
        assert_eq!(
            simulate(&["a", "-", "a"], true, 0),
            (Some(false), vec![2047, 2048, 2047], 1)
        );
    }
    #[test]
    fn first_sample_can_settle_after_provision_only() {
        let samples = ["a", "-", "b", "b", "-", "b"];
        assert_eq!(
            simulate(&samples, true, 0),
            (Some(true), vec![2047, 2048, 2047, 2047, 2048, 2047], 2)
        );
        assert_eq!(
            simulate(&samples, false, 0),
            (None, vec![2047, 2048, 2047], 1)
        );
    }
    #[test]
    fn second_mismatch_or_new_value_fails_closed() {
        for samples in [
            ["a", "-", "b", "b", "-", "c"],
            ["a", "-", "b", "c", "-", "c"],
        ] {
            assert_eq!(simulate(&samples, true, 0).0, None);
        }
    }
    #[test]
    fn different_device_stops_before_or_after_recheck() {
        for (at, reads) in [(1, 3), (2, 6)] {
            let (r, trace, _) = simulate(&["a", "-", "b", "b", "-", "b"], true, at);
            assert_eq!((r, trace.len()), (None, reads));
        }
    }
    #[test]
    fn timeout_wrong_boundary_or_success_is_never_retried() {
        for invalid in ["!", "?", "x", "unexpected success"] {
            assert_eq!(simulate(&["a", invalid], true, 0).0, None);
            assert_eq!(simulate(&["a", "-", "b", "b", invalid], true, 0).0, None);
        }
        assert_eq!(simulate(&["a", "-", "!"], true, 0).0, None);
    }

    #[test]
    fn digest_requires_exactly_one_hash_line() {
        let h = "a".repeat(64);
        assert_eq!(parse_digest(&format!("\r\n{h}\r\n")).unwrap(), h);
        assert!(parse_digest(&format!("{h}\n{h}")).is_err());
        assert!(parse_digest(&format!("prefix {h}\n")).is_err());
    }

    #[test]
    fn decodes_only_valid_ufs_geometry() {
        let msg = r#"{"storage_info":{"block_size":4096,"serial_num":"ABC123","memory_type":"ufs","total_blocks":7000064}}"#;
        assert_eq!(
            decode_info(&[msg.into()]).unwrap(),
            ("ABC123".into(), 7000064)
        );
        let bad = r#"{"storage_info":{"block_size":512,"serial_num":"ABC123","total_blocks":4}}"#;
        assert!(decode_info(&[bad.into()]).is_err());
        let empty = r#"{"storage_info":{"block_size":4096,"serial_num":"0x0","total_blocks":4}}"#;
        assert!(decode_info(&[empty.into()]).is_err());
    }

    #[test]
    fn checks_lun_and_configuration_lock_when_present() {
        let good = vec![
            r#"{"storage_info":{"block_size":4096,"serial_num":"ABC","total_blocks":8}}"#.into(),
            "UFS Current LUN Number: = 0x2".into(),
            "UFS bConfigDescrLock: = 0".into(),
        ];
        assert!(check_response(&good, 2).is_ok());
        assert!(check_response(&good, 1).is_err());
        let locked = vec![
            r#"{"storage_info":{"block_size":4096,"serial_num":"ABC","total_blocks":8}}"#.into(),
            "UFS bConfigDescrLock: = 1".into(),
        ];
        assert!(check_response(&locked, 2).is_err());
    }
}
