use anyhow::{ensure, Result};
use std::io::{Read, Seek, SeekFrom};

const BLOCK: u64 = 4096;
pub const PROOF_SECTORS: u64 = 65_536;
const READ_SECTORS: u64 = 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Skipped {
    pub start: u64,
    pub count: u64,
    pub proof_start: u64,
    pub proof_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    pub writes: Vec<(u64, u64)>,
    pub skipped: Vec<Skipped>,
    pub written_sectors: u64,
}

fn push_skips(skipped: &mut Vec<Skipped>, mut start: u64, mut count: u64, total: u64) {
    while count > 0 {
        let proof_start = (start / PROOF_SECTORS) * PROOF_SECTORS;
        let proof_count = PROOF_SECTORS.min(total - proof_start);
        let n = count.min(proof_start + proof_count - start);
        skipped.push(Skipped {
            start,
            count: n,
            proof_start,
            proof_count,
        });
        start += n;
        count -= n;
    }
}

fn push_writes(writes: &mut Vec<(u64, u64)>, mut start: u64, mut count: u64, total: u64) {
    while count > 0 {
        let proof_end = ((start / PROOF_SECTORS) + 1)
            .saturating_mul(PROOF_SECTORS)
            .min(total);
        let n = count.min(proof_end - start);
        writes.push((start, n));
        start += n;
        count -= n;
    }
}

pub fn scan_lun0<R: Read + Seek>(file: &mut R, sectors: u64, minimum_gap: u64) -> Result<Plan> {
    ensure!(sectors >= 12, "LU0 is too small for both GPT copies");
    ensure!(minimum_gap > 0, "zero-gap threshold must be positive");
    let saved = file.stream_position()?;
    let result = (|| {
        let length = file.seek(SeekFrom::End(0))?;
        ensure!(
            length
                >= sectors
                    .checked_mul(BLOCK)
                    .ok_or_else(|| anyhow::anyhow!("LU0 byte length overflow"))?,
            "LU0 image is short"
        );
        file.seek(SeekFrom::Start(0))?;

        let mut writes = Vec::new();
        let mut skipped = Vec::new();
        let mut run_start = 0u64;
        let mut zero_start = None;
        let mut zero_count = 0u64;
        let mut base = 0u64;
        let mut buffer = vec![0u8; (READ_SECTORS * BLOCK) as usize];

        while base < sectors {
            let count = (sectors - base).min(READ_SECTORS);
            let bytes = (count * BLOCK) as usize;
            file.read_exact(&mut buffer[..bytes])?;
            for local in 0..count {
                let lba = base + local;
                let start = (local * BLOCK) as usize;
                let block = &buffer[start..start + BLOCK as usize];
                let gpt = lba < 6 || lba >= sectors - 6;
                let all_zero = !gpt && block.iter().all(|byte| *byte == 0);
                if all_zero {
                    if zero_start.is_none() {
                        zero_start = Some(lba);
                    }
                    zero_count += 1;
                    continue;
                }
                if zero_count >= minimum_gap {
                    let gap_start = zero_start.expect("zero run has a start");
                    if run_start < gap_start {
                        push_writes(&mut writes, run_start, gap_start - run_start, sectors);
                    }
                    push_skips(&mut skipped, gap_start, zero_count, sectors);
                    run_start = gap_start + zero_count;
                }
                zero_start = None;
                zero_count = 0;
            }
            base += count;
        }
        if zero_count >= minimum_gap {
            let gap_start = zero_start.expect("zero run has a start");
            if run_start < gap_start {
                push_writes(&mut writes, run_start, gap_start - run_start, sectors);
            }
            push_skips(&mut skipped, gap_start, zero_count, sectors);
            run_start = gap_start + zero_count;
        }
        if run_start < sectors {
            push_writes(&mut writes, run_start, sectors - run_start, sectors);
        }

        let written_sectors = writes.iter().map(|(_, count)| *count).sum();
        let mut coverage = writes
            .iter()
            .map(|(start, count)| (*start, *count))
            .chain(skipped.iter().map(|range| (range.start, range.count)))
            .collect::<Vec<_>>();
        coverage.sort_unstable();
        let mut cursor = 0;
        for (start, count) in coverage {
            ensure!(
                start == cursor && count > 0,
                "sparse plan has a gap or overlap"
            );
            cursor = cursor
                .checked_add(count)
                .ok_or_else(|| anyhow::anyhow!("sparse plan overflow"))?;
        }
        ensure!(cursor == sectors, "sparse plan does not cover LU0");
        Ok(Plan {
            writes,
            skipped,
            written_sectors,
        })
    })();
    file.seek(SeekFrom::Start(saved))?;
    result
}

