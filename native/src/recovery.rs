//! Restore only a verified six-LU backup of the same handset. Never execute a
//! programmer, provision profile or command line supplied by backup metadata.
use super::*;
use serde_json::Value;

struct Backup {
    chip: String,
    uid: String,
    source: PathBuf,
    proof: Proof,
    locks: Vec<File>,
}

pub(super) fn local_dir(path: &Path) -> Result<()> {
    let s = path.to_str().context("백업 폴더 문자 오류")?;
    ensure!(
        path.is_absolute()
            && s.as_bytes().get(1) == Some(&b':')
            && s.as_bytes()[0].is_ascii_alphabetic(),
        "로컬 백업 경로가 필요합니다."
    );
    let mut drive = [s.as_bytes()[0] as u16, 58, 92, 0];
    ensure!(
        unsafe { GetDriveTypeW(drive.as_mut_ptr()) } == 3,
        "로컬 고정 디스크의 백업을 지정하세요."
    );
    for d in path.ancestors() {
        let m = fs::symlink_metadata(d)?;
        ensure!(
            m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "직접 연결된 백업 폴더만 허용합니다."
        );
    }
    Ok(())
}
fn record(folder: &Path, name: &str, locks: &mut Vec<File>) -> Result<String> {
    let mut f = lock(&folder.join(name))?;
    ensure!(f.metadata()?.len() <= 65536, "백업 기록 크기 오류 {name}");
    let mut text = String::new();
    f.read_to_string(&mut text)?;
    locks.push(f);
    Ok(text)
}
fn identity(v: &Value) -> Result<(String, String)> {
    ensure!(
        v["backup_verified"] == true
            && v["sector_bytes"] == B
            && v["sectors"] == json!(ANDROID)
            && v["reused"].is_boolean(),
        "검증된 Android 6-LUN 백업이 아닙니다."
    );
    let chip = v["chip"].as_str().unwrap_or_default();
    let uid = v["ufs"].as_str().unwrap_or_default();
    ensure!(
        chip.len() == 8
            && chip.bytes().all(|b| b.is_ascii_hexdigit())
            && chip != "00000000"
            && (1..=128).contains(&uid.len())
            && uid.bytes().all(|b| b.is_ascii_graphic())
            && !matches!(uid.to_ascii_lowercase().as_str(), "none" | "unknown")
            && !uid
                .trim_start_matches("0x")
                .trim_start_matches("0X")
                .trim_matches('0')
                .is_empty(),
        "백업 기기 식별 정보 오류"
    );
    if let Some(h) = v.get("programmer_sha256") {
        ensure!(
            h.as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
            "기록된 Firehose 해시 오류"
        );
    }
    Ok((chip.to_ascii_uppercase(), uid.into()))
}
fn verify_proof(v: &Value, whole: &str, ranges: &str, proof: &Proof) -> Result<()> {
    ensure!(
        proof.images.len() == ANDROID.len()
            && proof.ranges.len() == chunks(&ANDROID).len()
            && v["images"] == json!(proof.images),
        "원본 이미지 6개 해시가 백업 기록과 다릅니다."
    );
    let sums = proof
        .images
        .iter()
        .map(|(name, h)| format!("{h}  {name}\n"))
        .collect::<String>();
    ensure!(whole.replace("\r\n", "\n") == sums, "SHA256SUMS 불일치");
    ensure!(
        ranges.replace("\r\n", "\n") == ranges_text(proof),
        "백업 구간 해시 불일치"
    );
    Ok(())
}
fn verify_backup(input: &Path, assets: &Path, progress: impl FnMut(f32)) -> Result<Backup> {
    local_dir(input)?;
    let folder = if input.join("device.json").is_file() {
        input.to_owned()
    } else {
        input.join("Android")
    };
    local_dir(&folder)
        .context("작업 폴더 또는 검증 기록이 있는 Android 백업 폴더를 선택하세요.")?;
    let mut docs = Vec::new();
    let meta = record(&folder, "device.json", &mut docs)
        .context("기기 식별 정보가 없는 백업은 자동 복원할 수 없습니다.")?;
    let v: Value = serde_json::from_str(&meta)?;
    let (chip, uid) = identity(&v)?;
    let marker = record(&folder, "verified.txt", &mut docs)?;
    ensure!(
        marker.trim() == "Android backup and QDL restore plan verified before conversion.",
        "미완료 백업입니다."
    );
    let whole = record(&folder, "SHA256SUMS", &mut docs)?;
    let ranges = record(&folder, "SHA256-RANGES.txt", &mut docs)?;
    let source = if v["reused"] == true {
        PathBuf::from(v["source"].as_str().context("기존 백업 경로 없음")?)
    } else {
        folder
    };
    local_dir(&source)?;
    let mut locks = lock_images(&source, &ANDROID)?;
    firmware::partitions(&source, assets)?;
    let proof = hashes(&mut locks, &ANDROID, progress)?;
    verify_proof(&v, &whole, &ranges, &proof)?;
    locks.extend(docs);
    Ok(Backup {
        chip,
        uid,
        source,
        proof,
        locks,
    })
}

