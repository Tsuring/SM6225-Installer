# Building the Windows installer

Use Windows x64, Rust stable with the MSVC target, Visual Studio C++ Build Tools, and the Windows SDK including `rc.exe`. The source tree contains the native application, UI, transport, image assembly, validation and recovery code. The release uses the `bundled-firehose` feature. The interface retains its Korean localization.

## Build inputs

The v1.0.2 tag and Windows archive were updated in place. Use the current archive and manifest together. If you checked out the original tag, save any local work and fetch the updated tag before building.

```powershell
git fetch origin +refs/tags/v1.0.2:refs/tags/v1.0.2
git switch --detach v1.0.2
```

The Git tree omits binary payloads, private backups and developer work folders. This build depends on the public release for the 13 embedded binary and data inputs. The repository does not contain the upstream firmware sources or a complete from-scratch firmware toolchain.

Download the [v1.0.2 ZIP](https://github.com/Tsuring/SM6225-Installer/releases/tag/v1.0.2), verify its SHA-256 digest (`3ff81cc84899c9c525d334ca7864176e7934ab2b8a9713f76f92a521164fa63b`), and put the extracted `SM6225-Installer.exe` in the repository root. Run the following Python 3 snippet there. It reads the release without executing it, checks the executable hash and every input in [build-inputs.json](build-inputs.json), and writes only missing inputs. These files are ignored by Git.

```python
from pathlib import Path
import hashlib
import json

index = json.loads(Path("build-inputs.json").read_text(encoding="utf-8"))
exe = Path("SM6225-Installer.exe").read_bytes()
if hashlib.sha256(exe).hexdigest() != index["exe_sha256"]:
    raise ValueError("Expected the v1.0.2 Windows x64 executable")
for item in index["inputs"]:
    target = Path(item["path"]).resolve()
    if target.parent not in (Path("assets").absolute(), Path("native/recipes").absolute()):
        raise ValueError("Unexpected build input path")
    start, size = item["offset"], item["length"]
    payload = exe[start:start + size]
    if len(payload) != size or hashlib.sha256(payload).hexdigest() != item["sha256"]:
        raise ValueError(item["path"])
    target.parent.mkdir(parents=True, exist_ok=True)
    if target.exists():
        if target.read_bytes() != payload:
            raise ValueError("Refusing to replace " + item["path"])
        continue
    with target.open("xb") as stream:
        stream.write(payload)
print("All build inputs verified")
```

## Compile and test

```powershell
Set-Location native
cargo test --release --locked --features bundled-firehose
cargo build --release --locked --features bundled-firehose
```

The output is `native/target/release/sm6225-installer.exe`. Use `--features standalone` instead to build a version requiring the user to select a programmer at runtime. Some ignored integration tests need additional local fixtures. Do not use a real device for unit tests or share your backup files.

The packaged binary has local source paths remapped at build time. Different compilers, toolchains and path settings can change its hash. The manifest matches the published v1.0.2 executable.
