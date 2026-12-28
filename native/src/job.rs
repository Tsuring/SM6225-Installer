use crate::{
    chunks, firmware,
    image::{self, hash, B},
    pins,
    transport::{self, Device},
    ANDROID, UBUNTU,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::Sender,
    time::Duration,
};
use windows_sys::Win32::{Storage::FileSystem::*, System::Power::*};
use zeroize::Zeroizing;
#[cfg(test)]
#[path = "checks.rs"]
mod checks;
#[path = "recovery.rs"]
mod recovery;
#[path = "sparse.rs"]
mod sparse;
use crate::programmer::{Choice, Programmer};
pub use recovery::restore;

pub enum Event {
    Progress(usize, String, f32),
    TransferBytes(u64),
    Folder(PathBuf),
    Confirm(String, PathBuf, Sender<bool>),
    Finished(std::result::Result<bool, String>),
}
pub(crate) fn lock(p: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(p)
        .with_context(|| format!("파일을 잠글 수 없습니다. {}", p.display()))?;
    let m = f.metadata()?;
    ensure!(
        m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "일반 파일이 필요합니다."
    );
    Ok(f)
}
pub(crate) fn put(p: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    let mut f = OpenOptions::new().write(true).create_new(true).open(p)?;
    f.write_all(data.as_ref())?;
    f.sync_all()?;
    Ok(())
}
fn check_assets(assets: &Path) -> Result<Vec<File>> {
    check_tools(assets, false)
}
fn check_tools(assets: &Path, restore_only: bool) -> Result<Vec<File>> {
    pins::FILES
        .iter()
        .filter(|&&(name, _)| {
            name != "firehose.elf"
                && !(restore_only
                    && matches!(name, "soc-gpt.bin" | "uefi.img" | "xbl.img" | "ufs4.xml"))
        })
        .map(|&(name, expected)| {
            let mut f = lock(&assets.join(name))?;
            ensure!(hash(&mut f)? == expected, "도구 검증 실패 {name}");
            Ok(f)
        })
        .collect()
}
struct Runtime {
    folder: PathBuf,
    loader: Programmer,
    _locks: Vec<File>,
}
impl Runtime {
    fn create(home: &Path, assets: &Path, loader: Programmer, install: bool) -> Result<Self> {
        let folder = home.join("Programmer");
        fs::create_dir(&folder)?;
        let mut guards = vec![
            loader.stage(&folder)?,
            copy_verified(assets, &folder, "ufs6.xml")?,
        ];
        if install {
            guards.push(copy_verified(assets, &folder, "ufs4.xml")?);
        }
        put(
            &folder.join("SHA256SUMS"),
            format!("{}  firehose.elf\n", loader.digest),
        )?;
        Ok(Self {
            folder,
            loader,
            _locks: guards,
        })
    }
}
fn copy_verified(assets: &Path, dir: &Path, name: &str) -> Result<File> {
    let p = dir.join(name);
    put(&p, fs::read(assets.join(name))?)?;
    let mut f = lock(&p)?;
    let expected = pins::FILES
        .iter()
        .find(|v| v.0 == name)
        .context("도구 목록 오류")?
        .1;
    ensure!(hash(&mut f)? == expected, "도구 복사 검증 실패");
    Ok(f)
}
fn xml(sizes: &[u64]) -> String {
    let ranges = chunks(sizes);
    xml_plan(&ranges)
}
fn xml_plan(ranges: &[(usize, u64, u64)]) -> String {
    let mut out = String::from("<?xml version='1.0' encoding='utf-8'?>\n<data>\n");
    for &(i, a, n) in ranges {
        let label = if (i, a) == (1, 6) {
            "xbl_a".to_string()
        } else {
            format!("lu{i}-{a}")
        };
        out += &format!(
            r#"  <program label="{label}" filename="lun{i}.img" SECTOR_SIZE_IN_BYTES="4096" file_sector_offset="{a}" start_sector="{a}" num_partition_sectors="{n}" physical_partition_number="{i}" sparse="false" />
"#
        );
    }
    (out + "</data>").replace('\n', "\r\n")
}
type Ranges = Vec<((usize, u64, u64), String)>;
struct Proof {
    images: std::collections::BTreeMap<String, String>,
    ranges: Ranges,
}
fn lock_images(dir: &Path, sizes: &[u64]) -> Result<Vec<File>> {
    sizes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let file = lock(&dir.join(format!("lun{i}.img")))?;
            ensure!(file.metadata()?.len() == n * B, "LU{i} 이미지 길이 오류");
            Ok(file)
        })
        .collect()
}
fn hashes(files: &mut [File], sizes: &[u64], mut progress: impl FnMut(f32)) -> Result<Proof> {
    let mut images = std::collections::BTreeMap::new();
    let mut ranges = Vec::new();
    let mut buf = vec![0; 4194304];
    let mut list = chunks(sizes);
    // Hash manifests are in LU order. The flash plan writes the boot LU last.
    list.sort_unstable();
    let mut full = Sha256::new();
    for (j, &(i, x, n)) in list.iter().enumerate() {
        let mut partial = Sha256::new();
        let mut left = n * B;
        while left > 0 {
            let k = left.min(buf.len() as u64) as usize;
            files[i].read_exact(&mut buf[..k])?;
            partial.update(&buf[..k]);
            full.update(&buf[..k]);
            left -= k as u64;
        }
        if x + n == sizes[i] {
            images.insert(format!("lun{i}.img"), hex::encode(full.finalize_reset()));
        }
        ranges.push(((i, x, n), hex::encode(partial.finalize())));
        progress((j + 1) as f32 / list.len() as f32);
    }
    ensure!(images.len() == sizes.len(), "이미지 검증 누락");
    Ok(Proof { images, ranges })
}
fn ranges_text(proof: &Proof) -> String {
    proof
        .ranges
        .iter()
        .map(|((i, x, n), h)| format!("{i}/{x}+{n}  {h}\n"))
        .collect()
}

