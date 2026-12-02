//! iso-extract: extract the XDVDFS filesystem of an Xbox 360 disc image.
//!
//! Usage: iso-extract <file.iso> <out_dir>

use anyhow::{Result, bail};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn mib(b: u64) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [iso, out] = args.as_slice() else {
        bail!("usage: iso-extract <file.iso> <out_dir>");
    };
    let (iso, out) = (PathBuf::from(iso), PathBuf::from(out));

    let image = iso::Image::open(&iso)?;
    eprintln!(
        "{}: {} layout, partition at {:#x}",
        iso.display(),
        image.layout(),
        image.partition_offset()
    );

    let start = Instant::now();
    let mut last: Option<Instant> = None;
    let mut stderr = std::io::stderr();
    let summary = image.extract_all(&out, &mut |p| {
        let now = Instant::now();
        if last.is_some_and(|t| now - t < Duration::from_millis(250)) && p.done_bytes < p.total_bytes {
            return;
        }
        last = Some(now);
        let pct = if p.total_bytes == 0 { 100.0 } else { p.done_bytes as f64 * 100.0 / p.total_bytes as f64 };
        let _ = write!(
            stderr,
            "\r\x1b[K{:.1}/{:.1} MiB ({pct:.1}%) [{}/{}] {}",
            mib(p.done_bytes),
            mib(p.total_bytes),
            p.files_done,
            p.files_total,
            p.file
        );
        let _ = stderr.flush();
    })?;
    let secs = start.elapsed().as_secs_f64();
    eprintln!(
        "\r\x1b[Kextracted {} files, {} dirs, {:.1} MiB in {secs:.1}s ({:.1} MiB/s) to {}",
        summary.files,
        summary.dirs,
        mib(summary.bytes),
        mib(summary.bytes) / secs.max(1e-9),
        out.display()
    );
    Ok(())
}
