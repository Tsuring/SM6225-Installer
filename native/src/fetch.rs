use anyhow::{anyhow, bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
    fs::{self, File, OpenOptions},
    io::{Cursor, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::Duration,
};

const QDL_URL: &str =
    "https://github.com/qualcomm/qdl/releases/download/v2.9.1/qdl-binary-windows-x64-v2.9.1.zip";
const QDL_SHA256: &str = "5fdc8adffe46cc4a9f37dbbe91a8c91d0cc26befb3fe67f9609046a254a471d6";
const MEMORY_LIMIT: u64 = 16 * 1024 * 1024;
const MAX_ATTEMPTS: usize = 3;
#[derive(Debug)]
struct CurlFailure {
    code: i32,
    status: u16,
}

impl fmt::Display for CurlFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "HTTPS transfer failed (curl {}, HTTP {})",
            self.code, self.status
        )
    }
}

impl Error for CurlFailure {}

fn normalized_hash(value: &str) -> Result<String> {
    ensure!(
        value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "SHA-256 형식 오류"
    );
    Ok(value.to_ascii_lowercase())
}

fn hash_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn validate_url(url: &str) -> Result<()> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| anyhow!("HTTPS URL만 허용됩니다."))?;
    let authority = rest
        .split(|c| matches!(c, '/' | '?' | '#'))
        .next()
        .unwrap_or_default();
    ensure!(
        !authority.is_empty()
            && !authority.contains('@')
            && !url.contains('?')
            && !url.contains('#')
            && !url.bytes().any(|b| b.is_ascii_whitespace() || b == 0),
        "인증 정보나 쿼리가 없는 HTTPS URL이 필요합니다."
    );
    Ok(())
}

fn curl_command(url: &str, byte_range: Option<(u64, u64)>) -> Command {
    let mut command = Command::new(r"C:\Windows\System32\curl.exe");
    command
        .arg("--disable")
        .args(["--silent", "--show-error", "--fail", "--location"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--max-redirs", "10", "--connect-timeout", "30"])
        .args(["--speed-limit", "1", "--speed-time", "120"])
        .args(["--proxy", ""])
        .env_remove("CURL_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("HOME")
        .env_remove("CURL_CA_BUNDLE")
        .env_remove("SSL_CERT_FILE")
        .env_remove("SSL_CERT_DIR")
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .env_remove("ALL_PROXY")
        .env_remove("http_proxy")
        .env_remove("https_proxy")
        .env_remove("all_proxy")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some((start, end)) = byte_range {
        command.arg("--range").arg(format!("{start}-{end}"));
    }
    command
        .arg("--output")
        .arg("-")
        .arg("--write-out")
        .arg("%{stderr}HTTP_STATUS:%{http_code}\n")
        .arg("--url")
        .arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

fn status_from_stderr(text: &str) -> u16 {
    text.lines()
        .filter_map(|line| {
            line.split_once("HTTP_STATUS:")
                .map(|(_, value)| value.trim())
        })
        .last()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

fn transient(error: &anyhow::Error) -> bool {
    let Some(failure) = error.downcast_ref::<CurlFailure>() else {
        return false;
    };
    matches!(
        failure.code,
        5 | 6 | 7 | 16 | 18 | 28 | 35 | 52 | 55 | 56 | 92 | 95
    ) || matches!(failure.status, 408 | 429 | 500 | 502 | 503 | 504)
}

fn stream_once(
    url: &str,
    limit: u64,
    expected_size: Option<u64>,
    expected_status: Option<u16>,
    byte_range: Option<(u64, u64)>,
    output: &mut dyn Write,
    progress: &mut dyn FnMut(&str, f32),
) -> Result<u64> {
    let mut child = curl_command(url, byte_range)
        .spawn()
        .context("Windows system curl.exe 실행 실패")?;
    let mut stdout = child.stdout.take().context("curl stdout 누락")?;
    let mut stderr = child.stderr.take().context("curl stderr 누락")?;
    let stderr_thread = thread::spawn(move || {
        let mut data = Vec::new();
        let _ = stderr.read_to_end(&mut data);
        data
    });
    let mut total = 0u64;
    let mut buffer = [0u8; 256 * 1024];
    let mut read_error = None;
    loop {
        match stdout.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                total = match total.checked_add(n as u64) {
                    Some(value) if value <= limit => value,
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = stderr_thread.join();
                        bail!("다운로드 크기 제한을 초과했습니다.");
                    }
                };
                if let Err(error) = output.write_all(&buffer[..n]) {
                    read_error = Some(anyhow!(error));
                    let _ = child.kill();
                    break;
                }
                let denominator = expected_size.unwrap_or(limit).max(1);
                progress(
                    "download",
                    ((total as f64 / denominator as f64) as f32).min(0.999),
                );
            }
            Err(error) => {
                read_error = Some(anyhow!(error));
                let _ = child.kill();
                break;
            }
        }
    }
    drop(stdout);
    let status = child.wait().context("curl 프로세스 대기 실패")?;
    let stderr = stderr_thread
        .join()
        .map_err(|_| anyhow!("curl 오류 출력 수집 실패"))?;
    if let Some(error) = read_error {
        return Err(error);
    }
    let http = status_from_stderr(&String::from_utf8_lossy(&stderr));
    if !status.success()
        || expected_status.map_or(!(200..300).contains(&http), |expected| http != expected)
    {
        return Err(anyhow::Error::new(CurlFailure {
            code: status.code().unwrap_or(-1),
            status: http,
        }));
    }
    if let Some(size) = expected_size {
        ensure!(total == size, "다운로드 크기 불일치");
    }
    Ok(total)
}

pub fn download(
    url: &str,
    expected_sha256: &str,
    limit: u64,
    progress: &mut dyn FnMut(&str, f32),
) -> Result<Vec<u8>> {
    validate_url(url)?;
    let expected = normalized_hash(expected_sha256)?;
    ensure!(
        limit > 0 && limit <= MEMORY_LIMIT,
        "메모리 다운로드 한도 오류"
    );
    let mut final_bytes = None;
    let mut last = None;
    for attempt in 0..MAX_ATTEMPTS {
        let mut bytes = Vec::new();
        match stream_once(url, limit, None, None, None, &mut bytes, progress) {
            Ok(_) => {
                ensure!(hash_bytes(&bytes) == expected, "다운로드 SHA-256 불일치");
                progress("download", 1.0);
                final_bytes = Some(bytes);
                break;
            }
            Err(error) if transient(&error) && attempt + 1 < MAX_ATTEMPTS => {
                last = Some(error);
                progress("download-retry", 0.0);
                thread::sleep(Duration::from_secs((attempt + 1) as u64));
            }
            Err(error) => return Err(error),
        }
    }
    final_bytes.ok_or_else(|| last.unwrap_or_else(|| anyhow!("HTTPS 다운로드 실패")))
}

struct StageFile {
    path: PathBuf,
}

impl Drop for StageFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn new_stage(destination: &Path) -> Result<(File, StageFile)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = destination.parent().context("다운로드 대상 폴더 누락")?;
    let name = destination
        .file_name()
        .context("다운로드 대상 이름 누락")?
        .to_string_lossy();
    for _ in 0..64 {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".{name}.{}.{}.part", std::process::id(), serial));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((file, StageFile { path })),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    bail!("다운로드 staging 경로를 만들 수 없습니다.")
}

