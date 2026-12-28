use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
};
#[path = "hostmap.rs"]
mod map;
#[cfg(feature = "share")]
pub const DEFAULT: &str = "sm6225";
#[cfg(not(feature = "share"))]
pub const DEFAULT: &str = include_str!("../default-hostname.txt");
pub use map::{DATA, DATA2, TABLE, TABLE2};
pub fn valid(host: &str) -> bool {
    (1..=63).contains(&host.len())
        && !host.starts_with('-')
        && !host.ends_with('-')
        && host
            .bytes()
            .all(|v| v.is_ascii_lowercase() || v.is_ascii_digit() || v == b'-')
}
fn text(host: &str) -> [String; 2] {
    [
        format!("{host}\n"),
        format!("127.0.0.1 localhost\n127.0.1.1 {host}\n::1 localhost ip6-localhost\n"),
    ]
}
// Only the pinned ext4 inode pair can be edited. The size-dependent checksums
// are generated offline with debugfs for each allowed length.
pub fn apply(path: &Path, host: &str) -> Result<()> {
    ensure!(
        valid(host),
        "호스트명은 소문자, 숫자, 중간 하이픈으로 1~63자까지 입력하세요."
    );
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(path)?;
    ensure!(
        f.metadata()?.len() == crate::UBUNTU[0] * 4096,
        "대상 이미지 크기 오류"
    );
    let mut pair = [0u8; 512];
    for (offset, buf) in [TABLE, TABLE2].into_iter().zip(pair.chunks_exact_mut(256)) {
        f.seek(SeekFrom::Start(offset))?;
        f.read_exact(buf)?;
    }
    ensure!(
        hex::encode(Sha256::digest(pair)) == map::INODES,
        "호스트 설정 파일의 위치 또는 메타데이터가 다릅니다."
    );
    let mut pages = [0u8; 8192];
    for (offset, buf) in [DATA, DATA2].into_iter().zip(pages.chunks_exact_mut(4096)) {
        f.seek(SeekFrom::Start(offset))?;
        f.read_exact(buf)?;
    }
    let old = text("sm6225");
    for (i, line) in text(host).iter().enumerate() {
        let page = &mut pages[i * 4096..(i + 1) * 4096];
        let inode = &mut pair[i * 256..(i + 1) * 256];
        ensure!(
            page.starts_with(old[i].as_bytes()) && page[old[i].len()..].iter().all(|&v| v == 0),
            "호스트 설정 원본 불일치"
        );
        page.fill(0);
        page[..line.len()].copy_from_slice(line.as_bytes());
        let crc = map::SIZES[host.len() - 1][i].to_le_bytes();
        inode[4..8].copy_from_slice(&(line.len() as u32).to_le_bytes());
        inode[124..126].copy_from_slice(&crc[..2]);
        inode[130..132].copy_from_slice(&crc[2..]);
    }
    for (pos, data) in [
        (DATA, &pages[..4096]),
        (DATA2, &pages[4096..]),
        (TABLE, &pair[..256]),
        (TABLE2, &pair[256..]),
    ] {
        f.seek(SeekFrom::Start(pos))?;
        f.write_all(data)?;
        f.seek(SeekFrom::Start(pos))?;
        let mut bytes = vec![0; data.len()];
        f.read_exact(&mut bytes)?;
        ensure!(bytes == data, "호스트 설정 대조 실패");
    }
    f.sync_all()?;
    Ok(())
}
#[test]
fn validate_host() {
    assert!(valid(DEFAULT.trim()));
    assert!(valid(&"a".repeat(63)));
    for s in [
        "",
        "a_b",
        "a..",
        "-abc",
        "a-",
        "a\nb",
        "A",
        "한글",
        &"b".repeat(64),
    ] {
        assert!(!valid(s));
    }
}
