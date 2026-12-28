use anyhow::Result;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek},
};

pub const B: u64 = 4096;
pub fn hash(f: &mut File) -> Result<String> {
    f.rewind()?;
    let mut h = Sha256::new();
    let mut buf = vec![0; 4 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    f.rewind()?;
    Ok(hex::encode(h.finalize()))
}
