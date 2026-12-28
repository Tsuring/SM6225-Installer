use anyhow::{ensure, Context, Result};
use flate2::read::GzDecoder;
use libloading::Library;
use sha2::{Digest, Sha256};
use std::{
    ffi::{c_char, c_int, c_void},
    io::Read,
    path::Path,
};

const RECIPE: &[u8] = include_bytes!("../recipes/xbl.dat");
const BLOCK: usize = 4096;
const IMAGE_SIZE: usize = 896 * BLOCK;
const TARGET_SHA: &str = "97a5dcc9290859faaf4146f9cf015281a43f7a11a2dd926326539b1ccb4f00ef";
const ZLIB_SHA: &str = "93e9243a44c29200eeacaf9658efe2558581770e4b11ca4b500e18e424a6e3b5";

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .at
            .checked_add(len)
            .context("XBL recipe offset overflow")?;
        ensure!(end <= self.bytes.len(), "short XBL recipe");
        let result = &self.bytes[self.at..end];
        self.at = end;
        Ok(result)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
}

#[derive(Clone, Copy)]
struct Phdr {
    kind: u32,
    offset: u64,
    paddr: u64,
    filesz: u64,
}

// ELF64 program headers store p_paddr at 24 and p_filesz at 32.
fn parse_phdrs(data: &[u8], count: usize, entry_size: usize) -> Result<Vec<Phdr>> {
    ensure!(
        entry_size == 56 && data.len() == count * entry_size,
        "XBL program header size"
    );
    Ok(data
        .chunks_exact(entry_size)
        .map(|p| Phdr {
            kind: u32::from_le_bytes(p[0..4].try_into().unwrap()),
            offset: u64::from_le_bytes(p[8..16].try_into().unwrap()),
            paddr: u64::from_le_bytes(p[24..32].try_into().unwrap()),
            filesz: u64::from_le_bytes(p[32..40].try_into().unwrap()),
        })
        .collect())
}

#[repr(C)]
struct ZStream {
    next_in: *mut u8,
    avail_in: u32,
    total_in: u32,
    next_out: *mut u8,
    avail_out: u32,
    total_out: u32,
    message: *mut c_char,
    state: *mut c_void,
    alloc: *mut c_void,
    free: *mut c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: u32,
    reserved: u32,
}

type ZlibVersion = unsafe extern "C" fn() -> *const c_char;
type DeflateInit2 = unsafe extern "C" fn(
    *mut ZStream,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    *const c_char,
    c_int,
) -> c_int;
type Deflate = unsafe extern "C" fn(*mut ZStream, c_int) -> c_int;
type DeflateEnd = unsafe extern "C" fn(*mut ZStream) -> c_int;

