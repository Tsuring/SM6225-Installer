//! Offline network options are applied only to a newly assembled Ubuntu root.
use crate::image::{self, B};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
};
use zeroize::Zeroizing;
#[cfg(test)]
#[path = "network_checks.rs"]
mod tests;

pub const SHA: &str = "3b565e75936ee48969e4f000cff11d5928a9ba9a6d06011cd7b6b319def65c65";
const START: u64 = 262400 * B;
const END: u64 = 7787264 * B;
#[derive(Default)]
pub struct Network {
    pub wifi: Option<Wifi>,
    pub ssh: Option<Ssh>,
}
pub struct Wifi {
    pub ssid: String,
    pub password: Zeroizing<String>,
    pub sae: bool,
}
pub enum Ssh {
    Password,
    PublicKey(String),
}

pub(crate) fn public_line(s: &str) -> Result<String> {
    ensure!(
        s.len() <= 3800 && !s.contains(['\r', '\n', '\0']) && !s.contains("PRIVATE KEY"),
        "OpenSSH 공개키 한 줄을 입력하세요."
    );
    let mut key = ssh_key::PublicKey::from_openssh(s.trim())
        .map_err(|_| anyhow::anyhow!("OpenSSH 공개키 형식을 확인하세요."))?;
    match key.algorithm().as_str() {
        "ssh-ed25519" | "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521" => (),
        "ssh-rsa" => {
            let n = key
                .key_data()
                .rsa()
                .and_then(|r| r.n.as_positive_bytes())
                .context("RSA 공개키를 확인하세요.")?;
            ensure!(
                n.len() > 256 || (n.len() == 256 && n[0] >= 128),
                "2048비트 이상의 RSA 공개키를 사용하세요."
            );
        }
        _ => bail!("Ed25519, ECDSA 또는 RSA 공개키를 사용하세요."),
    }
    key.set_comment("");
    Ok(key.to_openssh()?)
}

