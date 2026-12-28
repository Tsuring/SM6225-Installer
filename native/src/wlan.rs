use anyhow::{ensure, Context, Result};
use libloading::Library;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, ffi::c_void, path::Path};

const B: usize = 4096;
const START: usize = 4240;
const SIZE: usize = 0x700000;
const COMPACT: usize = 38368;
const FREEFORM: usize = 6_022_024;
const END: usize = FREEFORM + 9260;
const DT: usize = 30_500_356;
const OFFSET: usize = DT + 63_600;
const TEMPLATE: &str = "a2c7c0cad87062f217853d4404c15836c1b6e1d24472d6236d5d8d832ea5d3ec";
const INNER: &str = "72e96a2737c4f5de080f11fddbb606c3c2a1ac8baaaa5a78c9196bb33329bc17";
const OLD: [u8; 6] = [0x2e, 0xa3, 0x3d, 0x29, 0x5f, 0x8e];
fn ensure_hash(bytes: &[u8], want: &str) -> bool {
    format!("{:x}", Sha256::digest(bytes)) == want
}
fn u16le(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes(b[p..p + 2].try_into().unwrap())
}
fn u32le(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
}
fn part(file: &Path, start: u64, end: u64) -> Result<Vec<u8>> {
    let mut f = std::fs::File::open(file)?;
    use std::io::{Read, Seek, SeekFrom};
    f.seek(SeekFrom::Start(start * B as u64))?;
    let n = usize::try_from((end - start + 1) * B as u64)?;
    let mut out = vec![0; n];
    f.read_exact(&mut out)?;
    Ok(out)
}

pub fn extract_mac(fs: &[u8]) -> Result<[u8; 6]> {
    let sb = 1024;
    ensure!(
        fs.len() == 8192 * B
            && u16le(fs, sb + 56) == 0xef53
            && u32le(fs, sb + 4) == 8192
            && u32le(fs, sb + 24) == 2
            && u32le(fs, sb + 32) >= 8192
            && u16le(fs, sb + 88) == 128
            && u32le(fs, sb + 96) == 0x42
            && 2 <= u32le(fs, sb)
            && u32le(fs, sb) <= u32le(fs, sb + 40),
        "persist ext4 형식 확인 필요"
    );
    let table = u32le(fs, B + 8) as usize * B;
    ensure!(
        2 * B <= table && table < fs.len() - 128,
        "persist inode table"
    );
    let inode = |n: u32, kind: u16| -> Result<&[u8]> {
        ensure!(n > 0 && n <= u32le(fs, sb), "persist inode");
        let o = table
            .checked_add(128 * (n as usize - 1))
            .context("persist inode overflow")?;
        ensure!(
            o + 128 <= fs.len() && (u16le(fs, o) & 0xf000) == kind,
            "persist inode"
        );
        let size = u32le(fs, o + 4) as usize;
        ensure!(
            size > 0
                && size <= B
                && u32le(fs, o + 108) == 0
                && u32le(fs, o + 20) == 0
                && u16le(fs, o + 26) > 0
                && u32le(fs, o + 32) & 0x80000 != 0
                && u16le(fs, o + 40) == 0xf30a
                && u16le(fs, o + 42) == 1
                && u16le(fs, o + 46) == 0
                && u32le(fs, o + 52) == 0
                && u16le(fs, o + 56) == 1
                && u16le(fs, o + 58) == 0,
            "persist extent"
        );
        let start = u32le(fs, o + 60) as usize * B;
        ensure!(2 * B <= start && start + size <= fs.len(), "persist block");
        Ok(&fs[start..start + size])
    };
    let directory = inode(2, 0x4000)?;
    let mut pos = 0;
    let mut mac = None;
    let mut matches = 0;
    while pos < directory.len() {
        ensure!(pos + 8 <= directory.len(), "persist directory");
        let ino = u32le(directory, pos);
        let len = u16le(directory, pos + 4) as usize;
        let n = directory[pos + 6] as usize;
        let kind = directory[pos + 7];
        ensure!(
            len >= 8 + n && len % 4 == 0 && pos + len <= directory.len(),
            "persist dirent"
        );
        if ino != 0 && &directory[pos + 8..pos + 8 + n] == b"wlan_mac.bin" {
            ensure!(kind == 1, "persist WLAN is not a regular file");
            matches += 1;
            let data = inode(ino, 0x8000)?;
            let s = data
                .strip_prefix(b"Intf0MacAddress=")
                .context("출고 Wi-Fi 주소 형식 불일치")?;
            ensure!((16..=19).contains(&s.len()), "출고 Wi-Fi 주소 형식 불일치");
            let line = &s[..12];
            ensure!(
                line.iter().all(u8::is_ascii_hexdigit),
                "출고 Wi-Fi 주소 형식 불일치"
            );
            let rest = match &s[12..] {
                [b'\n', ..] => &s[13..],
                [b'\r', b'\n', ..] => &s[14..],
                _ => anyhow::bail!("출고 Wi-Fi 주소 형식 불일치"),
            };
            ensure!(
                rest == b"END" || rest == b"END\n" || rest == b"END\r\n",
                "출고 Wi-Fi 주소 형식 불일치"
            );
            let mut m = [0u8; 6];
            for i in 0..6 {
                m[i] = u8::from_str_radix(std::str::from_utf8(&line[i * 2..i * 2 + 2])?, 16)?;
            }
            ensure!(
                m != [0; 6] && m[0] & 3 == 0,
                "출고 Wi-Fi 유니캐스트 주소가 필요합니다."
            );
            mac = Some(m);
        }
        pos += len;
    }
    ensure!(matches == 1, "persist/wlan_mac.bin 파일 확인 필요");
    Ok(mac.unwrap())
}
pub fn device_mac(src: &Path, parts: &BTreeMap<(usize, String), (u64, u64)>) -> Result<[u8; 6]> {
    let &(start, end) = parts
        .get(&(0, "persist".into()))
        .context("missing persist")?;
    ensure!((start, end) == (2822, 11013), "unexpected persist location");
    extract_mac(&part(&src.join("lun0.img"), start, end)?)
}