// Fast path uses the locked, byte-exact generated plan and trusted loader.
// Otherwise stage a private image set to avoid modifying a user's backup.
fn stage(
    backup: &mut Backup,
    session: &Runtime,
    home: &Path,
    mut progress: impl FnMut(f32),
) -> Result<PathBuf> {
    use std::io::{Seek, SeekFrom};
    let plan = xml(&ANDROID);
    let source = &backup.source;
    if source.join("restore.xml").is_file() && source.join("firehose.elf").is_file() {
        let mut cmd = lock(&source.join("restore.xml"))?;
        ensure!(
            hash(&mut cmd)? == hex::encode(Sha256::digest(plan.as_bytes())),
            "백업의 restore.xml이 표준 기록 계획과 다릅니다."
        );
        let mut fh = lock(&source.join("firehose.elf"))?;
        if hash(&mut fh)? == session.loader.digest {
            backup.locks.extend([cmd, fh]);
            progress(1.);
            return Ok(source.clone());
        }
    }
    let dest = home.join("Restore");
    fs::create_dir(&dest)?;
    for (i, n) in ANDROID.iter().enumerate() {
        let f = &mut backup.locks[i];
        f.seek(SeekFrom::Start(0))?;
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest.join(format!("lun{i}.img")))?;
        ensure!(std::io::copy(f, &mut out)? == n * B, "복원 사본 길이 오류");
        out.sync_all()?;
        progress((i + 1) as f32 / 12.);
    }
    let mut copies = lock_images(&dest, &ANDROID)?;
    let check = hashes(&mut copies, &ANDROID, |x| progress(0.5 + 0.5 * x))?;
    ensure!(
        check.images == backup.proof.images && check.ranges == backup.proof.ranges,
        "복원 사본 해시 오류"
    );
    let target = dest.join("restore.xml");
    put(&target, plan.as_bytes())?;
    let mut cmd = lock(&target)?;
    ensure!(
        hash(&mut cmd)? == hex::encode(Sha256::digest(plan.as_bytes())),
        "복원 계획 복사 오류"
    );
    backup.locks.extend(copies);
    backup.locks.extend([cmd, session.loader.stage(&dest)?]);
    Ok(dest)
}

