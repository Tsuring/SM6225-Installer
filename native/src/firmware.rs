use anyhow::{ensure, Context, Result};
use crc32fast::Hasher as Crc32;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::OpenOptions, io::Write, path::Path};

const B: usize = 4096;
const OLD_LU3_BLOCKS: usize = 8192;
const LU3_BLOCKS: usize = 15360;
const NV_START: usize = 8192;
const NV_END: usize = 12287;
const NV_PAYLOAD_LEN: usize = 12_713_984;
const NV: [(&str, u64); 4] = [
    ("modemst1", 4_194_304),
    ("modemst2", 4_194_304),
    ("fsg", 4_194_304),
    ("fsc", 131_072),
];

fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn crc(data: &[u8]) -> u32 {
    let mut h = Crc32::new();
    h.update(data);
    h.finalize()
}
fn read_part(path: &Path, start: u64, end: u64) -> Result<Vec<u8>> {
    ensure!(start <= end, "invalid partition range");
    let mut f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    use std::io::{Read, Seek, SeekFrom};
    let len = (end - start + 1)
        .checked_mul(B as u64)
        .context("partition length overflow")?;
    f.seek(SeekFrom::Start(
        start
            .checked_mul(B as u64)
            .context("partition offset overflow")?,
    ))?;
    let mut out = vec![0; usize::try_from(len)?];
    f.read_exact(&mut out).context("partition read failed")?;
    Ok(out)
}
fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64le(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
fn put_u32(b: &mut [u8], at: usize, value: u32) {
    b[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put_u64(b: &mut [u8], at: usize, value: u64) {
    b[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn refresh_header(header: &mut [u8]) {
    header[16..20].fill(0);
    let checksum = crc(&header[..92]);
    put_u32(header, 16, checksum);
}

pub(crate) fn nv_image(nv: &BTreeMap<String, Vec<u8>>, mac: &[u8; 6]) -> Result<Vec<u8>> {
    let mut payload = Vec::with_capacity(NV_PAYLOAD_LEN);
    for (name, size) in NV {
        let bytes = nv.get(name).with_context(|| format!("missing NV {name}"))?;
        ensure!(bytes.len() as u64 == size, "NV 크기 오류 {name}");
        payload.extend_from_slice(bytes);
    }
    ensure!(payload.len() == NV_PAYLOAD_LEN, "NV 페이로드 길이 오류");
    let mut image = vec![0; (NV_END - NV_START + 1) * B];
    image[..8].copy_from_slice(b"SM6225NV");
    put_u32(&mut image, 8, 1);
    put_u32(&mut image, 12, payload.len() as u32);
    image[16..48].copy_from_slice(&Sha256::digest(&payload));
    image[48..54].copy_from_slice(mac);
    image[B..B + payload.len()].copy_from_slice(&payload);
    Ok(image)
}

pub(crate) fn resize_lun3(mut old: Vec<u8>, nv: &BTreeMap<String, Vec<u8>>, mac: &[u8; 6]) -> Result<Vec<u8>> {
    ensure!(old.len() == OLD_LU3_BLOCKS * B, "기존 LUN3 길이 오류");
    let nv_part = nv_image(nv, mac)?;
    let entries = old[2 * B..6 * B].to_vec();
    ensure!(entries.len() == 4 * B, "LUN3 GPT 배열 길이 오류");
    let e = &entries[26 * 128..27 * 128];
    ensure!(e.iter().all(|v| *v == 0), "LUN3 GPT entry 27 occupied");
    let kind = uuid::Uuid::parse_str("534d3632-3235-4e56-8000-000000000001")?;
    let id = uuid::Uuid::parse_str("534d3632-3235-4e56-8000-000000000002")?;
    let mut entries = entries;
    let e = &mut entries[26 * 128..27 * 128];
    e[..16].copy_from_slice(&kind.to_bytes_le());
    e[16..32].copy_from_slice(&id.to_bytes_le());
    put_u64(e, 32, NV_START as u64);
    put_u64(e, 40, NV_END as u64);
    let name: Vec<u8> = "sm6225_nv".encode_utf16().flat_map(u16::to_le_bytes).collect();
    e[56..56 + name.len()].copy_from_slice(&name);

    let backup = old[(OLD_LU3_BLOCKS - 5) * B..].to_vec();
    old.resize(LU3_BLOCKS * B, 0);
    old[(OLD_LU3_BLOCKS - 5) * B..LU3_BLOCKS * B].fill(0);
    old[(LU3_BLOCKS - 5) * B..].copy_from_slice(&backup);

    ensure!(&old[510..512] == b"\x55\xaa" && old[450] == 0xee, "PMBR 보호 항목 오류");
    put_u32(&mut old, 458, (LU3_BLOCKS - 1) as u32);

    let primary = B;
    ensure!(&old[primary..primary + 8] == b"EFI PART", "주 GPT 서명 오류");
    put_u64(&mut old, primary + 32, (LU3_BLOCKS - 1) as u64);
    put_u64(&mut old, primary + 48, (LU3_BLOCKS - 6) as u64);
    put_u32(&mut old, primary + 88, crc(&entries));
    refresh_header(&mut old[primary..primary + B]);
    old[2 * B..6 * B].copy_from_slice(&entries);

    let backup_entries = (LU3_BLOCKS - 5) * B;
    old[backup_entries..backup_entries + entries.len()].copy_from_slice(&entries);
    let backup_header = (LU3_BLOCKS - 1) * B;
    ensure!(&old[backup_header..backup_header + 8] == b"EFI PART", "백업 GPT 서명 오류");
    put_u64(&mut old, backup_header + 24, (LU3_BLOCKS - 1) as u64);
    put_u64(&mut old, backup_header + 32, 1);
    put_u64(&mut old, backup_header + 48, (LU3_BLOCKS - 6) as u64);
    put_u64(&mut old, backup_header + 72, (LU3_BLOCKS - 5) as u64);
    put_u32(&mut old, backup_header + 88, crc(&entries));
    refresh_header(&mut old[backup_header..backup_header + B]);

    let nv_offset = NV_START * B;
    old[nv_offset..nv_offset + nv_part.len()].copy_from_slice(&nv_part);
    Ok(old)
}

pub fn table(file: &Path, blocks: u64) -> Result<Vec<(String, u64, u64)>> {
    ensure!(
        std::fs::metadata(file)?.len() == blocks * B as u64,
        "용량 불일치 {}",
        file.display()
    );
    let mut baseline: Option<(Vec<u8>, Vec<u8>)> = None;
    let mut final_entries = Vec::new();
    for (at, other) in [(1, blocks - 1), (blocks - 1, 1)] {
        let raw = read_part(file, at, at)?;
        let mut hdr = raw[..92].to_vec();
        ensure!(
            &hdr[..8] == b"EFI PART" && u32le(&hdr, 12) == 92,
            "GPT 서명 오류"
        );
        let want_crc = u32le(&hdr, 16);
        hdr[16..20].fill(0);
        ensure!(crc(&hdr) == want_crc, "GPT 헤더 CRC 오류");
        ensure!(
            [
                u64le(&hdr, 24),
                u64le(&hdr, 32),
                u64le(&hdr, 40),
                u64le(&hdr, 48)
            ] == [at, other, 6, blocks - 6],
            "GPT 크기 오류"
        );
        let start = u64le(&hdr, 72);
        let cnt = u32le(&hdr, 80);
        let sz = u32le(&hdr, 84);
        let want = u32le(&hdr, 88);
        ensure!((1..=128).contains(&cnt) && sz == 128, "GPT 항목 수 오류");
        let n = (cnt as u64 * sz as u64 + B as u64 - 1) / B as u64;
        ensure!(
            if at == 1 {
                start == 2
            } else {
                start >= blocks - 5 && start <= blocks - 1 - n
            },
            "GPT 위치 오류"
        );
        let entries = read_part(file, start, start + n - 1)?[..cnt as usize * sz as usize].to_vec();
        ensure!(crc(&entries) == want, "GPT 배열 CRC 오류");
        if let Some((guid, old)) = &baseline {
            ensure!(guid == &hdr[56..72] && old == &entries, "GPT 미러 불일치");
        } else {
            baseline = Some((hdr[56..72].to_vec(), entries.clone()));
        }
        if at == blocks - 1 {
            final_entries = entries;
        }
    }
    let mut rows: Vec<(String, u64, u64)> = Vec::new();
    for e in final_entries.chunks_exact(128) {
        if e[..16].iter().all(|x| *x == 0) {
            continue;
        }
        let rawname = &e[56..128];
        let mut units = Vec::new();
        for c in rawname.chunks_exact(2) {
            let v = u16::from_le_bytes([c[0], c[1]]);
            if v == 0 {
                break;
            }
            units.push(v);
        }
        let name = String::from_utf16(&units).context("GPT 이름 UTF-16 오류")?;
        let a = u64le(e, 32);
        let b = u64le(e, 40);
        ensure!(
            6 <= a && a <= b && b <= blocks - 6 && rows.iter().all(|(_, x, y)| b < *x || a > *y),
            "GPT 범위 오류"
        );
        rows.push((name, a, b));
    }
    Ok(rows)
}

fn board(assets: &Path) -> Result<serde_json::Value> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(assets.join("board.json"))?)?;
    Ok(v)
}
fn layout_rows(cfg: &serde_json::Value, i: usize) -> Result<Vec<(String, u64, u64)>> {
    cfg["layouts"][i]
        .as_array()
        .context("missing board layouts")?
        .iter()
        .map(|r| {
            Ok((
                r[0].as_str().context("layout name")?.to_owned(),
                r[1].as_u64().context("layout start")?,
                r[2].as_u64().context("layout end")?,
            ))
        })
        .collect()
}
fn partitions_map(
    src: &Path,
    cfg: &serde_json::Value,
) -> Result<BTreeMap<(usize, String), (u64, u64)>> {
    let mut found = BTreeMap::new();
    for (i, size) in crate::ANDROID.iter().enumerate() {
        let p = src.join(format!("lun{i}.img"));
        let rows = table(&p, *size).with_context(|| format!("LU{i}"))?;
        ensure!(rows == layout_rows(cfg, i)?, "지원하지 않는 순정 GPT LU{i}");
        for (name, x, y) in rows {
            if let Some(expected) = cfg["checks"][&name].as_str() {
                ensure!(
                    sha(&read_part(&p, x, y)?) == expected,
                    "순정 부트 버전 불일치 {name}"
                );
            }
            found.insert((i, name), (x, y));
        }
    }
    Ok(found)
}
pub fn partitions(src: &Path, assets: &Path) -> Result<()> {
    let cfg = board(assets)?;
    partitions_map(src, &cfg)?;
    Ok(())
}

pub fn firmware(src: &Path, out: &Path, assets: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let cfg = board(assets)?;
    let parts = partitions_map(src, &cfg)?;
    let mac = crate::wlan::device_mac(src, &parts)?;
    let mut nv = BTreeMap::new();
    for (name, size) in NV {
        let &(x, y) = parts
            .get(&(5, name.to_owned()))
            .with_context(|| format!("missing NV {name}"))?;
        let b = read_part(&src.join("lun5.img"), x, y)?;
        ensure!(b.len() as u64 == size, "NV 크기 오류");
        nv.insert(name.to_owned(), b);
    }
    ensure!(
        ["modemst1", "modemst2"]
            .iter()
            .all(|n| nv[*n].iter().any(|b| *b != 0) && nv[*n].iter().any(|b| *b != 0xff)),
        "모뎀 NV가 비어 있습니다"
    );
    let mut a = std::fs::read(src.join("lun1.img"))?;
    let xbl = std::fs::read(assets.join("xbl.img"))?;
    ensure!(xbl.len() == 896 * B, "xbl 길이 오류");
    a[6 * B..902 * B].copy_from_slice(&xbl);
    let g = std::fs::read(assets.join("soc-gpt.bin"))?;
    ensure!(g.len() == 11 * B, "SoC GPT 길이 오류");
    let mut data = vec![0u8; 8192 * B];
    data[..6 * B].copy_from_slice(&g[..6 * B]);
    let tail = data.len() - 5 * B;
    data[tail..].copy_from_slice(&g[6 * B..]);
    let mut at = 6u64;
    for m in cfg["mapping"].as_array().context("missing mapping")? {
        let name = m[0].as_str().context("mapping name")?;
        let i = m[1].as_u64().context("mapping LUN")? as usize;
        let x = m[2].as_u64().context("mapping start")?;
        let y = m[3].as_u64().context("mapping end")?;
        let dst = m[4].as_u64().context("mapping destination")?;
        ensure!(
            parts.get(&(i, name.to_owned())) == Some(&(x, y)) && dst == at,
            "SoC 맵 불일치"
        );
        let raw = read_part(&src.join(format!("lun{i}.img")), x, y)?;
        if let Some(expected) = m[5].as_str() {
            ensure!(sha(&raw) == expected, "SoC 펌웨어 불일치 {name}");
        }
        at = dst + y - x + 1;
        let off = dst as usize * B;
        data[off..off + raw.len()].copy_from_slice(&raw);
    }
    ensure!(at == 3569, "SoC 범위 오류");
    let template = std::fs::read(assets.join("uefi.img"))?;
    let uefi = crate::wlan::personalize(&template, &mac, assets)?;
    ensure!(uefi.len() == 7_704_576, "UEFI 길이 오류");
    let mut ctl = vec![0u8; B];
    ctl[..8].copy_from_slice(b"SM6225CT");
    ctl[16..20].copy_from_slice(&1u32.to_le_bytes());
    ctl[20..24].copy_from_slice(&(uefi.len() as u32).to_le_bytes());
    ctl[24..28].copy_from_slice(&crc(&uefi).to_le_bytes());
    ctl[28..32].copy_from_slice(&(uefi.len() as u32).to_le_bytes());
    ctl[32..36].copy_from_slice(&crc(&uefi).to_le_bytes());
    let c = crc(&ctl[..4092]);
    ctl[4092..].copy_from_slice(&c.to_le_bytes());
    let mut entries = data[2 * B..6 * B].to_vec();
    for (i, (name, start, end)) in [
        ("uefi_a", 3569u64, 5616u64),
        ("uefi_b", 5617, 7664),
        ("uefi_ctl", 7665, 7920),
    ]
    .iter()
    .enumerate()
    {
        let kind = uuid::Uuid::parse_str(if i == 2 {
            "18977d7b-4c8a-4763-9d6b-2f44410d73d5"
        } else {
            "f7e36d45-39a9-416a-80cd-60ad47ec8ca4"
        })?;
        let id =
            uuid::Uuid::parse_str(&format!("534d3632-3235-4544-4b32-55454649000{:x}", 10 + i))?;
        let e = &mut entries[(23 + i) * 128..(24 + i) * 128];
        e[..16].copy_from_slice(&kind.to_bytes_le());
        e[16..32].copy_from_slice(&id.to_bytes_le());
        e[32..40].copy_from_slice(&(*start).to_le_bytes());
        e[40..48].copy_from_slice(&(*end).to_le_bytes());
        let utf: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        e[56..56 + utf.len()].copy_from_slice(&utf);
        let body = if i == 2 { &ctl[..] } else { &uefi[..] };
        let off = *start as usize * B;
        data[off..off + body.len()].copy_from_slice(body);
    }
    for (lba, arr) in [(1usize, 2usize), (8191, 8187)] {
        let off = arr * B;
        data[off..off + entries.len()].copy_from_slice(&entries);
        let h = lba * B;
        data[h + 88..h + 92].copy_from_slice(&crc(&entries).to_le_bytes());
        data[h + 16..h + 20].fill(0);
        let c = crc(&data[h..h + 92]);
        data[h + 16..h + 20].copy_from_slice(&c.to_le_bytes());
    }
    data = resize_lun3(data, &nv, &mac)?;
    std::fs::create_dir_all(out)?;
    let lun2 = std::fs::read(src.join("lun2.img"))?;
    for (i, buf) in [
        (1usize, a.as_slice()),
        (2, lun2.as_slice()),
        (3, data.as_slice()),
    ] {
        let p = out.join(format!("lun{i}.img"));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .with_context(|| format!("create {}", p.display()))?;
        f.write_all(buf)?;
        let rows = table(&p, crate::UBUNTU[i])?;
        if i == 3 {
            ensure!(
                rows.len() == 27 && rows.last() == Some(&("sm6225_nv".into(), 8192, 12287)),
                "제어 파티션 오류"
            );
            ensure!(read_part(&p, 7665, 7665)? == ctl, "제어 섹터 불일치");
            for start in [3569, 5617] {
                let slot = read_part(&p, start, start + 2047)?;
                let mut expected = uefi.clone();
                expected.resize(2048 * B, 0);
                ensure!(slot == expected, "UEFI 슬롯 불일치");
            }
            let nv_header = read_part(&p, NV_START as u64, NV_START as u64)?;
            ensure!(&nv_header[..8] == b"SM6225NV", "NV partition magic mismatch");
            ensure!(
                u32le(&nv_header, 8) == 1 && u32le(&nv_header, 12) == NV_PAYLOAD_LEN as u32,
                "NV partition header mismatch"
            );
            ensure!(nv_header[48..54] == mac, "NV partition WLAN address mismatch");
            let readback = read_part(&p, NV_START as u64, NV_END as u64)?;
            ensure!(readback == nv_image(&nv, &mac)?, "NV partition readback mismatch");
        }
    }
    Ok(nv)
}