#[repr(C)]
struct Filter {
    id: u64,
    options: *mut c_void,
}
type Preset = unsafe extern "C" fn(*mut c_void, u32) -> u32;
type Encode = unsafe extern "C" fn(
    *const Filter,
    *const c_void,
    *const u8,
    usize,
    *mut u8,
    *mut usize,
    usize,
) -> u32;
type Decode = unsafe extern "C" fn(
    *const Filter,
    *const c_void,
    *const u8,
    *mut usize,
    usize,
    *mut u8,
    *mut usize,
    usize,
) -> u32;
#[repr(C)]
struct LzmaOptionsPrefix {
    dict_size: u32,
    preset_dict: *const u8,
    preset_dict_size: u32,
    lc: u32,
    lp: u32,
    pb: u32,
    mode: i32,
    nice_len: u32,
    mf: i32,
    depth: u32,
    ext_flags: u32,
    ext_size_low: u32,
    ext_size_high: u32,
}
fn lzma_library(assets: &Path) -> Result<Library> {
    let path = assets
        .join("liblzma-5.dll")
        .canonicalize()
        .context("resolve absolute liblzma asset path")?;
    let bytes = std::fs::read(&path)?;
    ensure!(
        ensure_hash(
            &bytes,
            "ccb6a179acf35e704b2ffd7f232677982c4856bd1dda1341713a27518cf97ce1"
        ),
        "liblzma asset hash mismatch"
    );
    unsafe { Library::new(&path).with_context(|| format!("load verified {}", path.display())) }
}
fn filters(opts: &mut [u64; 128]) -> [Filter; 2] {
    [
        Filter {
            id: 0x4000000000000002,
            options: opts.as_mut_ptr().cast(),
        },
        Filter {
            id: u64::MAX,
            options: std::ptr::null_mut(),
        },
    ]
}
fn decode_lzma(stream: &[u8], want: usize, assets: &Path) -> Result<Vec<u8>> {
    ensure!(stream.len() > 13 && stream[0] == 0x5d, "LZMA parameters");
    let declared = u64::from_le_bytes(stream[5..13].try_into()?);
    ensure!(declared == want as u64, "LZMA declared size mismatch");
    let lib = lzma_library(assets)?;
    unsafe {
        let preset: libloading::Symbol<Preset> = lib.get(b"lzma_lzma_preset\0")?;
        let decode: libloading::Symbol<Decode> = lib.get(b"lzma_raw_buffer_decode\0")?;
        let mut storage = [0u64; 128];
        let opts = storage.as_mut_ptr().cast::<LzmaOptionsPrefix>();
        ensure!(preset(opts.cast(), 7) == 0, "LZMA preset");
        ensure!(
            &bytemuckless(&storage[..1])[..4] == &stream[1..5],
            "LZMA parameters"
        );
        (*opts).ext_flags = 0;
        (*opts).ext_size_low = want as u32;
        (*opts).ext_size_high = (want as u64 >> 32) as u32;
        let f = filters(&mut storage);
        let mut inpos = 0usize;
        let mut out = vec![0u8; want];
        let mut outpos = 0usize;
        let rc = decode(
            f.as_ptr(),
            std::ptr::null(),
            stream[13..].as_ptr(),
            &mut inpos,
            stream.len() - 13,
            out.as_mut_ptr(),
            &mut outpos,
            want,
        );
        ensure!(
            rc == 0 && outpos == want && inpos == stream.len() - 13,
            "FV decoding failed (liblzma {rc}, {outpos}/{want}, {inpos}/{} input)",
            stream.len() - 13
        );
        Ok(out)
    }
}
pub(crate) fn encode_lzma(raw: &[u8], header: &[u8], assets: &Path) -> Result<Vec<u8>> {
    ensure!(header.len() == 13 && header[0] == 0x5d, "LZMA parameters");
    let lib = lzma_library(assets)?;
    unsafe {
        let preset: libloading::Symbol<Preset> = lib.get(b"lzma_lzma_preset\0")?;
        let encode: libloading::Symbol<Encode> = lib.get(b"lzma_raw_buffer_encode\0")?;
        let mut storage = [0u64; 128];
        let opts = storage.as_mut_ptr().cast::<LzmaOptionsPrefix>();
        ensure!(preset(opts.cast(), 7) == 0, "LZMA preset");
        ensure!(
            &bytemuckless(&storage[..1])[..4] == &header[1..5],
            "LZMA parameters"
        );
        (*opts).ext_flags = 0;
        (*opts).ext_size_low = raw.len() as u32;
        (*opts).ext_size_high = (raw.len() as u64 >> 32) as u32;
        let f = filters(&mut storage);
        let mut payload = vec![0u8; 7_100_000];
        let mut used = 0usize;
        let rc = encode(
            f.as_ptr(),
            std::ptr::null(),
            raw.as_ptr(),
            raw.len(),
            payload.as_mut_ptr(),
            &mut used,
            payload.len(),
        );
        ensure!(rc == 0, "LZMA encode ({rc})");
        payload.truncate(used);
        let mut out = header.to_vec();
        out.extend(payload);
        Ok(out)
    }
}
fn bytemuckless(v: &[u64]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), v.len() * 8) }
}
fn decompress(fv: &[u8], assets: &Path) -> Result<Vec<u8>> {
    let n = (fv[COMPACT + 20] as usize)
        | ((fv[COMPACT + 21] as usize) << 8)
        | ((fv[COMPACT + 22] as usize) << 16);
    ensure!(COMPACT + n <= fv.len() && n >= 24, "guided section bounds");
    let section = &fv[COMPACT + 24..COMPACT + n];
    ensure!(section.len() >= 24, "guided section short");
    let inner =
        (section[0] as usize) | ((section[1] as usize) << 8) | ((section[2] as usize) << 16);
    ensure!(n == 24 + inner && section[3] == 2, "guided section");
    let data = decode_lzma(&section[24..], 30_759_368, assets)?;
    Ok(data)
}
pub fn personalize(image: &[u8], mac: &[u8; 6], assets: &Path) -> Result<Vec<u8>> {
    ensure!(
        ensure_hash(image, TEMPLATE) && mac != &[0; 6] && mac[0] & 3 == 0,
        "UEFI template or WLAN address"
    );
    ensure!(image.len() >= START + SIZE, "UEFI length mismatch");
    let fv = &image[START..START + SIZE];
    let raw = decompress(fv, assets)?;
    ensure!(
        ensure_hash(&raw, INNER)
            && raw[OFFSET..OFFSET + 6] == OLD
            && raw.windows(6).filter(|x| *x == OLD).count() == 1,
        "DTB identity mismatch"
    );
    let mut header = fv[COMPACT..COMPACT + 48].to_vec();
    ensure!(
        &header[17..20] == b"\xaa\x0b\0"
            && &fv[FREEFORM + 17..FREEFORM + 20] == b"\xaa\x02\0"
            && fv[END..].iter().all(|x| *x == 0xff),
        "unexpected FFS alignment or checksum mode"
    );
    let mut wanted = raw;
    wanted[OFFSET..OFFSET + 6].copy_from_slice(mac);
    let stream = encode_lzma(&wanted, &fv[COMPACT + 48..COMPACT + 61], assets)?;
    let total = 48 + stream.len();
    ensure!(total < 1 << 24, "LZMA stream too large");
    header[20..23].copy_from_slice(&(total as u32).to_le_bytes()[..3]);
    header[24..27].copy_from_slice(&((24 + stream.len()) as u32).to_le_bytes()[..3]);
    header[16] = 0;
    let sum: u32 = header[..17]
        .iter()
        .chain(header[18..23].iter())
        .map(|x| *x as u32)
        .sum();
    header[16] = 0u8.wrapping_sub(sum as u8);
    let mut block = header;
    block.extend(stream);
    let mut result = fv[..COMPACT].to_vec();
    result.extend(&block);
    while result.len() % 8 != 0 {
        result.push(0xff)
    }
    result.extend(&fv[FREEFORM..END]);
    ensure!(result.len() <= SIZE, "FV overflow");
    result.resize(SIZE, 0xff);
    ensure!(
        decompress(&result, assets)? == wanted,
        "DTB round-trip mismatch"
    );
    let mut output = image.to_vec();
    output[START..START + SIZE].copy_from_slice(&result);
    Ok(output)
}