pub fn open(mut file: File) -> Result<File> {
    ensure!(
        image::hash(&mut file)? == SHA,
        "네트워크 패키지 해시 불일치"
    );
    Ok(file)
}
fn offset(meta: &Value, name: &str, len: u64) -> Result<u64> {
    let p = meta[name].as_u64().context("설정 주소 누락")?;
    ensure!(
        p >= START && p <= END - len && (name == "password" || p % B == 0),
        "설정 주소 오류"
    );
    Ok(p)
}
fn read_at(f: &mut File, address: u64, buf: &mut [u8]) -> Result<()> {
    f.seek(SeekFrom::Start(address))?;
    f.read_exact(buf)?;
    Ok(())
}
fn checked_write(f: &mut File, address: u64, data: &[u8]) -> Result<()> {
    f.seek(SeekFrom::Start(address))?;
    f.write_all(data)?;
    let mut got = Zeroizing::new(vec![0u8; data.len()]);
    read_at(f, address, &mut got)?;
    ensure!(got.as_slice() == data, "네트워크 설정 확인 실패");
    Ok(())
}
fn config(f: &mut File, meta: &Value, name: &str, marker: u8, text: &str) -> Result<()> {
    let addr = offset(meta, name, B)?;
    let mut block = Zeroizing::new([0u8; 4096]);
    read_at(f, addr, &mut block[..])?;
    ensure!(
        block.iter().all(|b| *b == marker) && text.len() < 4094,
        "설정 템플릿 오류"
    );
    block.fill(b' ');
    block[..text.len()].copy_from_slice(text.as_bytes());
    block[text.len()] = b'\n';
    block[4095] = b'\n';
    checked_write(f, addr, &block[..])
}
impl Network {
    pub fn profile(&self) -> Option<&'static str> {
        match (&self.wifi, &self.ssh) {
            (Some(_), Some(_)) => Some("both"),
            (Some(_), None) => Some("wifi"),
            (None, Some(_)) => Some("ssh"),
            (None, None) => None,
        }
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(w) = &self.wifi {
            ensure!(
                (1..=32).contains(&w.ssid.len())
                    && !w.ssid.trim().is_empty()
                    && !w
                        .ssid
                        .chars()
                        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
                "SSID를 1~32바이트로 입력하세요."
            );
            ensure!(
                (8..=63).contains(&w.password.len())
                    && w.password.bytes().all(|v| (32..=126).contains(&v)),
                "Wi-Fi 비밀번호는 영문 키보드로 입력 가능한 8~63자입니다."
            );
        }
        if let Some(Ssh::PublicKey(line)) = &self.ssh {
            public_line(line)?;
        }
        Ok(())
    }
    pub fn apply(&self, file: File, output: &Path, hashed: &[u8], username: &str) -> Result<()> {
        ensure!(crate::account::valid(username), "SSH 계정 이름 오류");
        self.validate()?;
        let profile = self.profile().context("네트워크 선택 누락")?;
        let mut z = zip::ZipArchive::new(file)?;
        let meta: Value = serde_json::from_reader(z.by_name(&format!("{profile}.json"))?)?;
        ensure!(
            meta["base"] == image::SYSTEM && hashed.starts_with(b"$2b$12$") && hashed.len() == 60,
            "네트워크 패키지 대상 불일치"
        );
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(output)?;
        ensure!(
            f.metadata()?.len() == crate::UBUNTU[0] * B,
            "설치 이미지 크기 오류"
        );
        let mut end = START;
        let mut raw = Vec::new();
        for span in meta["spans"].as_array().context("네트워크 구간 누락")? {
            let pos = span[0].as_u64().context("구간 주소 누락")?;
            let size = span[1].as_u64().context("구간 크기 누락")?;
            ensure!(
                pos >= end
                    && pos % B == 0
                    && (B..=4194304).contains(&size)
                    && size % B == 0
                    && pos <= END - size,
                "네트워크 구간 오류"
            );
            raw.clear();
            flate2::read::ZlibDecoder::new(z.by_name(&format!("{profile}/{pos}"))?)
                .take(size + 1)
                .read_to_end(&mut raw)?;
            ensure!(
                raw.len() as u64 == size && span[2] == hex::encode(Sha256::digest(&raw)),
                "네트워크 블록 검증 오류"
            );
            checked_write(&mut f, pos, &raw)?;
            end = pos + size;
        }
        // dpkg may replace the shadow inode when it creates the sshd account.
        let pos = offset(&meta, "password", 60)?;
        let mut login = Zeroizing::new([0u8; 68]);
        read_at(&mut f, pos - 7, &mut login[..])?;
        ensure!(
            &login[..7] == b"ubuntu:"
                && login[67] == b':'
                && (&login[7..67] == hashed
                    || (login[7] == b'!' && login[8..67].iter().all(|b| *b == b'S'))),
            "로그인 설정 위치가 변경되었습니다."
        );
        checked_write(&mut f, pos, hashed)?;
        if let Some(w) = &self.wifi {
            let ssid = serde_json::to_string(&w.ssid)?;
            let quoted = Zeroizing::new(serde_json::to_string(w.password.as_str())?);
            let auth = if w.sae { "sae" } else { "psk" };
            let yaml=Zeroizing::new(format!("network:\n  version: 2\n  renderer: NetworkManager\n  wifis:\n    wlan0:\n      dhcp4: true\n      optional: true\n      access-points:\n        {ssid}:\n          auth:\n            key-management: {auth}\n            password: {}",quoted.as_str()));
            config(&mut f, &meta, "wifi", b'W', yaml.as_str())?;
        }
        if let Some(mode) = &self.ssh {
            let (password, line) = match mode {
                Ssh::Password => ("yes", String::new()),
                Ssh::PublicKey(s) => ("no", public_line(s)?),
            };
            let text=format!("PermitRootLogin no\nAllowUsers {username}\nPubkeyAuthentication yes\nKbdInteractiveAuthentication no\nPasswordAuthentication {password}");
            config(&mut f, &meta, "auth", b'A', &text)?;
            config(&mut f, &meta, "key", b'K', &line)?;
        }
        f.sync_all()?;
        Ok(())
    }
}