pub fn restore(
    base: PathBuf,
    input: PathBuf,
    programmer: Choice,
    tx: Sender<Event>,
) -> Result<bool> {
    ensure!(
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) } != 0,
        "절전 방지 요청 실패"
    );
    let _awake = Awake;
    let update = |i, msg: &str, p| {
        let _ = tx.send(Event::Progress(i, msg.into(), p));
    };
    update(0, "복원 도구와 백업 확인 중", -1.);
    #[cfg(not(feature = "standalone"))]
    let assets = std::env::current_exe()?
        .parent()
        .context("복구 경로 오류")?
        .join("tools");
    let home = protect(&base, 35)?;
    let _ = tx.send(Event::Folder(home.clone()));
    #[cfg(feature = "standalone")]
    let assets = crate::online::tools(&home, true, &mut |_, p| {
        update(0, "복원용 QDL 다운로드 및 검증", p)
    })?;
    let _tools = check_tools(&assets, true)?;
    let loader = Programmer::load(&assets, programmer)?;
    let log = |text: &str| -> Result<()> {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(home.join("progress.log"))?;
        writeln!(f, "{}  {text}", chrono::Local::now().to_rfc3339())?;
        f.sync_all()?;
        Ok(())
    };
    let session = Runtime::create(&home, &assets, loader, false)?;
    log(&format!(
        "Android 복원 준비 · Firehose SHA-256 {}",
        session.loader.digest
    ))?;
    let mut b = verify_backup(&input, &assets, |p| {
        update(1, "Android 원본 6개 전체 해시 확인 중", p)
    })?;
    log("Android 원본 GPT 및 125구간 확인 완료")?;
    let mut dev = Device::new(&assets, &session.folder, &session.loader.digest)?;
    update(2, "백업과 연결된 기기의 칩 및 UFS 대조 중", -1.);
    let current = dev.start_restore(&b.chip, &b.uid)?;
    log(&format!("기기 일치 · 현재 {}개 LUN", current.len()))?;
    let folder = stage(&mut b, &session, &home, |p| {
        update(3, "복원 이미지와 기록 계획 준비 중", p)
    })?;
    update(3, "Android 복원 모의 실행 중", -1.);
    transport::rehearsal_selected(
        &assets,
        &session.folder,
        &folder,
        &ANDROID,
        "restore.xml",
        &session.loader.digest,
    )?;
    log("복원 모의 실행 완료 · 사용자 승인 대기")?;
    let (request, reply) = std::sync::mpsc::channel();
    tx.send(Event::Confirm(b.chip.clone(), b.source.clone(), request))
        .map_err(|_| anyhow::anyhow!("복원 창을 닫았습니다."))?;
    if reply.recv() != Ok(true) {
        log("복원 취소 · 기기 기록 없음")?;
        return Ok(false);
    }
    dev.check(&current)?;
    ensure!(
        dev.uid == b.uid && dev.serial == b.chip && dev.digest(0, 1, 1)? == dev.anchor,
        "복원 승인 전후 연결 상태가 달라졌습니다."
    );
    update(4, "Android 저장장치 구성 확인 중", -1.);
    log("Android 저장장치 구성 시작")?;
    for lun in dev.provision_android(&current)? {
        log(&format!("LU{lun} 마지막 블록 재확인 완료"))?;
    }
    log("Android 6-LUN 확인 · 기록 시작")?;
    update(5, "Android 전송 중 · 전원과 USB를 유지하세요", 0.);
    dev.program_android(&folder, |p| {
        update(5, "Android 전송 중 · 전원과 USB를 유지하세요", p)
    })?;
    log("Android 기록 검증 시작")?;
    update(6, "복원한 Android 기기 대조 중", 0.);
    if let Some((lun, lba)) = compare(
        &b.proof,
        |i, x, n| dev.digest(i, x, n),
        |i, n| update(6, &format!("복원 검증 {i}/{n}"), i as f32 / n as f32),
    )? {
        bail!("Android 기록 후 LU{lun} LBA {lba} 불일치. 재부팅하지 않습니다.");
    }
    dev.check(&ANDROID)?;
    log("Android 125구간 일치 · 재부팅 요청")?;
    dev.reset()?;
    log("Android 복원 기록 검증 및 9008 해제 완료")?;
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "read-only local backup verification and QDL dry-run"]
    fn offline_roundtrip() -> Result<()> {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("assets");
        let job = PathBuf::from(std::env::var_os("SM_BACKUP").unwrap());
        let home = PathBuf::from(std::env::var_os("SM_REHEARSAL").unwrap());
        let _tools = check_tools(&assets, false)?;
        let loader = Programmer::load(
            &assets,
            Some((
                assets.join("firehose.elf"),
                crate::programmer::default_hash().to_owned(),
            )),
        )?;
        let session = Runtime::create(&home, &assets, loader, true)?;
        let mut b = verify_backup(&job, &assets, |_| {})?;
        assert_eq!(b.proof.ranges.len(), 125);
        assert_eq!(
            hash(&mut lock(&b.source.join("firehose.elf"))?)?,
            session.loader.digest
        );
        assert!(b.source.join("restore.xml").is_file());
        let folder = stage(&mut b, &session, &home, |_| {})?;
        assert_eq!(folder, b.source);
        transport::rehearsal_selected(
            &assets,
            &session.folder,
            &folder,
            &ANDROID,
            "restore.xml",
            &session.loader.digest,
        )?;
        eprintln!("Android hashes and dry run OK");
        let u = job.join("Ubuntu");
        let _locks = lock_images(&u, &UBUNTU)?;
        transport::rehearsal_selected(
            &assets,
            &session.folder,
            &u,
            &UBUNTU,
            "program.xml",
            &session.loader.digest,
        )?;
        eprintln!("Ubuntu dry run OK");
        Ok(())
    }
    #[test]
    fn reject_incomplete_proof_and_wrong_geometry() {
        let mut v = json!({"backup_verified":true,"chip":"AABBCCDD","ufs":"12345678","sector_bytes":4096,"sectors":ANDROID,"reused":false});
        assert!(identity(&v).is_ok());
        for (key, val) in [
            ("backup_verified", json!(false)),
            ("chip", json!("00000000")),
            ("ufs", json!("0x00")),
            ("sectors", json!(UBUNTU)),
            ("sector_bytes", json!(512)),
        ] {
            let mut wrong = v.clone();
            wrong[key] = val;
            assert!(identity(&wrong).is_err());
        }
        let mut proof = Proof {
            images: (0..6)
                .map(|i| (format!("lun{i}.img"), "a".repeat(64)))
                .collect(),
            ranges: chunks(&ANDROID)
                .into_iter()
                .map(|x| (x, "b".repeat(64)))
                .collect(),
        };
        v["images"] = json!(proof.images);
        let sums = proof
            .images
            .iter()
            .map(|(file, h)| format!("{h}  {file}\n"))
            .collect::<String>();
        let ranges = ranges_text(&proof);
        assert!(verify_proof(&v, &sums, &ranges, &proof).is_ok());
        assert!(verify_proof(&v, &sums, "", &proof).is_err());
        assert!(verify_proof(&v, "", &ranges, &proof).is_err());
        proof.images.remove("lun4.img");
        assert!(verify_proof(&v, &sums, &ranges, &proof).is_err());
    }
}

#[cfg(all(test, feature = "standalone"))]
pub(super) fn check_offline(stock: &Path, tools: &Path) -> Result<usize> {
    Ok(verify_backup(stock, tools, |_| {})?.proof.ranges.len())
}
