# SM6225 Installer

A Windows x64 installer for Ubuntu Base 26.04.1 ARM64 on a verified SM6225 board. It backs up the device in Qualcomm 9008 mode, assembles the boot and system images locally, and verifies the written storage before rebooting. The Windows interface and bundled user guide are in Korean.

[Download v1.0.1](https://github.com/Tsuring/SM6225-Installer/releases/download/v1.0.1/SM6225-Installer-1.0.1-Windows-x64.zip) · [SHA-256](https://github.com/Tsuring/SM6225-Installer/releases/download/v1.0.1/SM6225-Installer-1.0.1-Windows-x64.zip.sha256) · [Build from source](BUILD.md)

> [!WARNING]
> Final approval replaces the storage layout and erases the existing operating system and user data. Use a stable power supply and keep the USB cable connected. Incorrect firmware or an interrupted write can leave the device unbootable.

## Supported configuration

| Requirement | Details |
| --- | --- |
| Starting system | Android 1.607.1, FW462, 32 GB UFS, six logical units |
| Windows PC | x64, Qualcomm 9008 driver, system curl, 70 GiB free on a local NTFS drive |
| Connection | One device in 9008 mode, data-capable micro USB cable |
| Network | Internet on the PC for verified downloads and on the board for first-boot packages |

The SoC name alone cannot establish compatibility. The installation wizard rejects an existing four-LUN Ubuntu layout. This is an unofficial, unsigned utility.

## Before you start

**Keep power, USB and the installer connected through the entire write and verification process.** You can decline the confirmation before the storage conversion begins. Once approved, interrupting the process can leave the board unbootable.

Automatic restart after board setup is **on by default**. You can turn it off in **보드 설치 후 자동 재부팅** before approval. The installer shows your choice again at confirmation.

## Install

1. Download the ZIP and its checksum. Compare the digest with `Get-FileHash .\SM6225-Installer-1.0.1-Windows-x64.zip` in PowerShell, then extract the archive.
2. Run `SM6225-Installer.exe`. The FW462 programmer is included. Only select an external ELF if you have verified its origin and compatibility.
3. Choose a local work folder, a hostname, an account and a password. Set up Wi-Fi or use wired DHCP. SSH is optional. If enabled, choose password or public-key-only authentication.
4. Select **백업 및 설치 준비** to prepare the backup and images. Keep the entire backup folder, including the verification records. It may contain credentials, personal data and device-specific NV data. Store it privately and never attach it to an issue.
5. Confirm the device identity and backup location. Choose **Ubuntu 설치 진행** only when ready to erase the device. The installer checks all 124 output ranges before requesting a reboot.

On first boot, the board installs the kernel, drivers and other dependencies in the background. The login prompt can appear before setup finishes. If SSH is enabled, use the selected account on TCP 22 and verify the server fingerprint on the device. Root SSH is disabled.

```sh
ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
sudo journalctl -fu sm6225-base-setup.service
```

Use Ctrl+C to leave the log view. Keep the board powered and online even when the login prompt is visible. Previous first-boot tests took about 25–31 minutes. Use the completion marker to confirm progress.

```sh
sudo test -f /var/lib/sm6225-setup/ready && echo READY
dpkg-query -W sm6225-board
systemctl --failed
```

When the new kernel is ready and validation succeeds, the default setting schedules one reboot with 60 seconds of notice. SSH will disconnect during the reboot. After receiving the notice, use `sudo shutdown -c` to cancel only the scheduled reboot. It does not cancel the installation.

If you disabled the option, canceled the scheduled reboot or received a scheduling error, check for `READY` before running `sudo systemctl reboot`. A failed setup does not request a reboot. The service retries after five minutes.

## Recovery

**Android 복원** restores a verified six-LUN backup from the same device. It requires a separate empty work folder with at least 35 GiB free and an internet connection. Restoring overwrites the current contents. If verification fails during a write, keep the device powered, preserve the logs and diagnose the mismatch before retrying.

## Board drivers

See the [driver sources and build guide](drivers/README.md) for the 16 DKMS packages and 43 modules used on the reference board. The ARM64 server DEB is available separately under [Releases](https://github.com/Tsuring/SM6225-Installer/releases). It includes board-specific firmware and calibration data. The installer handles this package automatically.

## Verification and scope

The new transfer logic was tested on hardware by reinstalling the system logical unit (LU0) while retaining the existing four-LUN layout. All 119 LU0 ranges matched after correction, and the other three logical units retained their original hashes. This development test is separate from the public installation wizard. QDL simulation covered the original six-LUN conversion and recovery plans. For v1.0.1, both restart choices were checked in isolated ARM64 images with a simulated scheduling command. The new automatic restart and the complete six-LUN conversion and recovery flow have not been exercised on hardware with this exact release.

The ZIP includes third-party notices. Redistribution permission for the bundled manufacturer programmer and some boot components has not been confirmed. Review applicable terms before reuse or redistribution.
