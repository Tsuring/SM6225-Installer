//! Personalize only the pinned image. The numeric user and group IDs stay 1000.
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
};
use zeroize::Zeroizing;

type Entry = (&'static str, u32, u64, u64, &'static str);
include!("accountmap.rs");

pub fn valid(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
        && !RESERVED.split_ascii_whitespace().any(|r| s == r)
}

fn crc32c(mut sum: u32, bytes: &[u8]) -> u32 {
    for b in bytes {
        sum ^= *b as u32;
        for _ in 0..8 {
            sum = (sum >> 1) ^ (0x82f63b78 & 0u32.wrapping_sub(sum & 1));
        }
    }
    sum
}

fn inode_sum(seed: u32, inode: &mut [u8]) -> [u8; 4] {
    inode[124..126].fill(0);
    inode[130..132].fill(0);
    crc32c(seed, inode).to_le_bytes()
}

pub fn apply(image: &Path, profile: Option<&str>, user: &str, hash: &[u8]) -> Result<()> {
    ensure!(
        valid(user) && hash.len() == 60 && hash.starts_with(b"$2b$12$"),
        "계정 설정 오류"
    );
    let entries = match profile {
        None => &BASE,
        Some("wifi") => &WIFI,
        Some("ssh") => &SSH,
        Some("both") => &BOTH,
        _ => anyhow::bail!("계정 설정 대상 오류"),
    };
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(image)?;
    ensure!(
        f.metadata()?.len() == crate::UBUNTU[0] * 4096,
        "Ubuntu 이미지 용량 불일치"
    );
    let mut updates = Vec::new();
    for &(name, ino, table, page, digest) in entries {
        let mut inode = vec![0u8; 256];
        let mut block = Zeroizing::new(vec![0u8; 4096]);
        f.seek(SeekFrom::Start(table))?;
        f.read_exact(&mut inode)?;
        f.seek(SeekFrom::Start(page))?;
        f.read_exact(&mut block)?;
        let size = u32::from_le_bytes(inode[4..8].try_into()?) as usize;
        ensure!((1..=4096).contains(&size), "계정 파일 크기 오류");
        let mut normalized = block.clone();
        if name == "shadow" {
            let start = block
                .windows(7)
                .position(|s| s == b"ubuntu:")
                .context("기본 계정 누락")?
                + 7;
            ensure!(
                block.get(start..start + 60) == Some(hash),
                "계정 암호 대조 실패"
            );
            normalized[start] = b'!';
            normalized[start + 1..start + 60].fill(b'S');
        }
        let found = Sha256::new()
            .chain_update(&inode)
            .chain_update(&normalized[..])
            .finalize();
        ensure!(hex::encode(found) == digest, "계정 원본 대조 실패: {name}");
        if user == "ubuntu" {
            continue;
        }
        let seed = crc32c(crc32c(0xd5ce6c0b, &ino.to_le_bytes()), &inode[100..104]);
        if name == "home" {
            // The verified directory contains only dot, dot-dot and the single home.
            ensure!(
                block[30..38] == *b"\x06\x02ubuntu"
                    && block[4092..] == crc32c(seed, &block[..4084]).to_le_bytes(),
                "홈 디렉터리 대조 실패"
            );
            block[30] = user.len() as u8;
            block[32..64].fill(0);
            block[32..32 + user.len()].copy_from_slice(user.as_bytes());
            let checksum = crc32c(seed, &block[..4084]).to_le_bytes();
            block[4092..].copy_from_slice(&checksum);
        } else {
            let old = std::str::from_utf8(&block[..size])?;
            let new = Zeroizing::new(if name == "shadow" {
                old.replacen("ubuntu:", &format!("{user}:"), 1)
            } else {
                old.replace("ubuntu", user)
            });
            ensure!(new.len() <= 4096 && old != *new, "계정 파일 변환 실패");
            let expected = [inode[124], inode[125], inode[130], inode[131]];
            ensure!(
                inode_sum(seed, &mut inode) == expected,
                "계정 inode 대조 실패"
            );
            block.fill(0);
            block[..new.len()].copy_from_slice(new.as_bytes());
            inode[4..8].copy_from_slice(&(new.len() as u32).to_le_bytes());
            let sum = inode_sum(seed, &mut inode);
            inode[124..126].copy_from_slice(&sum[..2]);
            inode[130..132].copy_from_slice(&sum[2..]);
            updates.push((table, Zeroizing::new(inode)));
        }
        updates.push((page, block));
    }
    for (addr, data) in &updates {
        f.seek(SeekFrom::Start(*addr))?;
        f.write_all(data)?;
    }
    f.sync_all()?;
    for (addr, data) in updates {
        let mut got = Zeroizing::new(vec![0u8; data.len()]);
        f.seek(SeekFrom::Start(addr))?;
        f.read_exact(&mut got)?;
        ensure!(got[..] == data[..], "계정 기록 후 검증 실패");
    }
    Ok(())
}

#[test]
fn account_names() {
    for s in [
        "ubuntu",
        "a",
        "labuser",
        "user-01",
        "dev_ops",
        &"a".repeat(32),
    ] {
        assert!(valid(s));
    }
    for s in [
        "",
        "Root",
        "root",
        "sshd",
        "sudo",
        "adm",
        "-user",
        "1user",
        "a.b",
        "u\n",
        "a:b",
        "사용자",
        " ../",
        &"z".repeat(33),
    ] {
        assert!(!valid(s));
    }
}
