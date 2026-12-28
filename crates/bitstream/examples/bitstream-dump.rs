//! Prints a summary of an AC3 / E-AC3 / DTS(-HD) / ADTS elementary stream.
//!
//! Usage: bitstream-dump <file> [--units N] [--changes]
//!   --units N   also list the first N access units with their frame headers
//!   --changes   list every parameter change between consecutive units

use anyhow::{Context, Result, bail};
use bitstream::{CrcStatus, describe_header, scan};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mut path = None;
    let mut list_units = 0usize;
    let mut changes = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--units" => {
                list_units = args
                    .next()
                    .context("--units needs a number")?
                    .parse()
                    .context("--units needs a number")?;
            }
            "--changes" => changes = true,
            "-h" | "--help" => {
                println!("usage: bitstream-dump <file> [--units N] [--changes]");
                return Ok(());
            }
            _ if path.is_none() => path = Some(a),
            _ => bail!("unexpected argument {a}"),
        }
    }
    let path = path.context("usage: bitstream-dump <file> [--units N] [--changes]")?;
    let data = std::fs::read(&path).with_context(|| format!("reading {path}"))?;
    let index = scan(&data).with_context(|| format!("scanning {path}"))?;

    println!("file:         {path}");
    print!("{}", index.summary());

    let changes_list = index.param_changes();
    println!("param changes: {}", changes_list.len());
    if changes {
        for c in &changes_list {
            let diffs: Vec<String> = c.diffs.iter().map(|d| d.to_string()).collect();
            println!("  unit {}: {}", c.unit, diffs.join(", "));
        }
    }
    for u in index.crc_errors().iter().take(20) {
        let unit = &index.units[*u];
        println!(
            "  CRC error: unit {u} at byte {} (t = {:.3} s)",
            unit.offset,
            unit.start_sample as f64 / unit.sample_rate as f64
        );
    }
    for (i, unit) in index.units.iter().enumerate().take(list_units) {
        println!(
            "unit {i}: offset={} size={} samples={} start={}",
            unit.offset, unit.size, unit.samples, unit.start_sample
        );
        for f in index.unit_frames(i) {
            let crc = match f.crc {
                CrcStatus::Ok => "ok",
                CrcStatus::Mismatch => "BAD",
                CrcStatus::NotPresent => "none",
                CrcStatus::Unchecked => "unchecked",
            };
            println!("    [crc {crc}] {}", describe_header(&f.header, f.size));
        }
    }
    Ok(())
}
