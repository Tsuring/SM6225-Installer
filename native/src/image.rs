use crate::{firmware, UBUNTU};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::io::AsRawHandle,
    path::Path,
};

pub const SYSTEM: &str = "082f4edf7fe6c3de21eac99daef3df5b0e412415edca3d2cae90643e43e57018";
pub const B: u64 = 4096;
pub fn hash(f: &mut File) -> Result<String> {
    f.rewind()?;
    let mut h = Sha256::new();
    let mut buf = vec![0; 4 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    f.rewind()?;
    Ok(hex::encode(h.finalize()))
}
fn num(v: &Value) -> Result<u64> {
    v.as_u64().context("이미지 주소 오류")
}
fn edits<'a>(
    meta: &Value,
    hashed: &'a [u8],
) -> Result<BTreeMap<u64, &'a [u8]>> {
    ensure!(
        hashed.len() == 60 && hashed.starts_with(b"$2b$12$"),
        "비밀번호 해시 오류"
    );
    let edits = BTreeMap::from([(num(&meta["password"])?, hashed)]);
    let mut end = 262400 * B;
    for (&p, bytes) in &edits {
        ensure!(
            end <= p && p <= 7787264 * B - bytes.len() as u64,
            "개별 설정 영역 오류"
        );
        end = p + bytes.len() as u64;
    }
    Ok(edits)
}
fn validate_nv(nv: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    ensure!(nv.len() == 4, "NV 목록 오류");
    for (name, len) in [
        ("modemst1", 4194304),
        ("modemst2", 4194304),
        ("fsg", 4194304),
        ("fsc", 131072),
    ] {
        ensure!(nv.get(name).is_some_and(|data| data.len() == len), "NV 크기 오류: {name}");
    }
    Ok(())
}
pub fn materialize(
    media: &mut File,
    output: &Path,
    nv: &BTreeMap<String, Vec<u8>>,
    hashed: &[u8],
    mut progress: impl FnMut(f32),
) -> Result<()> {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::{Ioctl::FSCTL_SET_SPARSE, IO::DeviceIoControl};
    ensure!(hash(media)? == SYSTEM, "system.smp 무결성 오류");
    let mut zip = zip::ZipArchive::new(media)?;
    let info: Value = serde_json::from_reader(zip.by_name("system.json")?)?;
    let size = num(&info["size"])?;
    ensure!(size == UBUNTU[0] * B, "시스템 용량 오류");
    validate_nv(nv)?;
    let patch = edits(&info, hashed)?;
    let password = num(&info["password"])?;
    let mut pending = patch.iter().peekable();
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?;
    let mut returned = 0;
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle(),
            FSCTL_SET_SPARSE,
            null_mut(),
            0,
            null_mut(),
            0,
            &mut returned,
            null_mut(),
        )
    };
    ensure!(ok != 0, "NTFS 희소 파일 설정 실패");
    f.set_len(size)?;
    let mut last = 0;
    let spans = info["spans"].as_array().context("이미지 구간 누락")?;
    let mut raw = Vec::with_capacity(4194304);
    for (i, s) in spans.iter().enumerate() {
        let o = num(&s[0])?;
        let n = num(&s[1])?;
        ensure!(
            last <= o && (1..=4194304).contains(&n) && o <= size - n,
            "이미지 범위 오류"
        );
        raw.clear();
        flate2::read::ZlibDecoder::new(zip.by_name(&o.to_string())?)
            .take(n + 1)
            .read_to_end(&mut raw)?;
        ensure!(
            raw.len() as u64 == n
                && hex::encode(Sha256::digest(&raw)) == s[2].as_str().context("구간 해시 누락")?,
            "이미지 압축 해제 오류"
        );
        while let Some((&addr, &bytes)) = pending.next_if(|(a, _)| **a < o + n) {
            ensure!(
                addr >= o && addr + bytes.len() as u64 <= o + n,
                "개별 설정 주소 오류"
            );
            let k = (addr - o) as usize;
            let dest = &mut raw[k..k + bytes.len()];
            if addr == password {
                ensure!(
                    dest[0] == b'!' && dest[1..].iter().all(|&v| v == b'S'),
                    "암호 위치 오류"
                );
            }
            dest.copy_from_slice(bytes);
        }
        f.seek(SeekFrom::Start(o))?;
        f.write_all(&raw)?;
        last = o + n;
        if i % 8 == 0 {
            progress(i as f32 / spans.len() as f32);
        }
    }
    ensure!(pending.next().is_none(), "개별 설정 누락");
    f.sync_all()?;
    drop(f);
    let mut f = File::open(output)?;
    for (pos, data) in patch {
        f.seek(SeekFrom::Start(pos))?;
        let mut got = vec![0; data.len()];
        f.read_exact(&mut got)?;
        ensure!(got == data, "개별 설정 검증 실패");
    }
    ensure!(
        firmware::table(output, UBUNTU[0])?
            == vec![
                ("ESP".to_string(), 256, 262399),
                ("ubuntu-root".to_string(), 262400, 7787263)
            ],
        "설치 GPT 불일치"
    );
    progress(1.0);
    Ok(())
}
#[cfg(test)]
#[test]
#[ignore = "requires a staged system image and an empty scratch volume"]
fn simulate_base_image() -> Result<()> {
    let folder = std::path::PathBuf::from(std::env::var_os("SM_PREVIEW").unwrap());
    let mut media = File::open(folder.join("system.smp"))?;
    let out = folder.join("test-base.img");
    let mut nv = BTreeMap::new();
    for (i, name) in ["modemst1", "modemst2", "fsg", "fsc"].iter().enumerate() {
        nv.insert(
            name.to_string(),
            vec![i as u8 + 1; if i == 3 { 131072 } else { 4194304 }],
        );
    }
    let hashed = bcrypt::hash_with_result(uuid::Uuid::new_v4().to_string(), 12)?
        .format_for_version(bcrypt::Version::TwoB);
    materialize(&mut media, &out, &nv, hashed.as_bytes(), |_| {})?;
    crate::hostname::apply(&out, "sm6225-test")?;
    Ok(())
}
