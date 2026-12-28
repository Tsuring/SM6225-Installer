use super::*;

fn sample_wifi(sae: bool) -> Wifi {
    Wifi {
        ssid: "Lab #1 : 한글 \"Test\"".into(),
        password: Zeroizing::new("Test #42 : \"abc\"".into()),
        sae,
    }
}
fn sample_key() -> String {
    let blob = ssh_key::public::Ed25519PublicKey([0x42; 32]);
    ssh_key::PublicKey::new(blob.into(), "sample")
        .to_openssh()
        .unwrap()
}

#[test]
fn no_automatic_remote_access() {
    let mut n = Network::default();
    assert!(n.wifi.is_none() && n.ssh.is_none());
    n.validate().unwrap();
    n.ssh = Some(Ssh::Password);
    assert!(n.wifi.is_none() && n.ssh.is_some());
    n.wifi = Some(sample_wifi(true));
    assert!(n.wifi.is_some() && n.ssh.is_some());
    n.validate().unwrap();
    n.ssh = None;
    assert!(n.wifi.is_some() && n.ssh.is_none());
    let wifi = n.wifi.as_mut().unwrap();
    wifi.ssid = "한".repeat(11);
    assert!(n.validate().is_err());
    n.wifi = Some(sample_wifi(false));
    n.wifi.as_mut().unwrap().password = Zeroizing::new("short".into());
    assert!(n.validate().is_err());
}
#[test]
fn rejects_private_or_ambiguous_keys() {
    let key = sample_key();
    assert!(public_line(&key).unwrap().starts_with("ssh-ed25519 "));
    for bad in [
        "",
        "ssh-ed25519 Zm9v",
        "-----BEGIN OPENSSH PRIVATE KEY-----",
        &format!("{key}\n{key}"),
        &format!("command=\"true\" {key}"),
    ] {
        assert!(public_line(bad).is_err());
    }
}
