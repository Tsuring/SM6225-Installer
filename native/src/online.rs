//! Build the two firmware images from a verified read-only backup and pinned public files.
use crate::{
    fetch, image,
    job::{lock, put},
    pins,
};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
pub fn sha(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}
pub fn pinned(tools: &Path, name: &str, bytes: &[u8]) -> Result<File> {
    let expected = pins::FILES
        .iter()
        .find(|p| p.0 == name)
        .context("도구 목록 오류")?
        .1;
    ensure!(sha(bytes) == expected, "{name} 생성 해시 오류");
    let path = tools.join(name);
    put(&path, bytes)?;
    let mut file = lock(&path)?;
    ensure!(image::hash(&mut file)? == expected, "{name} 저장 해시 오류");
    Ok(file)
}
pub fn inflate(data: &[u8], size: usize) -> Result<Vec<u8>> {
    let mut result = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(size as u64 + 1)
        .read_to_end(&mut result)?;
    ensure!(result.len() == size, "리소스 크기 오류");
    Ok(result)
}
pub fn tools(home: &Path, restore: bool, notify: &mut dyn FnMut(&str, f32)) -> Result<PathBuf> {
    let tools = home.join("tools");
    fs::create_dir(&tools)?;
    pinned(
        &tools,
        "board.json",
        include_bytes!("../../assets/board.json"),
    )?;
    pinned(&tools, "ufs6.xml", include_bytes!("../../assets/ufs6.xml"))?;
    if !restore {
        pinned(&tools, "ufs4.xml", include_bytes!("../../assets/ufs4.xml"))?;
        pinned(
            &tools,
            "soc-gpt.bin",
            include_bytes!("../../assets/soc-gpt.bin"),
        )?;
    }
    fetch::qdl(&tools, notify)?;
    Ok(tools)
}
pub fn drivers(home: &Path, notify: &mut dyn FnMut(&str, f32)) -> Result<()> {
    let items: Vec<Value> = serde_json::from_slice(include_bytes!("../recipes/fv.json"))?;
    let dir = home.join("Drivers");
    fs::create_dir(&dir)?;
    let items: Vec<_> = items.iter().filter(|e| e["url"].is_string()).collect();
    ensure!(items.len() == 27, "공통 EFI 목록 오류");
    for (i, tasks) in items.chunks(5).enumerate() {
        notify(
            &format!("EDK2 드라이버 다운로드  {}/27", 5 * i),
            5. * i as f32 / 27.,
        );
        std::thread::scope(|s| -> Result<()> {
            let mut jobs = Vec::new();
            for item in tasks {
                let dir = &dir;
                jobs.push(s.spawn(move || -> Result<()> {
                    let h = item["sha256"].as_str().context("EFI SHA")?;
                    let b = fetch::download(
                        item["url"].as_str().unwrap(),
                        h,
                        item["size"].as_u64().context("EFI 길이")?,
                        &mut |_, _| {},
                    )?;
                    put(&dir.join(h), b)
                }));
            }
            for h in jobs {
                h.join()
                    .map_err(|_| anyhow::anyhow!("EFI 다운로드 오류"))??;
            }
            Ok(())
        })?;
    }
    notify("공통 드라이버 27개 검증 완료", 1.);
    Ok(())
}
pub fn stock_xbl(src: &Path) -> Result<Vec<u8>> {
    let mut f = lock(&src.join("lun1.img"))?;
    f.seek(SeekFrom::Start(6 * 4096))?;
    let mut b = vec![0u8; 896 * 4096];
    f.read_exact(&mut b)?;
    Ok(b)
}
pub fn efi(home: &Path, stock: &[u8], tools: &Path) -> Result<File> {
    let raw = inflate(include_bytes!("../recipes/fv.dat"), 7704576 + 30759368)?;
    let (mut image, mut fv) = (raw[..7704576].to_vec(), raw[7704576..].to_vec());
    let mut dxe = Vec::new();
    for (i, b) in stock.windows(3).enumerate() {
        if b != [31, 139, 8] {
            continue;
        }
        let mut data = Vec::new();
        if flate2::read::GzDecoder::new(&stock[i..])
            .take(8837129)
            .read_to_end(&mut data)
            .is_ok()
            && data.len() == 8837128
            && &data[48..52] == b"_FVH"
        {
            ensure!(dxe.is_empty(), "중복 DXE");
            dxe = data;
        }
    }
    ensure!(!dxe.is_empty(), "순정 DXE 확인 실패");
    let items: Vec<Value> = serde_json::from_slice(include_bytes!("../recipes/fv.json"))?;
    ensure!(items.len() == 34, "EFI 맵 오류");
    for e in items {
        let n = e["size"].as_u64().context("size")? as usize;
        let p = e["dest"].as_u64().context("dest")? as usize;
        let h = e["sha256"].as_str().context("hash")?;
        let blob = if let Some(a) = e["stock"].as_u64() {
            dxe.get(a as usize..a as usize + n)
                .context("stock DXE")?
                .to_vec()
        } else {
            fs::read(home.join("Drivers").join(h))?
        };
        ensure!(
            blob.len() == n && sha(&blob) == h && fv[p..p + n].iter().all(|v| *v == 0),
            "EFI 원본 불일치"
        );
        fv[p..p + n].copy_from_slice(&blob)
    }
    ensure!(
        sha(&fv) == "72e96a2737c4f5de080f11fddbb606c3c2a1ac8baaaa5a78c9196bb33329bc17",
        "EDK2 FV 불일치"
    );
    let pos = 4240 + 38368 + 48;
    let stream = crate::wlan::encode_lzma(&fv, &image[pos..pos + 13], tools)?;
    ensure!(stream.len() == 5983608, "EFI 압축 크기 {}", stream.len());
    image[pos..pos + stream.len()].copy_from_slice(&stream);
    pinned(tools, "uefi.img", &image)
}
pub fn board(src: &Path) -> Result<Vec<u8>> {
    let recipe: Value = serde_json::from_slice(include_bytes!("../recipes/board.json"))?;
    let mut b = inflate(include_bytes!("../recipes/board.dat"), 46315520)?;
    let mut a = lock(&src.join("lun0.img"))?;
    let mut z = lock(&src.join("lun4.img"))?;
    let items = recipe["entries"].as_array().context("board manifest")?;
    ensure!(items.len() == 199, "보드 펌웨어 목록 오류");
    for e in items {
        let f = match e[0].as_u64() {
            Some(0) => &mut a,
            Some(4) => &mut z,
            _ => anyhow::bail!("보드 원본 LU 오류"),
        };
        let dest = e[2].as_u64().context("dest")? as usize;
        let n = e[3].as_u64().context("size")? as usize;
        f.seek(SeekFrom::Start(e[1].as_u64().context("offset")?))?;
        let v = &mut b[dest..dest + n];
        f.read_exact(v)?;
        ensure!(sha(v) == e[4], "순정 GPU 또는 모뎀 펌웨어 해시 불일치");
    }
    ensure!(sha(&b) == recipe["sha256"], "보드 tar 무결성 오류");
    Ok(b)
}
pub fn complete(home: &Path, src: &Path, tools: &Path) -> Result<Vec<File>> {
    let stock = stock_xbl(src)?;
    let efi = efi(home, &stock, tools)?;
    let xbl = crate::xbl_recipe::build(&stock, tools)?;
    Ok(vec![efi, pinned(tools, "xbl.img", &xbl)?])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore]
    fn firmware_from_public_sources() -> Result<()> {
        let home = PathBuf::from(std::env::var_os("SM_CHECK").unwrap());
        let src = PathBuf::from(std::env::var_os("SM_BACKUP").unwrap()).join("Android");
        let tools = home.join("tools");
        crate::firmware::partitions(&src, &tools)?;
        let stock = stock_xbl(&src)?;
        let rebuilt = crate::xbl_recipe::build(&stock, &tools)?;
        let path = tools.join("xbl.img");
        if !path.exists() {
            put(&path, &rebuilt)?;
        }
        let expected = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("assets");
        ensure!(rebuilt == fs::read(expected.join("xbl.img"))?, "XBL");
        ensure!(
            fs::read(tools.join("uefi.img"))? == fs::read(expected.join("uefi.img"))?,
            "UEFI"
        );
        let out = home.join("Ubuntu");
        crate::firmware::firmware(&src, &out, &tools)?;
        for i in 1..4 {
            let n = format!("lun{i}.img");
            let mut a = lock(&out.join(&n))?;
            let mut b = lock(&src.parent().unwrap().join("Ubuntu").join(&n))?;
            ensure!(
                image::hash(&mut a)? == image::hash(&mut b)?,
                "실설치 기준 LU{i} 다름"
            );
        }
        Ok(())
    }
    #[test]
    #[ignore]
    fn public_inputs() -> Result<()> {
        let home = PathBuf::from(std::env::var_os("SM_CHECK").unwrap());
        let src = PathBuf::from(std::env::var_os("SM_BACKUP").unwrap()).join("Android");
        let tools = tools(&home, false, &mut |_, _| {})?;
        drivers(&home, &mut |_, _| {})?;
        let stock = stock_xbl(&src)?;
        efi(&home, &stock, &tools)?;
        let b = board(&src)?;
        put(&home.join("board.tar"), b)?;
        eprintln!("EFI & board validated");
        Ok(())
    }
}
