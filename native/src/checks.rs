use super::*;
use std::io::{Seek, SeekFrom};

#[test]
fn integrated_nv_partition_header_and_payload_are_exact() {
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    let nv = BTreeMap::from([
        ("modemst1".to_owned(), vec![0x11; 4 * 1024 * 1024]),
        ("modemst2".to_owned(), vec![0x22; 4 * 1024 * 1024]),
        ("fsg".to_owned(), vec![0x33; 4 * 1024 * 1024]),
        ("fsc".to_owned(), vec![0x44; 128 * 1024]),
    ]);
    let mac = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
    let image = firmware::nv_image(&nv, &mac).unwrap();
    let payload = &image[4096..4096 + 12_713_984];
    assert_eq!(image.len(), 16 * 1024 * 1024);
    assert_eq!(&image[..8], b"SM6225NV");
    assert_eq!(u32::from_le_bytes(image[8..12].try_into().unwrap()), 1);
    assert_eq!(
        u32::from_le_bytes(image[12..16].try_into().unwrap()),
        12_713_984
    );
    let digest = Sha256::digest(payload);
    assert_eq!(&image[16..48], digest.as_slice());
    assert_eq!(&image[48..54], &mac);
    assert!(image[54..4096].iter().all(|b| *b == 0));
    assert_eq!(&payload[..4 * 1024 * 1024], &nv["modemst1"]);
    assert_eq!(&payload[4 * 1024 * 1024..8 * 1024 * 1024], &nv["modemst2"]);
    assert_eq!(&payload[8 * 1024 * 1024..12 * 1024 * 1024], &nv["fsg"]);
    assert_eq!(&payload[12 * 1024 * 1024..], &nv["fsc"]);
    assert!(image[4096 + payload.len()..].iter().all(|b| *b == 0));
}

