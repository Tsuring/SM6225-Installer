//! Assemble a sparse Ubuntu Base disk locally. No executable from a download is run on the PC.
use crate::{
    fetch,
    image::hash,
    job::{lock, put},
    network::{Network, Ssh},
    online::{self, sha},
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::io::AsRawHandle,
    path::Path,
    thread,
};
use zeroize::{Zeroize, Zeroizing};
const MAP: &[u8] = include_bytes!("../recipes/base-map.json");
const DATA: &[u8] = include_bytes!("../recipes/base-map.dat");
const SIZE: u64 = crate::UBUNTU[0] * 4096;
fn num(v: &Value) -> Result<usize> {
    Ok(usize::try_from(v.as_u64().context("원본 범위 누락")?)?)
}
fn validate(v: &Value) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    let items = v["sources"].as_array().context("원본 목록 오류")?;
    ensure!(
        items.iter().filter(|e| e["kind"] == "board").count() == 1
            && items
                .iter()
                .filter(|e| e["kind"] == "gz"
                    && e["sha256"]
                        == "5a1906794ced63a71a8119c3f211ef5f0bbe0a243001b4bbd41fdf80c5b219fd")
                .count()
                == 1,
        "기본 원본 누락"
    );
    for item in items {
        let name = item["name"].as_str().context("파일명")?;
        ensure!(
            seen.insert(name)
                && !name.contains("..")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-~%".contains(&b)),
            "원본 파일명 오류 {name}"
        );
        ensure!(
            num(&item["raw"])? < 512 << 20 && item["plain"].as_str().is_some_and(|h| h.len() == 64),
            "압축 해제 범위 오류"
        );
        if item["kind"] == "board" {
            continue;
        }
        let url = item["url"].as_str().context("URL")?;
        ensure!(
            url.starts_with("https://cdimage.ubuntu.com/ubuntu-base/")
                || url.starts_with("https://ports.ubuntu.com/ubuntu-ports/")
                || url.starts_with("https://snapshot.ubuntu.com/ubuntu/"),
            "지원되지 않는 원본 주소"
        );
        ensure!(
            num(&item["size"])? <= 300_000_000
                && item["sha256"].as_str().is_some_and(|h| h.len() == 64),
            "다운로드 목록 오류"
        );
    }
    Ok(())
}
pub fn check_runtime() -> Result<()> {
    validate(&serde_json::from_slice(MAP)?)?;
    ensure!(
        Path::new(r"C:\Windows\System32\curl.exe").is_file(),
        "Windows curl 누락"
    );
    Ok(())
}
fn source(dir: &Path, e: &Value) -> Result<()> {
    let file = dir.join(e["name"].as_str().context("name")?);
    let h = e["sha256"].as_str().context("hash")?;
    let size = num(&e["size"])? as u64;
    let url = e["url"].as_str().context("URL")?;
    if file.exists() {
        ensure!(
            hash(&mut lock(&file)?)? == h,
            "다운로드 파일이 변경되었습니다."
        );
        return Ok(());
    }
    if let Some(start) = e["range"].as_u64() {
        let b = fetch::download_range(url, start, size)?;
        ensure!(sha(&b) == h, "커널 구간 무결성 오류");
        put(&file, b)
    } else {
        fetch::download_file(url, h, size, &file, &mut |_, _| {})
    }
}
pub fn prepare(home: &Path, _: &Network, notify: &mut dyn FnMut(&str, f32)) -> Result<Vec<File>> {
    let v: Value = serde_json::from_slice(MAP)?;
    validate(&v)?;
    let dir = home.join("Base");
    if !dir.exists() {
        std::fs::create_dir(&dir)?;
    }
    ensure!(dir.is_dir() && !dir.is_symlink(), "원본 저장 위치 오류");
    let items: Vec<_> = v["sources"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] != "board")
        .collect();
    let total = items
        .iter()
        .map(|e| e["size"].as_u64().unwrap())
        .sum::<u64>();
    let mut done = 0;
    let mut guards = Vec::new();
    for group in items.chunks(8) {
        notify(
            &format!(
                "Ubuntu Base 및 부팅 파일  {:.1} / {:.1} MB",
                done as f64 / 1e6,
                total as f64 / 1e6
            ),
            done as f32 / total as f32,
        );
        thread::scope(|s| -> Result<()> {
            let handles: Vec<_> = group
                .iter()
                .map(|e| {
                    s.spawn(|| {
                        source(&dir, e)
                            .with_context(|| format!("공식 파일을 받지 못했습니다. {}", e["name"]))
                    })
                })
                .collect();
            for h in handles {
                h.join().map_err(|_| anyhow::anyhow!("다운로드 중단"))??;
            }
            Ok(())
        })?;
        for e in group {
            let mut f = lock(&dir.join(e["name"].as_str().unwrap()))?;
            ensure!(hash(&mut f)? == e["sha256"], "원본 파일 검증 실패");
            done += f.metadata()?.len();
            guards.push(f);
        }
    }
    notify("Ubuntu Base 원본 검증 완료", 1.);
    Ok(guards)
}
fn library(dir: &Path, name: &str) -> Result<libloading::Library> {
    let h = crate::pins::FILES
        .iter()
        .find(|p| p.0 == name)
        .context("압축 도구 누락")?
        .1;
    let p = dir.join(name).canonicalize()?;
    let mut f = lock(&p)?;
    ensure!(hash(&mut f)? == h, "압축 도구 변경");
    Ok(unsafe { libloading::Library::new(&p)? })
}
fn unpack(dir: &Path, kind: &str, n: usize, src: &[u8]) -> Result<Vec<u8>> {
    ensure!(n <= 512 << 20, "이미지 크기 오류");
    let mut out = vec![0; n];
    match kind {
        "" => {
            ensure!(src.len() == n, "일반 파일 크기 오류");
            out.copy_from_slice(src);
        }
        "gz" => {
            let mut rd = flate2::read::MultiGzDecoder::new(src);
            rd.read_exact(&mut out)?;
            ensure!(rd.read(&mut [0u8])? == 0, "gzip 크기 초과");
        }
        "zst" => unsafe {
            let lib = library(dir, "libzstd.dll")?;
            type Decode = unsafe extern "C" fn(*mut u8, usize, *const u8, usize) -> usize;
            let f = lib.get::<Decode>(b"ZSTD_decompress\0")?;
            ensure!(
                f(out.as_mut_ptr(), n, src.as_ptr(), src.len()) == n,
                "zstd 압축 오류"
            );
        },
        "xz" => unsafe {
            let lib = library(dir, "liblzma-5.dll")?;
            type Decode = unsafe extern "C" fn(
                *mut u64,
                u32,
                *const std::ffi::c_void,
                *const u8,
                *mut usize,
                usize,
                *mut u8,
                *mut usize,
                usize,
            ) -> i32;
            let f = lib.get::<Decode>(b"lzma_stream_buffer_decode\0")?;
            let mut mem = 256u64 << 20;
            let mut i = 0;
            let mut o = 0;
            ensure!(
                f(
                    &mut mem,
                    0,
                    std::ptr::null(),
                    src.as_ptr(),
                    &mut i,
                    src.len(),
                    out.as_mut_ptr(),
                    &mut o,
                    n
                ) == 0
                    && i == src.len()
                    && o == n,
                "xz 압축 오류"
            );
        },
        _ => bail!("알 수 없는 압축 형식 {kind}"),
    }
    Ok(out)
}
fn settings(
    net: &Network,
    username: &str,
    hostname: &str,
    hashed: &[u8],
    auto_reboot: bool,
) -> Result<Zeroizing<Vec<u8>>> {
    net.validate()?;
    ensure!(
        crate::account::valid(username)
            && crate::hostname::valid(hostname)
            && hashed.len() == 60
            && hashed.starts_with(b"$2b$12$"),
        "계정 설정 오류"
    );
    let mut v = json!({"user":username,"hostname":hostname,"hash":std::str::from_utf8(hashed)?,"ssh":net.ssh.is_some(),"auto_reboot":auto_reboot});
    if let Some(w) = &net.wifi {
        v["ssid"] = json!(w.ssid);
        v["password"] = json!(w.password.as_str());
        v["sae"] = json!(w.sae);
    }
    if let Some(Ssh::PublicKey(text)) = &net.ssh {
        v["key"] = json!(crate::network::public_line(text)?);
    }
    let mut result = Zeroizing::new(serde_json::to_vec(&v)?);
    for key in ["password", "hash"] {
        if let Value::String(ref mut val) = v[key] {
            val.zeroize();
        }
    }
    ensure!(result.len() < 16384, "설정 크기 오류");
    result.resize(16384, b' ');
    Ok(result)
}
pub fn build(
    home: &Path,
    src: &Path,
    output: &Path,
    net: &Network,
    username: &str,
    hostname: &str,
    hashed: &[u8],
    auto_reboot: bool,
    notify: &mut dyn FnMut(&str, f32),
) -> Result<()> {
    use windows_sys::Win32::System::{Ioctl::FSCTL_SET_SPARSE, IO::DeviceIoControl};
    let cfg = settings(net, username, hostname, hashed, auto_reboot)?;
    let doc: Value = serde_json::from_slice(MAP)?;
    validate(&doc)?;
    let spans = doc["spans"].as_array().context("디스크 레이아웃 오류")?;
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(output)?;
    let mut ret = 0;
    ensure!(
        unsafe {
            DeviceIoControl(
                f.as_raw_handle(),
                FSCTL_SET_SPARSE,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut ret,
                std::ptr::null_mut(),
            )
        } != 0,
        "NTFS 희소 파일 오류"
    );
    f.set_len(SIZE)?;
    let mut last = 0;
    for row in spans {
        let (p, n, from, len) = (num(&row[0])?, num(&row[1])?, num(&row[3])?, num(&row[4])?);
        ensure!(
            p >= last && n <= 4194304 && p + n <= SIZE as usize,
            "디스크 범위 오류"
        );
        let raw = online::inflate(DATA.get(from..from + len).context("기본 데이터 누락")?, n)?;
        f.seek(SeekFrom::Start(p as u64))?;
        f.write_all(&raw)?;
        last = p + n;
    }
    let items = doc["sources"].as_array().unwrap();
    let tools = home.join("tools");
    for (i, item) in items.iter().enumerate() {
        let kind = item["kind"].as_str().context("kind")?;
        let raw = if kind == "board" {
            online::board(src)?
        } else {
            let b = std::fs::read(home.join("Base").join(item["name"].as_str().unwrap()))?;
            ensure!(sha(&b) == item["sha256"], "패키지 내용 변경");
            let off = num(&item["offset"])?;
            let n = num(&item["length"])?;
            unpack(
                &tools,
                kind,
                num(&item["raw"])?,
                b.get(off..off + n).context("패키지 범위 오류")?,
            )?
        };
        ensure!(
            sha(&raw) == item["plain"],
            "압축 해제 후 해시 불일치 {}",
            item["name"]
        );
        for c in item["copies"].as_array().context("파일 배치 오류")? {
            let (a, p, n) = (num(&c[0])?, num(&c[1])?, num(&c[2])?);
            ensure!(
                p >= 262400 * 4096 && p + n <= 7787264usize * 4096,
                "파일 범위 오류"
            );
            f.seek(SeekFrom::Start(p as u64))?;
            f.write_all(raw.get(a..a + n).context("원본 범위 오류")?)?;
        }
        if i % 5 == 0 {
            notify(
                "Ubuntu Base 및 초기 네트워크 구성",
                0.10 + 0.65 * (i + 1) as f32 / items.len() as f32,
            );
        }
    }
    f.sync_all()?;
    let mut b = vec![0; 4194304];
    for (i, row) in spans.iter().enumerate() {
        f.seek(SeekFrom::Start(num(&row[0])? as u64))?;
        let slot = &mut b[..num(&row[1])?];
        f.read_exact(slot)?;
        ensure!(
            sha(slot) == row[2],
            "Ubuntu Base 재조립 검증 실패 {}",
            row[0]
        );
        if i % 4 == 0 {
            notify(
                "Base 이미지 구간 검증",
                0.75 + 0.24 * (i + 1) as f32 / spans.len() as f32,
            );
        }
    }
    let seed = num(&doc["seed"])? as u64;
    ensure!(
        seed >= 262400 * 4096 && seed + 16384 <= 7787264 * 4096,
        "설정 위치 오류"
    );
    f.seek(SeekFrom::Start(seed))?;
    f.read_exact(&mut b[..16384])?;
    ensure!(b[..16384].iter().all(|x| *x == b'~'), "설정 템플릿 불일치");
    f.seek(SeekFrom::Start(seed))?;
    f.write_all(&cfg)?;
    f.sync_all()?;
    let mut check = Zeroizing::new(vec![0; 16384]);
    f.seek(SeekFrom::Start(seed))?;
    f.read_exact(&mut check)?;
    ensure!(*check == *cfg, "설정 검증 실패");
    drop(f);
    let t = crate::firmware::table(output, crate::UBUNTU[0])?;
    ensure!(
        t == vec![
            ("ESP".to_string(), 256, 262399),
            ("ubuntu-root".to_string(), 262400, 7787263)
        ],
        "EFI 또는 루트 GPT 불일치"
    );
    notify("부팅 이미지 준비 완료", 1.);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seed_rejects_invalid_account_and_hostname() {
        let h = format!("$2b$12${}", "A".repeat(53));
        let net = Network::default();
        assert!(settings(&net, "root", "sm6225", h.as_bytes(), true).is_err());
        assert!(settings(&net, "ubuntu", "-invalid", h.as_bytes(), true).is_err());
        assert!(settings(&net, "ubuntu", "sm6225", h.as_bytes(), false).is_ok());
    }

    #[test]
    fn seed_and_manifest() -> Result<()> {
        validate(&serde_json::from_slice(MAP)?)?;
        let mut n = Network::default();
        let h = bcrypt::hash_with_result("demo-seed".as_bytes(), 12)?
            .format_for_version(bcrypt::Version::TwoB);
        for mode in 0..4 {
            n.wifi = if mode & 1 != 0 {
                Some(crate::network::Wifi {
                    ssid: "Test 5G".into(),
                    password: Zeroizing::new("sample-test".into()),
                    sae: false,
                })
            } else {
                None
            };
            n.ssh = if mode & 2 != 0 {
                Some(Ssh::Password)
            } else {
                None
            };
            for auto_reboot in [false, true] {
                let b = settings(&n, "testlab", "sm6225", h.as_bytes(), auto_reboot)?;
                let v: Value = serde_json::from_slice(&b)?;
                ensure!(
                    v["user"] == "testlab"
                        && v["hostname"] == "sm6225"
                        && v["ssh"] == (mode & 2 != 0)
                        && v["auto_reboot"] == auto_reboot
                        && v["ssid"].is_string() == (mode & 1 != 0)
                        && b.len() == 16384,
                    "설정 오류"
                );
            }
        }
        Ok(())
    }
    #[test]
    #[ignore = "Build an offline LU0 fixture from a read-only stock directory"]
    fn stock_base_seed() -> Result<()> {
        let home = std::path::PathBuf::from(std::env::var_os("SM_CHECK").context("SM_CHECK")?);
        let stock = std::path::PathBuf::from(std::env::var_os("SM_STOCK").context("SM_STOCK")?);
        let mut log = |_: &str, _: f32| {};
        let net = Network {
            wifi: None,
            ssh: Some(Ssh::Password),
        };
        let _guard = prepare(&home, &net, &mut log)?;
        for (enabled, name) in [(true, "auto.img"), (false, "manual.img")] {
            let passwd = bcrypt::hash_with_result(uuid::Uuid::new_v4().to_string().as_bytes(), 12)?
                .format_for_version(bcrypt::Version::TwoB);
            let file = home.join(name);
            build(
                &home,
                &stock,
                &file,
                &net,
                "testlab",
                "sm6225",
                passwd.as_bytes(),
                enabled,
                &mut log,
            )?;
            let mut f = File::open(&file)?;
            let doc: Value = serde_json::from_slice(MAP)?;
            f.seek(SeekFrom::Start(num(&doc["seed"])? as u64))?;
            let mut cfg = vec![0; 16384];
            f.read_exact(&mut cfg)?;
            let v: Value = serde_json::from_slice(&cfg)?;
            ensure!(
                v["auto_reboot"] == enabled && v["ssh"] == true,
                "boot choice mismatch"
            );
        }
        Ok(())
    }

    #[test]
    #[ignore]
    fn base_disk() -> Result<()> {
        let home = std::path::PathBuf::from(std::env::var_os("SM_CHECK").unwrap());
        let backup =
            std::path::PathBuf::from(std::env::var_os("SM_BACKUP").unwrap()).join("Android");
        let out = home.join("BaseRelease");
        let tools = home.join("tools");
        let nv = crate::firmware::firmware(&backup, &out, &tools)?;
        ensure!(nv.len() == 4, "NV");
        for i in 1..4 {
            let n = format!("lun{i}.img");
            ensure!(
                hash(&mut lock(&out.join(&n))?)?
                    == hash(&mut lock(
                        &backup.parent().unwrap().join("Ubuntu").join(&n)
                    )?)?,
                "firmware reference LU{i}"
            );
        }
        let net = Network {
            wifi: Some(crate::network::Wifi {
                ssid: "Test 5G".into(),
                password: Zeroizing::new("example-test".into()),
                sae: false,
            }),
            ssh: Some(Ssh::Password),
        };
        let h = bcrypt::hash_with_result(uuid::Uuid::new_v4().to_string().as_bytes(), 12)?
            .format_for_version(bcrypt::Version::TwoB);
        let mut log = |_: &str, _: f32| {};
        let _guard = prepare(&home, &net, &mut log)?;
        build(
            &home,
            &backup,
            &out.join("lun0.img"),
            &net,
            "testlab",
            "sm6225",
            h.as_bytes(),
            true,
            &mut log,
        )?;
        Ok(())
    }
}
