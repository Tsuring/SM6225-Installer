#!/usr/bin/python3 -IB
"""Build only the three pinned audio drivers in the DKMS build directory."""
import hashlib
import io
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile

INPUTS = {
    "sm6225-audio-source.tar.gz": "23374f05920976b4f88310b32c8c37150dc138df65ab29a4fa6be43ffd5cefdd",
    "sm6225-audio.patch": "7a5d6c2b380c2b8a6dbf18feda447045396ae064a056113cddb79f0c18475b86",
    "sm6225-ext-spk-amp.c": "f8734e04df73fb6f955e353f78682f69ee603fb2f73c47708244de6b60e7b8ee",
    "sm6225-audio.c": "7d16382033b18118ef6691804dff338e0ecfcca482c2ca5930245cbcf3f0e8fe",
}
MODULES = {
    "snd-soc-wcd937x.ko": "2C7C23CD2B69785B61381FC",
    "sm6225-ext-spk-amp.ko": "AA9A6CD5C21B845D26755E4",
    "snd-soc-sm6225-audio.ko": "52295BC38FEF50F198EF097",
}


def run(*args, data=None):
    return subprocess.check_output(args, input=data, timeout=180, text=False).decode().strip()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def build(release):
    if os.environ.get("ARCH",os.uname().machine) not in ("aarch64","arm64") or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+-[0-9]+-generic", release):
        raise ValueError("unsupported target")
    headers = Path("/lib/modules") / release / "build"
    if (headers / "include/config/kernel.release").read_text().strip() != release:
        raise RuntimeError("header release mismatch")
    if "CONFIG_MODVERSIONS=y" not in (headers / ".config").read_text().splitlines():
        raise RuntimeError("module versions required")
    src = []
    for name, sha in INPUTS.items():
        data = (Path.cwd() / name).read_bytes()
        if digest(data) != sha:
            raise RuntimeError(f"source mismatch {name}")
        src.append(data)
    with tarfile.open(fileobj=io.BytesIO(src[0])) as archive:
        archive.extractall(filter="data")
    run("patch", "--fuzz=0", "--batch", "-p1", data=src[1])
    versions = MODULES.copy()
    if release == "7.0.0-48-generic":
        versions["snd-soc-wcd937x.ko"] = "EC5B63CD0B870EB54E4EE86"
    else:
        access = Path("sm6225-wcd-readonly.patch").read_bytes()
        if digest(access) != "5a6df8fd6776d274e29053e4b6c86ca51aae688bd20d5f89ba3035029dba238c":
            raise RuntimeError("WCD status access patch mismatch")
        run("patch", "--fuzz=0", "--forward", "--batch", "-p1", data=access)
    for name, data in zip(list(INPUTS)[2:], src[2:]):
        Path(name).write_bytes(data)
    qcom = Path("sound/soc/qcom")
    for header in qcom.rglob("*.h"):
        dest = header.relative_to(qcom)
        dest.parent.mkdir(exist_ok=True)
        dest.write_bytes(header.read_bytes())
    Path("Kbuild").write_text("""obj-m := sm6225-ext-spk-amp.o snd-soc-sm6225-audio.o snd-soc-wcd937x.o
snd-soc-sm6225-audio-y := sm6225-audio.o
snd-soc-wcd937x-y := sound/soc/codecs/wcd937x.o
""")
    run("make", "-s", "-j2", "-C", headers, f"M={Path.cwd()}", "modules")
    for name, version in versions.items():
        path = Path.cwd() / name
        for key, expected in (("srcversion", version), ("vermagic", release),
                              ("name", path.stem.replace("-", "_"))):
            if run("modinfo", "-F", key, path).split()[0] != expected:
                raise RuntimeError(f"mismatched {key} for {name}")


if __name__ == "__main__":
    build(sys.argv[1])
