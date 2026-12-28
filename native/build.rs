//! Generate one scalable design for Explorer and the native window.
use std::{env, fs, path::PathBuf, process::Command};
fn pixel(x: f32, y: f32) -> [u8; 4] {
    let dx = (x - 32.).abs();
    let dy = (y - 32.).abs();
    if (dx - 15.).max(0.).hypot((dy - 15.).max(0.)) > 15. {
        return [0; 4];
    }
    let k = (x + y) / 128.;
    let mut p = [
        (35. - 28. * k) as u8,
        (179. - 115. * k) as u8,
        (251. - 31. * k) as u8,
        255,
    ];
    if y >= 28. + dx * 0.6 && y < 38. + dx * 0.6 {
        p = [22, 112, 226, 255];
    }
    if dx < 15. && (y - (43. - dx * 0.52)).abs() < 2.6 {
        p = [142, 228, 255, 255];
    }
    if (dx < 3.1 && (14.0..33.0).contains(&y))
        || (dx < 12.5 && (y - (33.5 - dx * 0.85)).abs() < 3.6)
    {
        p = [255; 4];
    }
    p
}
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut rgba = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            let mut col = [0u32; 4];
            for k in 0..16 {
                let p = pixel(
                    x as f32 + (k % 4) as f32 / 4. + 0.125,
                    y as f32 + (k / 4) as f32 / 4. + 0.125,
                );
                for i in 0..4 {
                    col[i] += p[i] as u32;
                }
            }
            for v in &col[..3] {
                rgba.push((v / (col[3] / 255).max(1)) as u8);
            }
            rgba.push((col[3] / 16) as u8);
        }
    }
    fs::write(out.join("app.rgba"), &rgba).unwrap();
    let mut ico = vec![0, 0, 1, 0, 1, 0, 64, 64, 0, 0, 1, 0, 32, 0];
    for n in [
        40u32 + 64 * 64 * 4 + 512,
        22,
        40,
        64,
        128,
        0x00200001,
        0,
        64 * 64 * 4,
        0,
        0,
        0,
        0,
    ] {
        ico.extend(n.to_le_bytes());
    }
    for row in rgba.chunks_exact(256).rev() {
        for p in row.chunks_exact(4) {
            ico.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    ico.extend([0; 512]);
    fs::write(out.join("installer.ico"), ico).unwrap();
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = format!(
        "{},{},{},0",
        env::var("CARGO_PKG_VERSION_MAJOR").unwrap(),
        env::var("CARGO_PKG_VERSION_MINOR").unwrap(),
        env::var("CARGO_PKG_VERSION_PATCH").unwrap()
    );
    let resource = format!(
        r#"1 ICON "installer.ico"
1 VERSIONINFO
 FILEVERSION {numbers}
 PRODUCTVERSION {numbers}
 FILEOS 0x40004
 FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "FileDescription", "SM6225 Installer\0"
   VALUE "FileVersion", "{version}\0"
   VALUE "ProductName", "SM6225 Installer\0"
   VALUE "ProductVersion", "{version}\0"
   VALUE "OriginalFilename", "SM6225-Installer.exe\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x0409, 1200
 END
END
"#
    );
    fs::write(out.join("installer.rc"), resource).unwrap();
    let kits = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap()).join("Windows Kits/10/bin");
    let tool = fs::read_dir(kits)
        .unwrap()
        .flatten()
        .map(|d| d.path().join("x64/rc.exe"))
        .filter(|p| p.exists())
        .max()
        .expect("Windows SDK x64 required");
    assert!(Command::new(tool)
        .current_dir(&out)
        .args(["/nologo", "/fo", "icon.res", "installer.rc"])
        .status()
        .unwrap()
        .success());
    println!(
        "cargo:rustc-link-arg-bin=sm6225-installer={}",
        out.join("icon.res").display()
    );
}