#[test]
fn lun3_resize_moves_backup_gpt_and_updates_both_crcs() {
    use std::collections::BTreeMap;
    const B: usize = 4096;
    const OLD: usize = 8192;
    const NEW: usize = 15360;
    fn put32(b: &mut [u8], at: usize, value: u32) {
        b[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn put64(b: &mut [u8], at: usize, value: u64) {
        b[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    fn crc(b: &[u8]) -> u32 {
        let mut h = crc32fast::Hasher::new();
        h.update(b);
        h.finalize()
    }
    fn header(b: &mut [u8], at: usize, current: u64, other: u64, entries: u64, last: u64) {
        b[at..at + 8].copy_from_slice(b"EFI PART");
        put32(b, at + 8, 0x0001_0000);
        put32(b, at + 12, 92);
        put64(b, at + 24, current);
        put64(b, at + 32, other);
        put64(b, at + 40, 6);
        put64(b, at + 48, last);
        put64(b, at + 72, entries);
        put32(b, at + 80, 128);
        put32(b, at + 84, 128);
    }
    let nv = BTreeMap::from([
        ("modemst1".to_owned(), vec![0x11; 4 * 1024 * 1024]),
        ("modemst2".to_owned(), vec![0x22; 4 * 1024 * 1024]),
        ("fsg".to_owned(), vec![0x33; 4 * 1024 * 1024]),
        ("fsc".to_owned(), vec![0x44; 128 * 1024]),
    ]);
    let mac = [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee];
    let mut old = vec![0; OLD * B];
    old[450] = 0xee;
    old[510..512].copy_from_slice(b"\x55\xaa");
    put32(&mut old, 458, (OLD - 1) as u32);
    let mut entries = vec![0; 4 * B];
    entries[0] = 0x7f;
    let entries_crc = crc(&entries);
    header(&mut old, B, 1, (OLD - 1) as u64, 2, (OLD - 6) as u64);
    put32(&mut old, B + 88, entries_crc);
    let primary_crc = crc(&old[B..B + 92]);
    put32(&mut old, B + 16, primary_crc);
    old[2 * B..6 * B].copy_from_slice(&entries);
    let old_backup = (OLD - 5) * B;
    old[old_backup..old_backup + entries.len()].copy_from_slice(&entries);
    let old_header = (OLD - 1) * B;
    header(
        &mut old,
        old_header,
        (OLD - 1) as u64,
        1,
        (OLD - 5) as u64,
        (OLD - 6) as u64,
    );
    put32(&mut old, old_header + 88, entries_crc);
    let backup_crc = crc(&old[old_header..old_header + 92]);
    put32(&mut old, old_header + 16, backup_crc);

    let result = firmware::resize_lun3(old, &nv, &mac).unwrap();
    assert_eq!(result.len(), NEW * B);
    assert_eq!(
        u32::from_le_bytes(result[458..462].try_into().unwrap()),
        (NEW - 1) as u32
    );
    assert_eq!(&result[2 * B..2 * B + 26 * 128], &entries[..26 * 128]);
    let primary = &result[B..B + B];
    let backup_at = (NEW - 1) * B;
    let backup = &result[backup_at..backup_at + B];
    assert_eq!(
        u64::from_le_bytes(primary[32..40].try_into().unwrap()),
        (NEW - 1) as u64
    );
    assert_eq!(
        u64::from_le_bytes(primary[48..56].try_into().unwrap()),
        (NEW - 6) as u64
    );
    assert_eq!(
        u64::from_le_bytes(backup[24..32].try_into().unwrap()),
        (NEW - 1) as u64
    );
    assert_eq!(u64::from_le_bytes(backup[32..40].try_into().unwrap()), 1);
    assert_eq!(
        u64::from_le_bytes(backup[48..56].try_into().unwrap()),
        (NEW - 6) as u64
    );
    assert_eq!(
        u64::from_le_bytes(backup[72..80].try_into().unwrap()),
        (NEW - 5) as u64
    );
    let primary_entries = &result[2 * B..6 * B];
    let backup_entries = &result[(NEW - 5) * B..(NEW - 1) * B];
    assert_eq!(primary_entries, backup_entries);
    assert_eq!(
        u32::from_le_bytes(primary[88..92].try_into().unwrap()),
        crc(primary_entries)
    );
    assert_eq!(
        u32::from_le_bytes(backup[88..92].try_into().unwrap()),
        crc(backup_entries)
    );
    for hdr in [primary, backup] {
        let mut check = hdr[..92].to_vec();
        let expected = u32::from_le_bytes(check[16..20].try_into().unwrap());
        check[16..20].fill(0);
        assert_eq!(crc(&check), expected);
    }
    let entry = &primary_entries[26 * 128..27 * 128];
    assert_eq!(
        entry[..16],
        uuid::Uuid::parse_str("534d3632-3235-4e56-8000-000000000001")
            .unwrap()
            .to_bytes_le()
    );
    assert_eq!(
        entry[16..32],
        uuid::Uuid::parse_str("534d3632-3235-4e56-8000-000000000002")
            .unwrap()
            .to_bytes_le()
    );
    assert_eq!(u64::from_le_bytes(entry[32..40].try_into().unwrap()), 8192);
    assert_eq!(u64::from_le_bytes(entry[40..48].try_into().unwrap()), 12287);
    let name: Vec<u16> = entry[56..128]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|c| *c != 0)
        .collect();
    assert_eq!(String::from_utf16(&name).unwrap(), "sm6225_nv");
    let nv_start = 8192 * B;
    assert_eq!(&result[nv_start..nv_start + 8], b"SM6225NV");
    assert_eq!(&result[nv_start + 48..nv_start + 54], &mac);
}

#[test]
fn full_coverage_and_boot_order() {
    for (sizes, count) in [(&ANDROID[..], 125), (&UBUNTU[..], 124)] {
        let plan = chunks(sizes);
        assert_eq!(plan.len(), count);
        let mut positions = vec![0; sizes.len()];
        for (lun, start, n) in &plan {
            assert_eq!(positions[*lun], *start);
            assert!(*n > 0 && *n <= 65536);
            positions[*lun] += n;
        }
        assert_eq!(positions, sizes);
        assert_eq!(plan.last(), Some(&(1, 902, 1146)));
        assert_eq!(sizes.iter().sum::<u64>() * B, 31977373696);
        let text = xml(sizes);
        let doc = roxmltree::Document::parse(&text).unwrap();
        assert_eq!(
            doc.descendants()
                .filter(|x| x.has_tag_name("program"))
                .count(),
            count
        );
    }
}
#[test]
#[ignore = "Replay read-only LU0 digests against the release image, without opening a device"]
fn replay_lu0_check() -> Result<()> {
    let dir = env_path("SM_CHECK")?.join("BaseRelease");
    let mut image = lock(&dir.join("lun0.img"))?;
    let expected = hashes(std::slice::from_mut(&mut image), &UBUNTU[..1], |_| {})?;
    ensure!(expected.ranges.len() == 119, "LU0 coverage");
    let plan = sparse::scan_lun0(&mut image, UBUNTU[0], 256)?;
    let after = std::env::var_os("SM_FINAL_PROOF").is_some();
    let input = if after {
        "verified-lu0.json"
    } else {
        "actual-lu0.json"
    };
    let digests: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(dir.join(input))?)?;
    let get = |a: u64, n: u64| -> Result<String> {
        digests
            .get(&format!("0/{a}+{n}"))
            .cloned()
            .context("missing recorded digest")
    };
    let diff = compare_all(
        &expected,
        |i, a, n| {
            ensure!(i == 0, "unexpected LUN");
            get(a, n)
        },
        |_, _| {},
    )?;
    if after {
        ensure!(diff.is_empty(), "final verification failed");
    } else if !diff.is_empty() {
        let repairs = repair_ranges(&plan, &diff, &mut image, get)?;
        ensure!(repairs == diff, "repair coverage");
        put(&dir.join("repair-lu0.xml"), xml_plan(&repairs))?;
    }
    eprintln!(
        "LU0 verified {} of 119, initial write {} bytes, corrections {} bytes",
        119 - diff.len(),
        plan.written_sectors * B,
        diff.iter().map(|(_, _, n)| n * B).sum::<u64>()
    );
    Ok(())
}

#[test]
fn omitted_data_repair_requires_unchanged_transmitted_blocks() -> Result<()> {
    let mut bytes = vec![0u8; 32 * B as usize];
    bytes[0] = 4;
    let mut disk = std::io::Cursor::new(bytes.clone());
    let plan = sparse::scan_lun0(&mut disk, 32, 4)?;
    let affected = [(0, 0, 32)];
    let check = |source: &mut std::io::Cursor<Vec<u8>>, observed: &[u8]| {
        repair_ranges(&plan, &affected, source, |a, n| {
            Ok(hex::encode(Sha256::digest(
                &observed[(a * B) as usize..((a + n) * B) as usize],
            )))
        })
    };
    assert!(check(&mut disk, &bytes).is_err());
    bytes[12 * B as usize] = 1;
    assert_eq!(check(&mut disk, &bytes)?, affected);
    bytes[0] = 5;
    assert!(check(&mut disk, &bytes).is_err());
    assert!(repair_ranges(&plan, &[(1, 0, 32)], &mut disk, |_, _| unreachable!()).is_err());
    assert!(
        repair_ranges(&plan, &affected, &mut disk, |_, _| anyhow::bail!(
            "read failed"
        ))
        .is_err()
    );
    Ok(())
}

#[test]
fn require_every_digest() {
    let proof = Proof {
        images: Default::default(),
        ranges: chunks(&ANDROID)
            .into_iter()
            .map(|p| (p, String::from("good")))
            .collect(),
    };
    let mut checked = 0;
    assert_eq!(
        compare(&proof, |_, _, _| Ok("good".into()), |j, _| checked = j).unwrap(),
        None
    );
    assert_eq!(checked, 125);
    assert_eq!(
        compare(
            &proof,
            |i, x, _| Ok(if i == 1 && x == 902 {
                "different"
            } else {
                "good"
            }
            .into()),
            |_, _| {}
        )
        .unwrap(),
        Some((1, 902))
    );
    assert!(compare(&proof, |_, _, _| bail!("timeout"), |_, _| {}).is_err());
}
#[test]
fn passwords_match_linux_bcrypt() -> Result<()> {
    let sample = uuid::Uuid::new_v4().to_string();
    let encoded =
        bcrypt::hash_with_result(sample.as_bytes(), 12)?.format_for_version(bcrypt::Version::TwoB);
    assert!(
        encoded.starts_with("$2b$12$") && encoded.len() == 60 && bcrypt::verify(sample, &encoded)?
    );
    assert!(!bcrypt::verify("wrong", &encoded)?);
    Ok(())
}
fn env_path(name: &str) -> Result<PathBuf> {
    Ok(PathBuf::from(
        std::env::var_os(name).context("offline test input missing")?,
    ))
}
fn assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("assets")
}
#[test]
#[ignore = "offline LU3 and QDL simulation with original read-only stock images"]
fn nv60_rehearsal() -> Result<()> {
    let a = assets();
    let _guard = check_assets(&a)?;
    let stock = env_path("SM_STOCK")?;
    let out = env_path("SM_NV60_TEST")?;
    ensure!(!out.exists(), "new test directory required");
    let nv = firmware::firmware(&stock, &out, &a)?;
    let mut media = lock(&env_path("SM_NV60_MEDIA")?)?;
    let h = bcrypt::hash("offline-test-fixture", 12)?;
    image::materialize(&mut media, &out.join("lun0.img"), &nv, h.as_bytes(), |_| {})?;
    crate::hostname::apply(&out.join("lun0.img"), "sm6225-test")?;
    put(&out.join("program.xml"), xml(&UBUNTU))?;
    let _programmer = copy_verified(&a, &out, "firehose.elf")?;
    let _images = lock_images(&out, &UBUNTU)?;
    transport::rehearsal(&a, &out, &UBUNTU, "program.xml")?;
    Ok(())
}
#[test]
#[ignore = "requires an independent stock backup"]
fn stock_manifest() -> Result<()> {
    let a = assets();
    let _guard = check_assets(&a)?;
    let p = env_path("SM_STOCK")?;
    let s = candidate(&p, &a, |_| {})?;
    ensure!(
        s.proof.images.len() == 6 && s.proof.ranges.len() == 125,
        "incomplete backup"
    );
    Ok(())
}
#[test]
#[ignore = "requires an Android backup and matching Ubuntu job"]
fn reference_rebuild() -> Result<()> {
    let a = assets();
    let _guard = check_assets(&a)?;
    let base = env_path("SM_REFERENCE")?;
    let backup = base.join("Android");
    let work = base.join("Ubuntu");
    let out = base.join("native-check");
    let mut media = lock(
        &a.parent()
            .unwrap()
            .join("SM6225-Installer-0.5.0/system.smp"),
    )?;
    let source = candidate(&backup, &a, |_| {})?;
    ensure!(
        ranges_text(&source.proof) == fs::read_to_string(backup.join("SHA256-RANGES.txt"))?,
        "backup ranges"
    );
    ensure!(
        xml(&UBUNTU) == fs::read_to_string(work.join("program.xml"))?,
        "program XML"
    );
    let password_offset = {
        let mut z = zip::ZipArchive::new(&mut media)?;
        let meta: serde_json::Value = serde_json::from_reader(z.by_name("system.json")?)?;
        meta["password"].as_u64().unwrap()
    };
    let mut h = Zeroizing::new([0u8; 60]);
    let mut old = lock(&work.join("lun0.img"))?;
    old.seek(SeekFrom::Start(password_offset))?;
    old.read_exact(&mut h[..])?;
    fs::create_dir(&out)?;
    let nv = firmware::firmware(&backup, &out, &a)?;
    image::materialize(&mut media, &out.join("lun0.img"), &nv, &h[..], |_| {})?;
    let mut files = lock_images(&out, &UBUNTU)?;
    let generated = hashes(&mut files, &UBUNTU, |_| {})?;
    let expected = fs::read_to_string(work.join("SHA256-RANGES.txt"))?;
    ensure!(
        ranges_text(&generated) == expected,
        "generated Ubuntu ranges differ"
    );
    println!("Android 125, Ubuntu 124, both XML plans match");
    Ok(())
}
#[test]
#[ignore = "offline QDL simulation with verified backups"]
fn dry_plans() -> Result<()> {
    let a = assets();
    let _guard = check_assets(&a)?;
    let base = env_path("SM_REFERENCE")?;
    let stock = env_path("SM_STOCK")?;
    for (dir, sizes, plan) in [
        (stock, &ANDROID[..], "sm6225-android-restore-program.xml"),
        (base.join("Android"), &ANDROID[..], "restore.xml"),
        (base.join("Ubuntu"), &UBUNTU[..], "program.xml"),
    ] {
        let _locks = lock_images(&dir, sizes)?;
        let mut f = lock(&dir.join(plan))?;
        let expected = if plan.starts_with("sm6225") {
            "5494419cdab1054867f16283a3488b3a251d96aafe9b6d78dd7d94ecec784856".into()
        } else {
            hex::encode(Sha256::digest(xml(sizes).as_bytes()))
        };
        ensure!(hash(&mut f)? == expected, "unexpected XML");
        transport::rehearsal(&a, &dir, sizes, plan)?;
    }
    Ok(())
}

#[cfg(feature = "standalone")]
#[test]
#[ignore = "read-only Android backup validation and QDL simulation only"]
fn base_roundtrip() -> Result<()> {
    let home = env_path("SM_CHECK")?;
    let stock = env_path("SM_BACKUP")?.join("Android");
    let tools = home.join("tools");
    let out = home.join("Ubuntu");
    let _pins = check_assets(&tools)?;
    let loader = Programmer::load(
        &tools,
        Some((
            stock.join("firehose.elf"),
            crate::programmer::default_hash().to_owned(),
        )),
    )?;
    let session = Runtime::create(&home, &tools, loader, true)?;
    let check = super::recovery::check_offline(&stock, &tools)?;
    ensure!(check == 125, "Android verification incomplete");
    transport::rehearsal_selected(
        &tools,
        &session.folder,
        &stock,
        &ANDROID,
        "restore.xml",
        &session.loader.digest,
    )?;
    let _program = session.loader.stage(&out)?;
    let _files = lock_images(&out, &UBUNTU)?;
    put(&out.join("program.xml"), xml(&UBUNTU))?;
    transport::rehearsal_selected(
        &tools,
        &session.folder,
        &out,
        &UBUNTU,
        "program.xml",
        &session.loader.digest,
    )?;
    eprintln!("Android 125, Ubuntu Base 124 QDL dry-runs OK");
    Ok(())
}

#[cfg(feature = "standalone")]
#[test]
#[ignore = "Windows release simulation on the new four-LUN files"]
fn base_program_plan() -> Result<()> {
    let home = env_path("SM_CHECK")?;
    let tools = home.join("tools");
    let out = home.join("BaseRelease");
    let _locks = check_assets(&tools)?;
    let p = Programmer::load(
        &assets(),
        Some((
            assets().join("firehose.elf"),
            crate::programmer::default_hash().into(),
        )),
    )?;
    let _guard = p.stage(&out)?;
    let _images = lock_images(&out, &UBUNTU)?;
    put(&out.join("program.xml"), xml(&UBUNTU))?;
    transport::rehearsal_selected(
        &tools,
        &home.join("Programmer"),
        &out,
        &UBUNTU,
        "program.xml",
        &p.digest,
    )?;
    Ok(())
}

#[cfg(feature = "bundled-firehose")]
#[test]
#[ignore = "stage both job types under SM_CHECK without a device"]
fn embedded_sessions() -> Result<()> {
    let root = env_path("SM_CHECK")?;
    let tools = assets();
    let _locks = check_assets(&tools)?;
    for mode in [false, true] {
        let work = root.join(if mode { "install" } else { "restore" });
        fs::create_dir(&work)?;
        let loader = Programmer::load(&work, None)?;
        let session = Runtime::create(&work, &tools, loader, mode)?;
        assert_eq!(session.loader.digest, crate::programmer::default_hash());
        assert_eq!(
            fs::read(session.folder.join("firehose.elf"))?,
            fs::read(tools.join("firehose.elf"))?
        );
        assert!(session.folder.join("ufs6.xml").is_file());
        assert_eq!(session.folder.join("ufs4.xml").is_file(), mode);
    }
    Ok(())
}