pub fn download_file(
    url: &str,
    expected_sha256: &str,
    size: u64,
    path: &Path,
    progress: &mut dyn FnMut(&str, f32),
) -> Result<()> {
    validate_url(url)?;
    let expected = normalized_hash(expected_sha256)?;
    ensure!(size > 0, "다운로드 크기가 0입니다.");
    ensure!(
        path.is_absolute(),
        "다운로드 대상 경로는 절대 경로여야 합니다."
    );
    let parent = path.parent().context("다운로드 대상 폴더 누락")?;
    ensure!(
        parent.is_dir() && !parent.is_symlink(),
        "다운로드 대상 폴더가 없습니다."
    );
    match fs::symlink_metadata(path) {
        Ok(_) => bail!("기존 다운로드 대상을 덮어쓰지 않습니다."),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    let mut last = None;
    for attempt in 0..MAX_ATTEMPTS {
        let (mut file, stage) = new_stage(path)?;
        match stream_once(url, size, Some(size), None, None, &mut file, progress) {
            Ok(received) => {
                ensure!(received == size, "다운로드 크기 불일치");
                file.flush()?;
                file.sync_all()?;
                file.seek(SeekFrom::Start(0))?;
                let mut h = Sha256::new();
                let mut buffer = [0u8; 1024 * 1024];
                loop {
                    let n = file.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    h.update(&buffer[..n]);
                }
                ensure!(
                    hex::encode(h.finalize()) == expected,
                    "다운로드 SHA-256 불일치"
                );
                drop(file);
                fs::hard_link(&stage.path, path)
                    .context("기존 파일을 보존하며 검증 파일을 게시하지 못했습니다.")?;
                progress("download", 1.0);
                drop(stage);
                return Ok(());
            }
            Err(error) if transient(&error) && attempt + 1 < MAX_ATTEMPTS => {
                last = Some(error);
                drop(file);
                drop(stage);
                progress("download-retry", 0.0);
                thread::sleep(Duration::from_secs((attempt + 1) as u64));
            }
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("HTTPS 다운로드 실패")))
}

pub(crate) fn download_range(url: &str, start: u64, length: u64) -> Result<Vec<u8>> {
    validate_url(url)?;
    ensure!((1..=16_777_216).contains(&length), "커널 구간 크기 오류");
    let end = start
        .checked_add(length - 1)
        .context("커널 구간 주소 오류")?;
    let mut last = None;
    for attempt in 0..MAX_ATTEMPTS {
        let mut bytes = Vec::with_capacity(length as usize);
        match stream_once(
            url,
            length,
            Some(length),
            Some(206),
            Some((start, end)),
            &mut bytes,
            &mut |_, _| {},
        ) {
            Ok(_) => return Ok(bytes),
            Err(e) if transient(&e) && attempt + 1 < MAX_ATTEMPTS => {
                last = Some(e);
                thread::sleep(Duration::from_secs((attempt + 1) as u64));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("커널 다운로드 오류")))
}
fn qdl_pins() -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    for (name, digest) in crate::pins::FILES {
        if name == &"qdl.exe" || name.ends_with(".dll") {
            result.insert((*name).to_owned(), normalized_hash(digest)?);
        }
    }
    ensure!(result.len() == 9, "QDL 파일 허용 목록이 9개가 아닙니다.");
    Ok(result)
}

fn extract_qdl(zip_bytes: Vec<u8>) -> Result<BTreeMap<String, Vec<u8>>> {
    const ROOT: &str = "qdl-binary-windows-x64/";
    let pins = qdl_pins()?;
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).context("QDL ZIP 열기 실패")?;
    let mut extracted = BTreeMap::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().to_owned();
        if entry.is_dir() {
            ensure!(name == ROOT, "QDL ZIP 디렉터리 항목 오류");
            continue;
        }
        ensure!(
            name.starts_with(ROOT) && !name.contains('\\'),
            "QDL ZIP 경로가 허용 목록 밖입니다."
        );
        let relative = &name[ROOT.len()..];
        ensure!(
            !relative.is_empty() && !relative.contains('/') && relative != "." && relative != "..",
            "QDL ZIP 중첩 경로 금지"
        );
        let expected = pins
            .get(relative)
            .context("QDL ZIP에 허용되지 않은 파일이 있습니다.")?;
        let declared = entry.size();
        ensure!(declared <= MEMORY_LIMIT, "QDL ZIP 항목 크기 한도 초과");
        total = total
            .checked_add(declared)
            .context("QDL ZIP 크기 overflow")?;
        ensure!(
            total <= 64 * 1024 * 1024,
            "QDL ZIP 압축 해제 크기 한도 초과"
        );
        let mut bytes = Vec::with_capacity(usize::try_from(declared)?);
        entry.read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == declared && hash_bytes(&bytes).as_str() == expected,
            "QDL ZIP 파일 해시 또는 크기 불일치"
        );
        ensure!(
            extracted.insert(relative.to_owned(), bytes).is_none(),
            "QDL ZIP 중복 파일"
        );
    }
    let got: BTreeSet<_> = extracted.keys().cloned().collect();
    let wanted: BTreeSet<_> = pins.keys().cloned().collect();
    ensure!(got == wanted, "QDL ZIP 파일 집합 불일치");
    Ok(extracted)
}