#[cfg(test)]
mod tests {
    use super::{scan_lun0, BLOCK};
    use std::io::Cursor;

    fn image(sectors: u64, nonzero: &[u64]) -> Vec<u8> {
        let mut data = vec![0u8; (sectors * BLOCK) as usize];
        for &lba in nonzero {
            data[(lba * BLOCK) as usize] = (lba as u8).wrapping_add(1);
        }
        data
    }

    #[test]
    fn sparse_ranges_cover_every_sector_and_keep_gpt_and_data() {
        let data = image(64, &[0, 5, 10, 20, 40, 58, 63]);
        let mut file = Cursor::new(data);
        let plan = scan_lun0(&mut file, 64, 4).unwrap();
        assert_eq!(
            plan.writes.iter().map(|(_, n)| *n).sum::<u64>(),
            plan.written_sectors
        );
        assert!(plan
            .skipped
            .iter()
            .any(|range| range.start == 21 && range.count == 19));
        assert!(plan
            .writes
            .iter()
            .any(|(start, count)| *start == 0 && *count >= 6));
        assert!(plan.writes.iter().any(|(start, count)| start + count == 64));
        let mut coverage = plan
            .writes
            .iter()
            .map(|range| (range.0, range.1))
            .chain(plan.skipped.iter().map(|range| (range.start, range.count)))
            .collect::<Vec<_>>();
        coverage.sort_unstable();
        assert_eq!(coverage.first(), Some(&(0, 6)));
        assert_eq!(coverage.iter().map(|(_, n)| *n).sum::<u64>(), 64);
    }

    #[test]
    fn short_zero_gaps_are_coalesced_into_writes() {
        let mut file = Cursor::new(image(64, &[0, 6, 8, 10, 20, 63]));
        let plan = scan_lun0(&mut file, 64, 4).unwrap();
        assert!(plan.skipped.iter().all(|range| range.start > 10));
        assert!(plan
            .writes
            .iter()
            .any(|(start, count)| *start <= 6 && start + count > 10));
    }

    #[test]
    fn truncated_or_invalid_images_fail() {
        let mut short = Cursor::new(vec![0u8; (32 * BLOCK) as usize]);
        assert!(scan_lun0(&mut short, 64, 4).is_err());
        let mut file = Cursor::new(image(64, &[0, 63]));
        assert!(scan_lun0(&mut file, 64, 0).is_err());
    }

    #[test]
    fn large_zero_gaps_reduce_selected_transfer() {
        let sectors = 4096;
        let mut file = Cursor::new(image(sectors, &[0, 100, sectors - 2, sectors - 1]));
        let plan = scan_lun0(&mut file, sectors, 256).unwrap();
        assert!(plan.written_sectors < sectors / 16);
        assert!(plan.skipped.iter().map(|range| range.count).sum::<u64>() > sectors / 2);
    }

    #[test]
    #[ignore = "SM_CHECK/BaseRelease offline QDL sparse-plan dry-run"]
    fn base_sparse_plan_qdl_dryrun() -> anyhow::Result<()> {
        use anyhow::Context;
        use std::{fs::OpenOptions, io::Write, path::PathBuf};

        let root = PathBuf::from(std::env::var_os("SM_CHECK").context("SM_CHECK is required")?);
        let tools = root.join("tools");
        let folder = root.join("BaseRelease");
        let runtime = &folder;
        let image_path = folder.join("lun0.img");
        let mut image = std::fs::File::open(&image_path)?;
        let plan = scan_lun0(&mut image, crate::UBUNTU[0], 256)?;
        let mut ranges = plan
            .writes
            .iter()
            .map(|(start, count)| (0usize, *start, *count))
            .collect::<Vec<_>>();
        ranges.extend(
            crate::chunks(&crate::UBUNTU)
                .into_iter()
                .filter(|(lun, _, _)| *lun != 0),
        );
        let plan_name = "program.xml";
        let mut xml = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(folder.join(plan_name))?;
        xml.write_all(super::super::xml_plan(&ranges).as_bytes())?;
        xml.sync_all()?;

        let programmer_hash = crate::pins::FILES
            .iter()
            .find(|(name, _)| *name == "firehose.elf")
            .map(|(_, hash)| *hash)
            .context("Firehose pin missing")?;
        crate::transport::rehearsal_selected_plan(
            &tools,
            runtime,
            &folder,
            &crate::UBUNTU,
            plan_name,
            ranges.len(),
            programmer_hash,
        )?;
        Ok(())
    }
}
