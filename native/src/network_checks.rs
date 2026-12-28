use super::*;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;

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
#[ignore = "offline full-image test requiring a new NTFS workspace and the pinned images"]
fn custom_account_images() -> Result<()> {
    let output = PathBuf::from(std::env::var_os("SM_ACCOUNT_TEST").unwrap());
    let base = PathBuf::from(std::env::var_os("SM_ACCOUNT_MEDIA").unwrap());
    let mut media = File::open(base.join("system.smp"))?;
    let nv = [
        ("modemst1", 4194304),
        ("modemst2", 4194304),
        ("fsg", 4194304),
        ("fsc", 131072),
    ]
    .into_iter()
    .map(|(n, len)| (n.to_owned(), vec![1u8; len]))
    .collect();
    let hash = bcrypt::hash("temporary-only", 12)?;
    let cases = [
        ("a", Network::default()),
        (
            "lab_01",
            Network {
                wifi: Some(sample_wifi(false)),
                ssh: None,
            },
        ),
        (
            "lab-1234567890123456789012345678",
            Network {
                wifi: None,
                ssh: Some(Ssh::Password),
            },
        ),
        (
            "labuser",
            Network {
                wifi: Some(sample_wifi(true)),
                ssh: Some(Ssh::PublicKey(sample_key())),
            },
        ),
    ];
    for (name, n) in cases {
        let mode = n.profile().unwrap_or("base");
        let path = output.join(format!("{mode}.img"));
        image::materialize(&mut media, &path, &nv, hash.as_bytes(), |_| {})?;
        if n.profile().is_some() {
            let layer = open(File::open(base.join("tools/network.smp"))?)?;
            n.apply(layer, &path, hash.as_bytes(), name)?;
        }
        crate::account::apply(&path, n.profile(), "ubuntu", hash.as_bytes())?;
        crate::account::apply(&path, n.profile(), name, hash.as_bytes())?;
        crate::hostname::apply(&path, "sm6225-test")?;
        assert!(crate::account::apply(&path, n.profile(), "root", hash.as_bytes()).is_err());
        println!("Prepared {mode}");
    }
    Ok(())
}
#[test]
fn no_automatic_remote_access() {
    let mut n = Network::default();
    assert_eq!(n.profile(), None);
    n.validate().unwrap();
    n.ssh = Some(Ssh::Password);
    assert_eq!(n.profile(), Some("ssh"));
    n.wifi = Some(sample_wifi(true));
    assert_eq!(n.profile(), Some("both"));
    n.validate().unwrap();
    n.ssh = None;
    assert_eq!(n.profile(), Some("wifi"));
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
#[test]
#[ignore = "requires offline ARM64 layers and a scratch volume"]
fn simulate_network_layers() -> Result<()> {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::{Ioctl::FSCTL_SET_SPARSE, IO::DeviceIoControl};
    let folder = PathBuf::from(std::env::var_os("SM_PREVIEW").unwrap());
    let source = folder.parent().unwrap().join("network.smp");
    let mut original = zip::ZipArchive::new(File::open(if folder.join("system.smp").is_file() {
        folder.join("system.smp")
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("SM6225-Installer-0.5.0/system.smp")
    })?)?;
    let fields = [
        (crate::hostname::TABLE, 256, "table"),
        (crate::hostname::TABLE2, 256, "table2"),
        (crate::hostname::DATA, 4096, "pages"),
        (crate::hostname::DATA2, 4096, "pages2"),
    ];
    let mut samples = zip::ZipWriter::new(File::create(folder.join("fixtures.zip"))?);
    for n in [
        Network {
            wifi: Some(sample_wifi(false)),
            ssh: None,
        },
        Network {
            wifi: None,
            ssh: Some(Ssh::Password),
        },
        Network {
            wifi: Some(sample_wifi(true)),
            ssh: Some(Ssh::PublicKey(sample_key())),
        },
    ] {
        let name = n.profile().unwrap();
        let file = open(File::open(&source)?)?;
        let mut z = zip::ZipArchive::new(File::open(&source)?)?;
        let meta: Value = serde_json::from_reader(z.by_name(&format!("{name}.json"))?)?;
        let p = folder.join("test-net.img");
        let mut image = File::create(&p)?;
        let mut returned = 0;
        ensure!(
            unsafe {
                DeviceIoControl(
                    image.as_raw_handle(),
                    FSCTL_SET_SPARSE,
                    null_mut(),
                    0,
                    null_mut(),
                    0,
                    &mut returned,
                    null_mut(),
                )
            } != 0
        );
        image.set_len(crate::UBUNTU[0] * B)?;
        for (pos, len, _) in fields {
            let start = pos / 4194304 * 4194304;
            let mut bytes = vec![];
            flate2::read::ZlibDecoder::new(original.by_name(&start.to_string())?)
                .read_to_end(&mut bytes)?;
            let k = (pos - start) as usize;
            image.seek(SeekFrom::Start(pos))?;
            image.write_all(&bytes[k..k + len])?;
        }
        let hashed = bcrypt::hash_with_result(uuid::Uuid::new_v4().to_string(), 12)?
            .format_for_version(bcrypt::Version::TwoB);
        let pos = offset(&meta, "password", 60)?;
        image.seek(SeekFrom::Start(pos - 7))?;
        image.write_all(format!("ubuntu:{hashed}:").as_bytes())?;
        drop(image);
        n.apply(file, &p, hashed.as_bytes(), "ubuntu")?;
        crate::hostname::apply(&p, crate::hostname::DEFAULT.trim())?;
        let mut image = File::open(&p)?;
        for group in fields.chunks_exact(2) {
            samples.start_file(
                format!("{name}/{}", group[0].2),
                zip::write::SimpleFileOptions::default(),
            )?;
            for &(pos, len, _) in group {
                let mut bytes = vec![0; len];
                read_at(&mut image, pos, &mut bytes)?;
                samples.write_all(&bytes)?;
            }
        }
        let mut got = [0; 60];
        read_at(&mut image, pos, &mut got)?;
        ensure!(got == hashed.as_bytes());
        for (field, expect) in [
            ("wifi", n.wifi.is_some()),
            ("auth", n.ssh.is_some()),
            ("key", n.ssh.is_some()),
        ] {
            ensure!(meta.get(field).is_some() == expect);
            if expect {
                let mut block = [0; 4096];
                read_at(&mut image, offset(&meta, field, B)?, &mut block)?;
                samples.start_file(
                    format!("{name}/{field}"),
                    zip::write::SimpleFileOptions::default(),
                )?;
                samples.write_all(&block)?;
            }
        }
    }
    samples.finish()?;
    Ok(())
}