fn gzip(raw: &[u8], length: usize, level: u8, empty_blocks: u16, tools: &Path) -> Result<Vec<u8>> {
    let path = tools
        .join("zlib1.dll")
        .canonicalize()
        .context("resolve zlib1.dll")?;
    let dll = std::fs::read(&path)?;
    ensure!(
        hex::encode(hash(&dll)) == ZLIB_SHA,
        "zlib1.dll hash mismatch"
    );
    let library =
        unsafe { Library::new(&path) }.with_context(|| format!("load {}", path.display()))?;
    unsafe {
        let version: libloading::Symbol<ZlibVersion> = library.get(b"zlibVersion\0")?;
        let init: libloading::Symbol<DeflateInit2> = library.get(b"deflateInit2_\0")?;
        let deflate: libloading::Symbol<Deflate> = library.get(b"deflate\0")?;
        let end: libloading::Symbol<DeflateEnd> = library.get(b"deflateEnd\0")?;
        let version = version();
        ensure!(!version.is_null(), "zlib version unavailable");
        let mut stream: ZStream = std::mem::zeroed();
        let initialized = init(
            &mut stream,
            level as c_int,
            8,
            31,
            8,
            0,
            version,
            std::mem::size_of::<ZStream>() as c_int,
        );
        ensure!(initialized == 0, "zlib deflate initialization failed");
        let mut input = raw.to_vec();
        let mut output = vec![0u8; length];
        stream.next_in = input.as_mut_ptr();
        stream.avail_in = u32::try_from(input.len())?;
        stream.next_out = output.as_mut_ptr();
        stream.avail_out = u32::try_from(output.len())?;
        let result = deflate(&mut stream, 4);
        let used = stream.total_out as usize;
        let remaining = stream.avail_in;
        let ended = end(&mut stream);
        ensure!(
            result == 1 && used <= output.len() && remaining == 0,
            "zlib gzip compression failed"
        );
        ensure!(ended == 0, "zlib deflate cleanup failed");
        output.truncate(used);
        let gap = length
            .checked_sub(output.len())
            .context("gzip output exceeds pinned capacity")?;
        ensure!(
            gap == empty_blocks as usize * 5 && output.len() >= 10,
            "gzip fill recipe mismatch"
        );
        let mut filled = Vec::with_capacity(length);
        filled.extend_from_slice(&output[..10]);
        for _ in 0..empty_blocks {
            filled.extend_from_slice(b"\0\0\0\xff\xff");
        }
        filled.extend_from_slice(&output[10..]);
        ensure!(filled.len() == length, "gzip filled length mismatch");
        Ok(filled)
    }
}

