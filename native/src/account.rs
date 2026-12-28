const RESERVED: &str = "_apt _chrony _ssh adm audio backup bin bluetooth cdrom clock daemon dhcpcd dialout dip disk fax floppy games input irc kmem kvm list lp lxd mail man messagebus netdev news nobody nogroup operator pipewire plugdev polkitd proxy render root sasl sgx shadow src sshd staff sudo sync sys systemd-journal systemd-network systemd-resolve tape tty users utmp uucp video voice www-data";

pub fn valid(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
        && !RESERVED.split_ascii_whitespace().any(|r| s == r)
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
