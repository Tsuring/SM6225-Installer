//! Stage the pinned default or an explicitly selected ELF in the protected job directory.
use crate::job::{lock, put};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
pub type Choice = Option<(PathBuf, String)>;

pub fn bundled_available() -> bool {
    if cfg!(feature = "bundled-firehose") {
        return true;
    }
    if cfg!(feature = "standalone") {
        return false;
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("tools/firehose.elf").is_file()))
        .unwrap_or(false)
}
pub fn default_hash() -> &'static str {
    crate::pins::FILES
        .iter()
        .find(|v| v.0 == "firehose.elf")
        .unwrap()
        .1
}
const LIMIT: u64 = 32 << 20;
fn valid_structure(data: &[u8]) -> Result<()> {
    ensure!(
        data.len() >= 64 && data.starts_with(b"\x7fELF\x02\x01\x01"),
        "64비트 리틀 엔디언 ELF를 선택하세요."
    );
    let u16at = |p: usize| u16::from_le_bytes(data[p..p + 2].try_into().unwrap());
    let u32at = |p: usize| u32::from_le_bytes(data[p..p + 4].try_into().unwrap());
    let u64at = |p: usize| u64::from_le_bytes(data[p..p + 8].try_into().unwrap());
    ensure!(
        u16at(16) == 2 && u16at(18) == 183 && u32at(20) == 1 && u16at(52) == 64 && u16at(54) == 56,
        "지원되는 AArch64 실행 형식이 아닙니다."
    );
    let (entry, table, n) = (u64at(24), u64at(32), u16at(56) as u64);
    ensure!(
        (1..=128).contains(&n)
            && table >= 64
            && table
                .checked_add(n * 56)
                .is_some_and(|v| v <= data.len() as u64),
        "ELF 프로그램 헤더 오류"
    );
    let mut executable = false;
    for i in 0..n {
        let p = (table + 56 * i) as usize;
        let (offset, sz, mem) = (u64at(p + 8), u64at(p + 32), u64at(p + 40));
        ensure!(
            offset
                .checked_add(sz)
                .is_some_and(|v| v <= data.len() as u64),
            "ELF 파일 범위를 벗어난 세그먼트"
        );
        if u32at(p) == 1 {
            ensure!(
                sz <= mem
                    && u64at(p + 24).checked_add(mem).is_some()
                    && u64at(p + 16).checked_add(mem).is_some(),
                "ELF 메모리 범위 오류"
            );
            if u32at(p + 4) & 1 != 0
                && sz > 0
                && entry != 0
                && [u64at(p + 16), u64at(p + 24)]
                    .iter()
                    .any(|&v| entry >= v && entry - v < sz)
            {
                executable = true;
            }
        }
    }
    ensure!(executable, "실행 진입점이 없는 ELF입니다.");
    Ok(())
}
fn read(path: &Path) -> Result<Vec<u8>> {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let drive = match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
            _ => 0,
        },
        _ => 0,
    };
    let disk = [drive as u16, 58, 92, 0];
    ensure!(
        path.is_absolute()
            && drive.is_ascii_alphabetic()
            && matches!(unsafe { GetDriveTypeW(disk.as_ptr()) }, 2 | 3)
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("elf") || s.eq_ignore_ascii_case("efi")),
        "로컬 Firehose ELF 파일을 선택하세요."
    );
    let f = lock(path)?;
    let size = f.metadata()?.len();
    ensure!(
        (64..=LIMIT).contains(&size),
        "Firehose 파일 크기 오류 (최대 32 MiB)"
    );
    let mut bytes = Vec::with_capacity(size as usize);
    f.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == size, "Firehose 읽기 오류");
    valid_structure(&bytes)?;
    Ok(bytes)
}
pub fn inspect(path: &Path) -> Result<String> {
    Ok(hex::encode(Sha256::digest(read(path)?)))
}
pub struct Programmer {
    pub digest: String,
    data: Vec<u8>,
}
impl Programmer {
    #[cfg(feature = "bundled-firehose")]
    pub fn embedded() -> Result<Self> {
        let bytes = include_bytes!("../../assets/firehose.elf");
        valid_structure(bytes)?;
        let digest = hex::encode(Sha256::digest(bytes));
        ensure!(digest == default_hash(), "내장 Firehose SHA-256 불일치");
        Ok(Self {
            digest,
            data: bytes.to_vec(),
        })
    }
    pub fn load(_assets: &Path, choice: Choice) -> Result<Self> {
        let (path, expected) = match choice {
            Some(v) => v,
            #[cfg(feature = "bundled-firehose")]
            None => return Self::embedded(),
            #[cfg(all(feature = "standalone", not(feature = "bundled-firehose")))]
            None => anyhow::bail!("외부 Firehose를 선택하세요."),
            #[cfg(not(feature = "standalone"))]
            None => (_assets.join("firehose.elf"), default_hash().to_owned()),
        };
        let data = read(&path)
            .context("Firehose를 읽을 수 없습니다. 호환되는 제조사 ELF를 선택하세요.")?;
        let digest = hex::encode(Sha256::digest(&data));
        ensure!(
            digest == expected,
            "선택 후 Firehose 파일이 바뀌었습니다. 다시 확인하세요."
        );
        Ok(Self { digest, data })
    }
    pub fn stage(&self, folder: &Path) -> Result<File> {
        let dest = folder.join("firehose.elf");
        put(&dest, &self.data)?;
        let mut f = lock(&dest)?;
        ensure!(
            crate::image::hash(&mut f)? == self.digest,
            "Firehose 복사 검증 실패"
        );
        Ok(f)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_source_and_override() {
        let absent = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-loader-directory");
        let default = Programmer::load(&absent, None);
        #[cfg(feature = "bundled-firehose")]
        {
            assert!(bundled_available());
            let loader = default.unwrap();
            assert_eq!(loader.digest, default_hash());
            assert_eq!(
                loader.data,
                include_bytes!("../../assets/firehose.elf").as_slice()
            );
        }
        #[cfg(not(feature = "bundled-firehose"))]
        assert!(default.is_err());
        assert!(Programmer::load(
            &absent,
            Some((absent.join("bad.elf"), default_hash().into()))
        )
        .is_err());
    }
    #[test]
    fn loader_rejects_bad_headers_and_switches() {
        let a = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("assets");
        let path = a.join("firehose.elf");
        let mut bytes = read(&path).unwrap();
        assert_eq!(inspect(&path).unwrap(), default_hash());
        assert!(Programmer::load(&a, Some((path.clone(), "0".repeat(64)))).is_err());
        assert!(Programmer::load(&a, Some((path, default_hash().into()))).is_ok());
        assert!(valid_structure(&bytes[..63]).is_err());
        assert!(valid_structure(&[b'M', b'Z'].repeat(512)).is_err());
        assert!(read(Path::new(r"\\example\share\programmer.elf")).is_err());
        assert!(valid_structure(&bytes[..bytes.len() - 1]).is_err());
        for i in [0, 4, 5, 16, 18, 52, 54] {
            bytes[i] ^= 1;
            assert!(valid_structure(&bytes).is_err());
            bytes[i] ^= 1;
        }
        bytes[32..40].fill(255);
        assert!(valid_structure(&bytes).is_err());
    }
}
