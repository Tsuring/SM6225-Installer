//! Validate Wi-Fi and SSH settings for the first-boot seed.
use anyhow::{bail, ensure, Context, Result};
use zeroize::Zeroizing;
#[cfg(test)]
#[path = "network_checks.rs"]
mod tests;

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

impl Network {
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
}
