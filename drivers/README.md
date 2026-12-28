# SM6225 board drivers

These are the 16 DKMS source trees used by `sm6225-board 2.6.0+server1` for Ubuntu ARM64. Together they declare 43 kernel modules. The reference board ran Ubuntu's `7.0.0-56-generic` kernel after installation.

The [ARM64 server DEB](https://github.com/Tsuring/SM6225-Installer/releases/download/v1.0.2/sm6225-board_2.6.0%2Bserver1_arm64.deb) is available separately for inspection or manual installation. The Windows installer assembles and installs the board package automatically.

**Compatibility matters.** The DEB includes firmware, boot hooks, services and a camera lens shading profile measured on the reference hardware. The profile may be unsuitable for a different sensor or replacement module. Installing the DEB can update the boot configuration and replace kernel drivers. Use a matching platform and retain a recovery path.

| Source directory | Modules | Main functions |
| --- | ---: | --- |
| [adc5](sm6225-adc5-1.0/) | 1 | PMIC ADC |
| [audio](sm6225-audio-1.1/) | 3 | Codec, speaker amplifier and audio machine |
| [camera](sm6225-camera-1.0/) | 2 | Camera subsystem and GC05A2 |
| [drivers](sm6225-drivers-1.0/) | 5 | Clock controllers, UFS PHY and LEDs |
| [drm](sm6225-drm-1.0/) | 2 | MSM display and DSI clocks |
| [extra](sm6225-extra-1.0/) | 16 | Bluetooth, UFS, SoundWire, pin control and audio |
| [gpio-aw95016a](sm6225-gpio-aw95016a-1.0/) | 1 | GPIO expander |
| [graphics](sm6225-graphics-1.0/) | 3 | GPU clocks, panel and UBWC |
| [lmh](sm6225-lmh-1.0/) | 1 | Limits management |
| [modem-boot](sm6225-modem-boot-1.0/) | 1 | Modem bring-up |
| [panel-bias](sm6225-panel-bias-1.0/) | 1 | Panel supply |
| [pd-mapper](sm6225-pd-mapper-1.0/) | 1 | Protection domain mapping |
| [port-control](sm6225-port-control-1.0/) | 1 | Port control |
| [rtc-offset](sm6225-rtc-offset-1.0/) | 1 | Real-time clock offset |
| [slim-remote](sm6225-slim-remote-1.1/) | 3 | SLIMbus and BAM DMA |
| [usb-pm](sm6225-usb-pm-1.1/) | 1 | USB power management |

## Check the package

The SHA-256 digest of the ARM64 server DEB is `7daec8fd0f6dcc93937215b49d8bcbde4d5b5be04679dd5b99ed9f04d4c16540`. Check that digest before opening the package. The following commands inspect it without installing it.

```sh
sha256sum sm6225-board_2.6.0+server1_arm64.deb
dpkg-deb --info sm6225-board_2.6.0+server1_arm64.deb
dpkg-deb --contents sm6225-board_2.6.0+server1_arm64.deb
```

## Build a module

Use an ARM64 Ubuntu build environment with GNU Make, the compiler matching the target kernel and its installed headers. The example builds only the standalone ADC module in a disposable directory. It does not install or load it.

```sh
cd drivers
kernel="$(uname -r)"
test -f "/lib/modules/$kernel/build/Makefile" || exit 1
work="$(mktemp -d)"
cp -a sm6225-adc5-1.0 "$work/adc5"
make -C "/lib/modules/$kernel/build" M="$work/adc5" modules
modinfo -F vermagic "$work/adc5/sm6225-adc5.ko"
```

For other modules, use the build command declared by that directory's `dkms.conf`. Some use generated headers, companion sources or Python build tools. Audio and extra keep their upstream source archives alongside their build recipes. Inspect them with `tar -tzf` before building. Use a fresh copy for builds.

## Provenance and limits

The source tree comes from the DEB's `/usr/src` payload. One board name in a source comment was normalized and a runtime audio configuration was left in the package. Copyright notices, SPDX identifiers and upstream origin records remain with the source. Firmware, package maintainer scripts and machine-specific backups are outside this Git subtree. The sources here cover the kernel modules and do not recreate the entire DEB. Redistribution permissions for bundled manufacturer firmware have not been confirmed.