struct CreatedFiles {
    paths: Vec<PathBuf>,
    committed: bool,
}

impl Drop for CreatedFiles {
    fn drop(&mut self) {
        if !self.committed {
            for path in self.paths.iter().rev() {
                let _ = fs::remove_file(path);
            }
        }
    }
}

pub fn qdl(tools: &Path, progress: &mut dyn FnMut(&str, f32)) -> Result<()> {
    ensure!(
        tools.is_absolute() && tools.is_dir() && !tools.is_symlink(),
        "QDL 도구 폴더가 안전하지 않습니다."
    );
    let pins = qdl_pins()?;
    let mut present = 0usize;
    for name in pins.keys() {
        let path = tools.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                ensure!(
                    meta.is_file() && !meta.file_type().is_symlink(),
                    "기존 QDL 도구가 일반 파일이 아닙니다."
                );
                let bytes = fs::read(&path)?;
                ensure!(
                    hash_bytes(&bytes).as_str() == pins[name].as_str(),
                    "기존 QDL 도구 해시 불일치"
                );
                present += 1;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    if present == pins.len() {
        progress("qdl-ready", 1.0);
        return Ok(());
    }
    ensure!(present == 0, "QDL 도구 폴더에 파일 일부만 있습니다.");

    progress("qdl-download", 0.0);
    let zip_bytes = download(QDL_URL, QDL_SHA256, MEMORY_LIMIT, &mut |stage, fraction| {
        progress(stage, fraction)
    })?;
    progress("qdl-verify", 0.0);
    let extracted = extract_qdl(zip_bytes)?;
    let mut created = CreatedFiles {
        paths: Vec::with_capacity(extracted.len()),
        committed: false,
    };
    for (index, (name, bytes)) in extracted.iter().enumerate() {
        let path = tools.join(name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| format!("QDL 파일을 덮어쓰지 않고 만들지 못했습니다: {name}"))?;
        created.paths.push(path);
        file.write_all(bytes)?;
        file.sync_all()?;
        progress("qdl-install", (index + 1) as f32 / extracted.len() as f32);
    }
    created.committed = true;
    progress("qdl-ready", 1.0);
    Ok(())
}