fn protect(base: &Path, gib: u64) -> Result<PathBuf> {
    ensure!(
        base.is_absolute() && base.is_dir(),
        "기존 로컬 폴더를 선택하세요"
    );
    let resolved = base.canonicalize()?;
    let path = resolved
        .to_str()
        .context("경로 인코딩 오류")?
        .strip_prefix(r"\\?\")
        .context("로컬 경로 오류")?;
    ensure!(
        path.as_bytes().get(1) == Some(&b':') && path.as_bytes().get(2) == Some(&b'\\'),
        "로컬 고정 디스크가 필요합니다"
    );
    for key in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(src) = std::env::var_os(key) {
            if let Ok(root) = PathBuf::from(src).canonicalize() {
                ensure!(
                    !resolved
                        .to_string_lossy()
                        .to_lowercase()
                        .starts_with(&root.to_string_lossy().to_lowercase()),
                    "동기화 폴더는 사용할 수 없습니다."
                );
            }
        }
    }
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let dir = wide(&resolved);
    let disk = wide(Path::new(&path[..3]));
    let mut fmt = [0u16; 64];
    let mut free = 0;
    use std::ptr::null_mut;
    unsafe {
        ensure!(
            GetDriveTypeW(disk.as_ptr()) == 3,
            "로컬 고정 디스크가 필요합니다"
        );
        ensure!(
            GetVolumeInformationW(
                disk.as_ptr(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                fmt.as_mut_ptr(),
                64
            ) != 0
                && String::from_utf16_lossy(&fmt).trim_end_matches('\0') == "NTFS",
            "NTFS 디스크가 필요합니다"
        );
        ensure!(
            GetDiskFreeSpaceExW(dir.as_ptr(), &mut free, null_mut(), null_mut()) != 0
                && free >= gib << 30,
            "작업 공간 {gib} GiB 이상이 필요합니다"
        );
    }
    let home = Path::new(path).join(format!(
        "SM6225-{}-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    fs::create_dir(&home)?;
    let system = PathBuf::from(std::env::var_os("SystemRoot").context("Windows 경로 오류")?)
        .join("System32");
    let who = Command::new(system.join("whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .creation_flags(0x08000000)
        .output()?;
    let output = String::from_utf8_lossy(&who.stdout);
    let sid = regex::Regex::new(r"S-1-5-[0-9-]+")?
        .find(&output)
        .context("Windows 사용자 확인 실패")?
        .as_str();
    let acl = Command::new(system.join("icacls.exe"))
        .arg(&home)
        .args([
            "/inheritance:r",
            "/grant:r",
            &format!("*{sid}:(OI)(CI)F"),
            "*S-1-5-18:(OI)(CI)F",
        ])
        .creation_flags(0x08000000)
        .output()?;
    ensure!(
        who.status.success() && acl.status.success(),
        "작업 폴더 보호 실패"
    );
    Ok(home)
}
struct Awake;
impl Drop for Awake {
    fn drop(&mut self) {
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

fn compare(
    want: &Proof,
    mut read: impl FnMut(usize, u64, u64) -> Result<String>,
    mut progress: impl FnMut(usize, usize),
) -> Result<Option<(usize, u64)>> {
    for (j, &((i, x, n), ref h)) in want.ranges.iter().enumerate() {
        if read(i, x, n)? != *h {
            return Ok(Some((i, x)));
        }
        progress(j + 1, want.ranges.len());
    }
    Ok(None)
}

fn compare_all(
    want: &Proof,
    mut read: impl FnMut(usize, u64, u64) -> Result<String>,
    mut progress: impl FnMut(usize, usize),
) -> Result<Vec<(usize, u64, u64)>> {
    let mut mismatches = Vec::new();
    for (j, &((i, x, n), ref h)) in want.ranges.iter().enumerate() {
        if read(i, x, n)? != *h {
            mismatches.push((i, x, n));
        }
        progress(j + 1, want.ranges.len());
    }
    Ok(mismatches)
}

// Check all affected ranges before allowing a single bounded repair pass.
fn repair_ranges(
    plan: &sparse::Plan,
    mismatches: &[(usize, u64, u64)],
    file: &mut (impl Read + Seek),
    mut digest: impl FnMut(u64, u64) -> Result<String>,
) -> Result<Vec<(usize, u64, u64)>> {
    let mut repairs = Vec::new();
    for &(lun, x, n) in mismatches {
        ensure!(
            lun == 0,
            "전송한 LU{lun}의 해시가 다릅니다. 자동 복구를 중단합니다."
        );
        let mut covered = 0;
        let mut changed = false;
        for gap in plan
            .skipped
            .iter()
            .filter(|g| g.proof_start == x && g.proof_count == n)
        {
            covered += gap.count;
            // A mismatch over a completely omitted chunk is already proof of nonzero data.
            if gap.count == n || digest(gap.start, gap.count)? != zero_hash(gap.count * B) {
                changed = true;
            }
        }
        ensure!(
            changed,
            "LU0 LBA{x}에서 생략한 영역의 차이를 확인하지 못했습니다."
        );
        for &(a, m) in &plan.writes {
            if a < x || a + m > x + n {
                continue;
            }
            covered += m;
            ensure!(
                digest(a, m)? == image_range_hash(file, a * B, m * B)?,
                "전송한 LU0 LBA{a} 데이터가 다릅니다. 자동 복구를 중단합니다."
            );
        }
        ensure!(covered == n, "LU0 LBA{x} 검증 범위가 불완전합니다.");
        repairs.push((0, x, n));
    }
    Ok(repairs)
}

fn zero_hash(bytes: u64) -> String {
    let mut h = Sha256::new();
    let zeros = vec![0u8; 1024 * 1024];
    let mut remaining = bytes;
    while remaining > 0 {
        let n = remaining.min(zeros.len() as u64) as usize;
        h.update(&zeros[..n]);
        remaining -= n as u64;
    }
    hex::encode(h.finalize())
}

fn image_range_hash(file: &mut (impl Read + Seek), start: u64, bytes: u64) -> Result<String> {
    let saved = file.stream_position()?;
    let result = (|| {
        file.seek(SeekFrom::Start(start))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 1024 * 1024];
        let mut remaining = bytes;
        while remaining > 0 {
            let count = remaining.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..count])?;
            hasher.update(&buffer[..count]);
            remaining -= count as u64;
        }
        Ok(hex::encode(hasher.finalize()))
    })();
    file.seek(SeekFrom::Start(saved))?;
    result
}

fn read_all(dev: &Device, src: &Path, tx: &Sender<Event>) -> Result<()> {
    let total = ANDROID.iter().sum::<u64>() * B;
    let mut prior = 0;
    for (i, n) in ANDROID.iter().copied().enumerate() {
        let label = format!("Android 백업 중   ·   LU{i}   ({}/6)", i + 1);
        let path = src.join(format!("lun{i}.img"));
        let _ = tx.send(Event::Progress(
            1,
            label.clone(),
            prior as f32 / total as f32,
        ));
        std::thread::scope(|scope| -> Result<()> {
            let h = scope.spawn(|| dev.read(src, i, n));
            let mut done = 0;
            while !h.is_finished() {
                std::thread::sleep(Duration::from_millis(400));
                // Directory entries may cache a zero length until QDL closes its writer.
                if let Ok(m) = File::open(&path)
                    .and_then(|file| file.metadata())
                    .or_else(|_| path.metadata())
                {
                    done = done.max(m.len().min(n * B));
                }
                let _ = tx.send(Event::Progress(
                    1,
                    label.clone(),
                    (prior + done) as f32 / total as f32,
                ));
            }
            h.join()
                .map_err(|_| anyhow::anyhow!("읽기 스레드 오류"))??;
            Ok(())
        })?;
        ensure!(path.metadata()?.len() == n * B, "LU{i} 읽기 길이 오류");
        prior += n * B;
    }
    let _ = tx.send(Event::Progress(1, "Android 전체 백업 완료".into(), 1.0));
    Ok(())
}
struct Source {
    path: PathBuf,
    _locks: Vec<File>,
    proof: Proof,
    xml: String,
}
#[cfg(test)]
fn candidate(folder: &Path, assets: &Path, progress: impl FnMut(f32)) -> Result<Source> {
    candidate_selected(folder, assets, crate::programmer::default_hash(), progress)
}
fn candidate_selected(
    folder: &Path,
    assets: &Path,
    selected: &str,
    mut progress: impl FnMut(f32),
) -> Result<Source> {
    ensure!(
        folder.is_absolute() && folder.is_dir(),
        "기존 백업 폴더 오류"
    );
    let mut locks = lock_images(folder, &ANDROID)?;
    firmware::partitions(folder, assets)?;
    let proof = hashes(&mut locks, &ANDROID, &mut progress)?;
    let (name, prog) = if folder.join("restore.xml").is_file() {
        ("restore.xml", "firehose.elf")
    } else {
        ("sm6225-android-restore-program.xml", "sm6225-firehose.elf")
    };
    let mut plan = lock(&folder.join(name))?;
    if name == "restore.xml" {
        ensure!(
            hash(&mut plan)? == hex::encode(Sha256::digest(xml(&ANDROID).as_bytes())),
            "기존 복원 계획 불일치"
        );
    } else {
        ensure!(
            hash(&mut plan)? == "5494419cdab1054867f16283a3488b3a251d96aafe9b6d78dd7d94ecec784856",
            "기존 순정 복원 계획 불일치"
        );
    }
    let mut fh = lock(&folder.join(prog))?;
    let recorded = hash(&mut fh)?;
    ensure!(
        recorded == crate::programmer::default_hash() || recorded == selected,
        "기존 복원 도구 불일치"
    );
    let mut profile = lock(&folder.join(if name == "restore.xml" {
        "ufs6.xml"
    } else {
        "sm6225-ufs-6lun-profile.xml"
    }))?;
    let expected_profile = if name == "restore.xml" {
        pins::FILES.iter().find(|v| v.0 == "ufs6.xml").unwrap().1
    } else {
        "6525c43075ddcbbb3b1b27ad73ba955e275f9cca6325bf2ee0722b527a84548a"
    };
    ensure!(
        hash(&mut profile)? == expected_profile,
        "6-LUN 복원 프로필 불일치"
    );
    locks.extend([plan, fh, profile]);
    Ok(Source {
        path: folder.to_path_buf(),
        _locks: locks,
        proof,
        xml: name.into(),
    })
}

pub fn install(
    base: PathBuf,
    existing: Option<PathBuf>,
    password: Zeroizing<String>,
    network: crate::network::Network,
    hostname: String,
    username: String,
    auto_reboot: bool,
    programmer: Choice,
    tx: Sender<Event>,
) -> Result<bool> {
    ensure!(
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) } != 0,
        "절전 방지 요청 실패"
    );
    let _awake = Awake;
    #[cfg(not(feature = "standalone"))]
    let _ = auto_reboot;
    network.validate()?;
    ensure!(
        crate::account::valid(&username),
        "사용할 수 없는 계정 이름입니다."
    );
    ensure!(
        crate::hostname::valid(&hostname),
        "호스트명 형식을 확인하세요."
    );
    let update = |i, msg: &str, p| {
        let _ = tx.send(Event::Progress(i, msg.to_owned(), p));
    };
    update(0, "설치 패키지 확인 중", -1.);
    ensure!(
        (10..=72).contains(&password.len()) && password.bytes().all(|b| (32..=126).contains(&b)),
        "비밀번호 형식 오류"
    );
    let hashed = Zeroizing::new(
        bcrypt::hash_with_result(password.as_bytes(), 12)?
            .format_for_version(bcrypt::Version::TwoB),
    );
    drop(password);
    #[cfg(not(feature = "standalone"))]
    let root = std::env::current_exe()?
        .parent()
        .context("설치 경로 오류")?
        .to_owned();
    #[cfg(not(feature = "standalone"))]
    let assets = root.join("tools");
    #[cfg(not(feature = "standalone"))]
    let _assets = check_assets(&assets)?;
    #[cfg(not(feature = "standalone"))]
    let loader = Programmer::load(&assets, programmer)?;
    #[cfg(not(feature = "standalone"))]
    let layer = if network.profile().is_some() {
        Some(crate::network::open(lock(&assets.join("network.smp"))?)?)
    } else {
        None
    };
    #[cfg(not(feature = "standalone"))]
    let mut media = lock(&root.join("system.smp"))?;
    #[cfg(not(feature = "standalone"))]
    ensure!(hash(&mut media)? == image::SYSTEM, "system.smp 해시 불일치");
    let home = protect(&base, 70)?;
    let _ = tx.send(Event::Folder(home.clone()));
    #[cfg(feature = "standalone")]
    let (assets, loader, _locks) = {
        let loader = Programmer::load(&home, programmer)?;
        let mut pins =
            crate::os_build::prepare(&home, &network, &mut |s, p| update(0, s, 0.90 * p))?;
        let tools = crate::online::tools(&home, false, &mut |_, p| {
            update(0, "공식 QDL 다운로드 및 검증", 0.90 + 0.03 * p)
        })?;
        pins.extend(check_tools(&tools, true)?);
        crate::online::drivers(&home, &mut |s, p| update(0, s, 0.93 + 0.07 * p))?;
        (tools, loader, pins)
    };
    let session = Runtime::create(&home, &assets, loader, true)?;
    let mut dev = Device::new(&assets, &session.folder, &session.loader.digest)?;
    let log = |s: &str| -> Result<()> {
        let mut f = OpenOptions::new()
            .append(true)
            .create(true)
            .open(home.join("progress.log"))?;
        writeln!(f, "{}  {s}", chrono::Local::now().to_rfc3339())?;
        f.sync_all()?;
        Ok(())
    };
    let work = home.join("Ubuntu");
    fs::create_dir(&work)?;
    log(&format!("Firehose SHA-256 {}", session.loader.digest))?;
    update(0, "9008 기기 및 Android 6개 LUN 확인 중", -1.);
    dev.start()?;
    log(&format!("6-LUN 확인 {}", dev.serial))?;
    let mut chosen = None;
    if let Some(folder) = existing {
        update(0, "기존 백업의 GPT와 파일을 검사합니다", 0.);
        match candidate_selected(&folder, &assets, &session.loader.digest, |p| {
            update(0, "기존 이미지 6개 해시 계산 중", p * 0.25)
        }) {
            Ok(old) => {
                let mismatch = compare(
                    &old.proof,
                    |i, x, n| dev.digest(i, x, n),
                    |j, total| {
                        update(
                            0,
                            &format!("기존 백업과 기기 대조   {j}/{total}"),
                            0.25 + 0.75 * j as f32 / total as f32,
                        )
                    },
                )?;
                if let Some((i, x)) = mismatch {
                    log(&format!("기존 백업과 기기 불일치 LU{i} LBA{x} · 새 백업"))?;
                } else {
                    log(&format!(
                        "기존 백업 전체 일치 · 재사용 {}",
                        folder.display()
                    ))?;
                    chosen = Some(old);
                }
            }
            Err(e) => {
                log(&format!("기존 백업 사용 불가 · 새 백업 · {e:#}"))?;
            }
        }
        if chosen.is_none() {
            update(0, "기존 백업이 다르거나 불완전하여 새 백업을 만듭니다", 1.);
            std::thread::sleep(Duration::from_millis(1800));
        }
    }
    let reused = chosen.is_some();
    let src = if let Some(s) = chosen {
        s
    } else {
        let path = home.join("Android");
        fs::create_dir(&path)?;
        let fh = session.loader.stage(&path)?;
        read_all(&dev, &path, &tx)?;
        log("Android 6개 LUN 읽기 완료")?;
        let mut locks = lock_images(&path, &ANDROID)?;
        firmware::partitions(&path, &assets)?;
        let proof = hashes(&mut locks, &ANDROID, |p| {
            update(2, "백업 이미지 해시 계산 중", p * 0.23)
        })?;
        let mismatch = compare(
            &proof,
            |i, x, n| dev.digest(i, x, n),
            |j, n| {
                update(
                    2,
                    &format!("새 백업과 기기 대조   {j}/{n}"),
                    0.23 + 0.72 * j as f32 / n as f32,
                )
            },
        )?;
        if let Some((i, x)) = mismatch {
            bail!("새 백업이 기기와 다릅니다. LU{i} LBA{x}")
        }
        let plan = path.join("restore.xml");
        put(&plan, xml(&ANDROID))?;
        locks.extend([fh, copy_verified(&assets, &path, "ufs6.xml")?, lock(&plan)?]);
        Source {
            path,
            _locks: locks,
            proof,
            xml: "restore.xml".to_string(),
        }
    };
    let proof_dir = if reused { &home } else { &src.path };
    // A reused backup must stay reachable by the same recovery path after conversion.
    let proof_source = if reused {
        let resolved = src.path.canonicalize()?;
        let path = PathBuf::from(
            resolved
                .to_str()
                .and_then(|s| s.strip_prefix(r"\\?\"))
                .context("백업 원본 경로 오류")?,
        );
        recovery::local_dir(&path)?;
        path
    } else {
        src.path.clone()
    };
    update(
        2,
        if reused {
            "기존 백업 전체 일치 · 다시 읽지 않고 복원 계획 검사 중"
        } else {
            "Android 복원 계획 검사 중"
        },
        0.96,
    );
    transport::rehearsal_selected(
        &assets,
        &session.folder,
        &src.path,
        &ANDROID,
        &src.xml,
        &session.loader.digest,
    )?;
    put(
        &proof_dir.join("SHA256-RANGES.txt"),
        ranges_text(&src.proof),
    )?;
    put(
        &proof_dir.join("SHA256SUMS"),
        src.proof
            .images
            .iter()
            .map(|(name, h)| format!("{h}  {name}\n"))
            .collect::<String>(),
    )?;
    put(
        &proof_dir.join("device.json"),
        serde_json::to_vec_pretty(
            &json!({"chip":dev.serial,"ufs":dev.uid,"sectors":ANDROID,"sector_bytes":B,"images":src.proof.images,"backup_verified":true,"reused":reused,"source":proof_source,"programmer_sha256":session.loader.digest}),
        )?,
    )?;
    put(
        &proof_dir.join("verified.txt"),
        "Android backup and QDL restore plan verified before conversion.\n",
    )?;
    log("Android 백업 대조 및 복원 모의 실행 완료")?;
    update(3, "출고 Wi-Fi 주소와 기기별 펌웨어 구성 중", 0.);
    #[cfg(feature = "standalone")]
    let _built = crate::online::complete(&home, &src.path, &assets)?;
    #[cfg(feature = "standalone")]
    let _verified = check_assets(&assets)?;
    let nv = firmware::firmware(&src.path, &work, &assets)?;
    #[cfg(feature = "standalone")]
    {
        ensure!(nv.len() == 4, "NV 구성 오류");
        crate::os_build::build(
            &home,
            &src.path,
            &work.join("lun0.img"),
            &network,
            &username,
            &hostname,
            hashed.as_bytes(),
            auto_reboot,
            &mut |s, p| update(3, s, 0.55 * p),
        )?;
        log("Ubuntu Base와 첫 부팅용 설정 생성 완료")?;
        log(if auto_reboot {
            "보드 설치와 검증 성공 후 60초 뒤 한 번 자동 재부팅"
        } else {
            "보드 설치 완료 후 수동 재부팅"
        })?;
    }
    #[cfg(not(feature = "standalone"))]
    {
        image::materialize(
            &mut media,
            &work.join("lun0.img"),
            &nv,
            hashed.as_bytes(),
            |p| update(3, "Ubuntu Server Minimal 구성 중", 0.55 * p),
        )?;
        if let Some(layer) = layer {
            update(3, "네트워크 및 원격 로그인 설정 중", 0.55);
            network.apply(layer, &work.join("lun0.img"), hashed.as_bytes(), &username)?;
            log("선택한 네트워크 구성 적용 및 검증 완료")?;
        }
        update(3, "사용자 계정 적용 및 확인 중", 0.53);
        crate::account::apply(
            &work.join("lun0.img"),
            network.profile(),
            &username,
            hashed.as_bytes(),
        )?;
        log("로그인 계정 및 홈 디렉터리 확인 완료")?;
        drop(network);
        update(3, "호스트명 적용 및 확인 중", 0.55);
        crate::hostname::apply(&work.join("lun0.img"), &hostname)?;
    }
    drop(hashed);
    let mut locked = lock_images(&work, &UBUNTU)?;
    let expected = hashes(&mut locked, &UBUNTU, |p| {
        update(3, "설치 이미지 검증 중", 0.55 + 0.35 * p)
    })?;
    let sparse_plan = sparse::scan_lun0(&mut locked[0], UBUNTU[0], 256)?;
    let mut programs = sparse_plan
        .writes
        .iter()
        .map(|(start, count)| (0usize, *start, *count))
        .collect::<Vec<_>>();
    programs.extend(chunks(&UBUNTU).into_iter().filter(|(lun, _, _)| *lun != 0));
    let selected_bytes = programs.iter().map(|(_, _, count)| count * B).sum::<u64>();
    ensure!(
        !programs.is_empty() && selected_bytes > 0,
        "Ubuntu 기록 계획이 비어 있습니다."
    );
    let full_plan = work.join("program-full.xml");
    let plan = work.join("program.xml");
    put(&full_plan, xml(&UBUNTU))?;
    put(&plan, xml_plan(&programs))?;
    locked.extend([
        session.loader.stage(&work)?,
        lock(&full_plan)?,
        lock(&plan)?,
    ]);
    put(&work.join("SHA256-RANGES.txt"), ranges_text(&expected))?;
    update(3, "Ubuntu 기록 계획 검사 중", 0.96);
    transport::rehearsal_selected(
        &assets,
        &session.folder,
        &work,
        &UBUNTU,
        "program-full.xml",
        &session.loader.digest,
    )?;
    transport::rehearsal_selected_plan(
        &assets,
        &session.folder,
        &work,
        &UBUNTU,
        "program.xml",
        programs.len(),
        &session.loader.digest,
    )?;
    let skipped_sectors = sparse_plan
        .skipped
        .iter()
        .map(|range| range.count)
        .sum::<u64>();
    log(&format!(
        "Ubuntu 전체 및 선택 구간 모의 실행 완료 · {}개 구간, {:.2} GiB 전송, {:.2} GiB 생략",
        programs.len(),
        selected_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
        (skipped_sectors * B) as f64 / (1024.0 * 1024.0 * 1024.0),
    ))?;
    update(3, "백업 및 설치 준비 완료 · 승인 대기", 1.);
    let (reply, rx) = std::sync::mpsc::channel();
    tx.send(Event::Confirm(dev.serial.clone(), src.path.clone(), reply))
        .map_err(|_| anyhow::anyhow!("승인 창이 닫혔습니다."))?;
    if rx.recv() != Ok(true) {
        log("사용자 취소 · 변경 없음")?;
        return Ok(false);
    }
    dev.check(&ANDROID)?;
    ensure!(
        dev.digest(0, 1, 1)? == dev.anchor,
        "원본 GPT가 바뀌었습니다."
    );
    log("전환 시작")?;
    update(4, "UFS를 4개 LUN으로 전환 중", -1.);
    let rechecked = dev
        .provision()
        .context("전환 상태를 확인하세요. 전원을 유지하세요.")?;
    for lun in rechecked {
        log(&format!(
            "LU{lun} 첫 읽기 불일치 · 동일 UFS에서 경계 재검사 및 연속 3회 일치"
        ))?;
    }
    log("기록 시작")?;
    let writing = |fraction| update(5, "Ubuntu 전송 중 · 전원과 USB를 유지하세요", fraction);
    let _ = tx.send(Event::TransferBytes(selected_bytes));
    writing(0.0);
    dev.program_sparse(&work, programs.len(), selected_bytes, writing)?;
    log("기록 검증 시작")?;
    update(6, "기기 해시 검증 중", 0.);
    dev.check(&UBUNTU)?;
    let mismatches = compare_all(
        &expected,
        |i, x, n| dev.digest(i, x, n),
        |j, n| {
            update(
                6,
                &format!("기록 후 기기 대조   {j}/{n}"),
                j as f32 / n as f32,
            )
        },
    )?;
    if !mismatches.is_empty() {
        dev.check(&UBUNTU)?;
        let repairs = repair_ranges(&sparse_plan, &mismatches, &mut locked[0], |start, count| {
            dev.digest(0, start, count)
        })?;
        let repair_path = work.join("repair-lu0.xml");
        put(&repair_path, xml_plan(&repairs))?;
        let _repair_lock = lock(&repair_path)?;
        let sectors = repairs.iter().map(|&(_, _, n)| n).sum::<u64>();
        log(&format!(
            "생략한 영역에 데이터가 남은 {}개 구간을 복구합니다. 추가 전송 {}바이트",
            repairs.len(),
            sectors * B
        ))?;
        dev.repair_skipped_chunks(&work, repairs.len(), sectors, |fraction| {
            update(6, "생략 영역이 포함된 구간 복구 중", fraction)
        })?;
        dev.check(&UBUNTU)?;
        update(6, "복구 후 전체 124개 SHA-256 재검증", 0.);
        let remaining = compare_all(
            &expected,
            |i, x, n| dev.digest(i, x, n),
            |j, n| {
                update(
                    6,
                    &format!("복구 후 전체 기기 대조   {j}/{n}"),
                    j as f32 / n as f32,
                )
            },
        )?;
        ensure!(
            remaining.is_empty(),
            "복구 후 전체 SHA-256 불일치 LU{} LBA{}",
            remaining[0].0,
            remaining[0].1
        );
    }
    dev.check(&UBUNTU)?;
    update(6, "검증 완료 · 재부팅 요청 중", 1.);
    log("모든 구간 일치 · 재부팅 요청")?;
    dev.reset()?;
    log("9008 연결 해제 확인")?;
    Ok(true)
}

pub fn entry() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        return crate::gui::run();
    }
    let result = (|| -> Result<()> {
        if args.len() == 1 && args[0] == "--list-ports" {
            let found = transport::targets()?;
            for item in &found {
                println!("{}", item.split_whitespace().next().unwrap_or_default());
            }
            println!("9008 count={}", found.len());
            return Ok(());
        }
        #[cfg(feature = "standalone")]
        {
            if args.len() == 2 && args[0] == "--notices" {
                return put(
                    Path::new(&args[1]),
                    include_bytes!("../recipes/notices.zip"),
                );
            }
            if args.len() == 1 && (args[0] == "--check-package" || args[0] == "--check-recovery") {
                ensure!(
                    Path::new(r"C:\Windows\System32\curl.exe").is_file(),
                    "Windows curl 누락"
                );
                #[cfg(feature = "bundled-firehose")]
                Programmer::embedded()?;
                if args[0] == "--check-package" {
                    crate::os_build::check_runtime()?;
                }
                return Ok(());
            }
        }
        if args.len() == 1 && args[0] == "--check-recovery" {
            let tools = std::env::current_exe()?
                .parent()
                .context("복구 경로 오류")?
                .join("tools");
            let _locks = check_tools(&tools, true)?;
            return Ok(());
        }
        ensure!(
            args.len() == 1 && args[0] == "--check-package",
            "지원하지 않는 옵션"
        );
        let root = std::env::current_exe()?
            .parent()
            .context("설치 경로 오류")?
            .to_owned();
        let _tools = check_assets(&root.join("tools"))?;
        if root.join("tools/firehose.elf").exists() {
            Programmer::load(&root.join("tools"), None)?;
        }
        let _layer = crate::network::open(lock(&root.join("tools/network.smp"))?)?;
        ensure!(
            hash(&mut lock(&root.join("system.smp"))?)? == image::SYSTEM,
            "system.smp 검증 실패"
        );
        Ok(())
    })();
    match result {
        Ok(()) => println!("OK"),
        Err(e) => {
            eprintln!("{e:#}");
            std::process::exit(1)
        }
    }
    Ok(())
}