pub fn build(stock: &[u8], tools: &Path) -> Result<Vec<u8>> {
    ensure!(stock.len() == IMAGE_SIZE, "stock XBL length mismatch");
    let mut recipe = Cursor {
        bytes: RECIPE,
        at: 0,
    };
    ensure!(recipe.take(8)? == b"XBLDED01", "XBL recipe version");
    let stock_sha = recipe.take(32)?;
    let target_sha = recipe.take(32)?;
    ensure!(
        hash(stock).as_slice() == stock_sha,
        "stock XBL recipe input mismatch"
    );
    ensure!(
        hex::encode(target_sha) == TARGET_SHA,
        "XBL recipe target pin mismatch"
    );
    let target_header = recipe.take(64)?;
    ensure!(
        &target_header[..6] == b"\x7fELF\x02\x01",
        "target XBL ELF header"
    );
    let phoff = u64::from_le_bytes(target_header[32..40].try_into()?) as usize;
    let entry_size = u16::from_le_bytes(target_header[54..56].try_into()?) as usize;
    let count = u16::from_le_bytes(target_header[56..58].try_into()?) as usize;
    ensure!(
        phoff == 64 && entry_size == 56 && count == 17,
        "target XBL program table geometry"
    );
    let target_table = recipe.take(count * entry_size)?;
    let hash_size = recipe.u32()? as usize;
    let hash_segment = recipe.take(hash_size)?;
    let gzip_offset = recipe.u32()? as usize;
    let gzip_size = recipe.u32()? as usize;
    let raw_size = recipe.u32()? as usize;
    let level = recipe.u8()?;
    let empty_blocks = recipe.u16()?;
    let guid_offset = recipe.u32()? as usize;
    let guid_old = recipe.take(16)?;
    let guid_new = recipe.take(16)?;
    let extra_offset = recipe.u32()? as usize;
    let extra_old = recipe.u8()?;
    let extra_new = recipe.u8()?;
    let outer_offset = recipe.u32()? as usize;
    let outer_size = recipe.u32()? as usize;
    let outer_old = recipe.take(outer_size)?;
    let outer_new = recipe.take(outer_size)?;
    let slot_offset = recipe.u32()? as usize;
    let slot_size = recipe.u32()? as usize;
    let slot = recipe.take(slot_size)?;
    ensure!(recipe.at == recipe.bytes.len(), "trailing XBL recipe bytes");

    let source_phoff = u64::from_le_bytes(stock[32..40].try_into()?) as usize;
    let source_entry_size = u16::from_le_bytes(stock[54..56].try_into()?) as usize;
    let source_count = u16::from_le_bytes(stock[56..58].try_into()?) as usize;
    ensure!(
        source_phoff == phoff && source_entry_size == entry_size && source_count == count,
        "stock XBL program table geometry"
    );
    let source_table = &stock[source_phoff..source_phoff + source_count * source_entry_size];
    let source_ph = parse_phdrs(source_table, count, entry_size)?;
    let target_ph = parse_phdrs(target_table, count, entry_size)?;
    ensure!(
        source_ph[16].kind == target_ph[16].kind,
        "segment type mismatch"
    );
    ensure!(
        target_ph[1].offset == 4096 && target_ph[1].filesz as usize == hash_size,
        "target hash metadata range"
    );

    let source_volume = target_ph[16];
    let source_segment = source_ph
        .iter()
        .filter(|p| p.paddr == source_volume.paddr && p.filesz == source_volume.filesz)
        .collect::<Vec<_>>();
    ensure!(
        source_segment.len() == 1,
        "stock compressed segment not unique"
    );
    let source_segment = source_segment[0];
    let gzip_at = (source_segment.offset as usize)
        .checked_add(gzip_offset)
        .context("gzip offset overflow")?;
    let gzip_end = gzip_at
        .checked_add(gzip_size)
        .context("gzip size overflow")?;
    ensure!(gzip_end <= stock.len(), "stock gzip range");
    let mut raw = Vec::with_capacity(raw_size);
    GzDecoder::new(&stock[gzip_at..gzip_end]).read_to_end(&mut raw)?;
    ensure!(raw.len() == raw_size, "stock compressed volume length");
    ensure!(
        raw.get(guid_offset..guid_offset + 16) == Some(guid_old),
        "stock volume GUID mismatch"
    );
    ensure!(
        raw.get(extra_offset).copied() == Some(extra_old),
        "stock residual byte mismatch"
    );
    raw[guid_offset..guid_offset + 16].copy_from_slice(guid_new);
    raw[extra_offset] = extra_new;
    ensure!(slot_offset + slot_size <= raw.len(), "launcher slot bounds");
    raw[slot_offset..slot_offset + slot_size].copy_from_slice(slot);
    let compressed = gzip(&raw, gzip_size, level, empty_blocks, tools)?;

    let mut output = vec![0u8; IMAGE_SIZE];
    output[..64].copy_from_slice(target_header);
    output[phoff..phoff + target_table.len()].copy_from_slice(target_table);
    let hash_start = target_ph[1].offset as usize;
    output[hash_start..hash_start + hash_segment.len()].copy_from_slice(hash_segment);
    for (i, target) in target_ph.iter().enumerate().skip(2) {
        let matches = source_ph
            .iter()
            .filter(|p| p.paddr == target.paddr && p.filesz == target.filesz)
            .collect::<Vec<_>>();
        ensure!(matches.len() == 1, "stock load segment mapping {i}");
        let source = matches[0];
        let source_start = source.offset as usize;
        let target_start = target.offset as usize;
        let size = target.filesz as usize;
        ensure!(
            source_start + size <= stock.len() && target_start + size <= output.len(),
            "load segment bounds {i}"
        );
        output[target_start..target_start + size]
            .copy_from_slice(&stock[source_start..source_start + size]);
    }
    let target_segment = target_ph[16].offset as usize;
    output[target_segment + gzip_offset..target_segment + gzip_offset + gzip_size]
        .copy_from_slice(&compressed);
    ensure!(
        outer_offset + outer_size <= output.len(),
        "outer metadata bounds"
    );
    ensure!(
        &output[outer_offset..outer_offset + outer_size] == outer_old,
        "outer metadata source mismatch"
    );
    output[outer_offset..outer_offset + outer_size].copy_from_slice(outer_new);
    ensure!(
        hex::encode(hash(&output)) == TARGET_SHA,
        "reconstructed XBL SHA-256 mismatch"
    );
    Ok(output)
}
