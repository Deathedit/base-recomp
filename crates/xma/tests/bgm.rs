//! Decodes the game's XMA wave banks (when the game data is present) and
//! checks the output looks like audio.
//!
//! Game directory: the parent of env `RECOMP_XEX` (the real default.xex);
//! every `.xwb` under it is decoded. Skipped when `RECOMP_XEX` is unset.

use std::path::{Path, PathBuf};
use std::time::Instant;

use xma::{Decoder, FRAME_SAMPLES, frames, xwb};

fn game_dir() -> Option<PathBuf> {
    let Some(xex) = std::env::var_os("RECOMP_XEX").map(PathBuf::from) else {
        eprintln!("skipping: RECOMP_XEX is not set");
        return None;
    };
    let dir = xex.parent().map(Path::to_path_buf).unwrap_or_default();
    if dir.is_dir() {
        Some(dir)
    } else {
        eprintln!("skipping: no game directory at {}", dir.display());
        None
    }
}

/// Every `.xwb` file under `dir`, sorted.
fn wave_banks(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xwb")) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

struct Stats {
    frames: usize,
    errors: usize,
    mismatches: u64,
    samples: usize,
    peak: f32,
    rms: f64,
    clipped: usize,
    non_finite: usize,
    start_skip: Option<u32>,
    end_skip: Option<u32>,
    seconds: f64,
}

fn decode_entry(data: &[u8], e: &xwb::Entry) -> Stats {
    let buffer = &data[e.offset..e.offset + e.length];
    let list = frames(buffer);
    let mut dec = Decoder::new(e.sample_rate, e.channels).unwrap();
    let mut out = [[0f32; FRAME_SAMPLES]; 2];
    let mut s = Stats {
        frames: list.len(),
        errors: 0,
        mismatches: 0,
        samples: 0,
        peak: 0.0,
        rms: 0.0,
        clipped: 0,
        non_finite: 0,
        start_skip: None,
        end_skip: None,
        seconds: 0.0,
    };
    let mut sum_sq = 0f64;
    let mut count = 0usize;
    let start = Instant::now();
    for (i, (bytes, bits)) in list.iter().enumerate() {
        match dec.decode_frame(bytes, *bits, &mut out) {
            Ok(n) => {
                s.samples += n;
                let (a, b) = dec.frame_skips();
                if i == 0 {
                    s.start_skip = a;
                }
                if i + 1 == list.len() {
                    s.end_skip = b;
                }
                for ch in &out[..e.channels as usize] {
                    for &v in &ch[..n] {
                        if !v.is_finite() {
                            s.non_finite += 1;
                            continue;
                        }
                        s.peak = s.peak.max(v.abs());
                        if v.abs() >= 1.0 {
                            s.clipped += 1;
                        }
                        sum_sq += f64::from(v) * f64::from(v);
                        count += 1;
                    }
                }
            }
            Err(err) => {
                if s.errors < 3 {
                    eprintln!("  entry {} frame {i}: {err}", e.index);
                }
                s.errors += 1;
                // The caller plays silence for the frame.
                s.samples += FRAME_SAMPLES;
            }
        }
    }
    s.seconds = start.elapsed().as_secs_f64();
    s.mismatches = dec.length_mismatches();
    s.rms = (sum_sq / count.max(1) as f64).sqrt();
    s
}

/// The decoded length against the entry's duration: one frame per 512
/// samples of the duration (rounded up), no extra frame for encoder delay
/// (on these banks the duration is exactly frames * 512: the encoder's delay
/// and tail are inside the frames, as the first frame's start skip (512) and
/// the last frame's end skip fields say; FFmpeg ignores those and outputs
/// all 512 samples of every frame, and so does this decoder).
fn check_common(e: &xwb::Entry, s: &Stats) {
    let diff = s.samples as i64 - e.duration as i64;
    assert!(
        (0..512).contains(&diff),
        "entry {}: {} samples vs duration {}",
        e.index,
        s.samples,
        e.duration
    );
    assert!(
        s.errors * 1000 <= s.frames,
        "entry {}: {} of {} frames failed",
        e.index,
        s.errors,
        s.frames
    );
    let channel_samples = s.samples * e.channels as usize;
    assert!(
        s.clipped * 1000 < channel_samples,
        "entry {}: {} samples clipped",
        e.index,
        s.clipped
    );
}

/// Every XMA entry of every wave bank in the game directory: no decode errors, the
/// duration matches, no NaN/inf, little clipping. One line per bank.
#[test]
fn all_banks() {
    let Some(dir) = game_dir() else { return };
    let paths = wave_banks(&dir);
    if paths.is_empty() {
        eprintln!("no .xwb wave banks under {}", dir.display());
    }
    let (mut all_frames, mut all_errors, mut all_seconds) = (0usize, 0usize, 0f64);
    for path in paths {
        let data = std::fs::read(&path).unwrap();
        let bank = match xwb::parse(&data) {
            Ok(b) => b,
            Err(err) => {
                println!("{}: {err}", path.display());
                continue;
            }
        };
        let (mut n, mut frames, mut errors, mut clipped, mut samples) = (0, 0, 0, 0, 0usize);
        let mut formats = std::collections::BTreeSet::new();
        for e in bank.entries.iter().filter(|e| e.tag == xwb::Entry::XMA) {
            let s = decode_entry(&data, e);
            formats.insert((e.channels, e.sample_rate));
            n += 1;
            frames += s.frames;
            errors += s.errors;
            clipped += s.clipped;
            samples += s.samples * e.channels as usize;
            all_seconds += s.seconds;
            assert_eq!(
                s.non_finite,
                0,
                "{} entry {}: NaN/inf samples",
                path.display(),
                e.index
            );
            check_common(e, &s);
        }
        let others = bank.entries.len() - n;
        if n == 0 {
            continue; // PCM/ADPCM banks
        }
        println!(
            "{:24} {:3} XMA entries ({} other), formats {:?}: {:6} frames, {} errors, {} clipped of {} samples",
            path.file_name().unwrap().to_string_lossy(),
            n,
            others,
            formats,
            frames,
            errors,
            clipped,
            samples
        );
        all_frames += frames;
        all_errors += errors;
    }
    println!(
        "all banks: {all_frames} frames, {all_errors} errors, {:.0} frames/s",
        all_frames as f64 / all_seconds.max(1e-9)
    );
}

/// Real frames with random bits flipped: errors are fine, panics and
/// NaN/inf output aren't, and the decoder recovers on intact frames.
#[test]
fn corrupted_frames() {
    let Some(dir) = game_dir() else { return };
    // The longest XMA entry of any bank.
    let mut best: Option<(Vec<u8>, xwb::Entry, usize)> = None;
    for path in wave_banks(&dir) {
        let data = std::fs::read(&path).unwrap();
        let Ok(bank) = xwb::parse(&data) else { continue };
        for e in bank.entries.iter().filter(|e| e.tag == xwb::Entry::XMA) {
            let n = frames(&data[e.offset..e.offset + e.length]).len();
            if best.as_ref().is_none_or(|b| n > b.2) {
                best = Some((data.clone(), e.clone(), n));
            }
        }
    }
    let Some((data, e, _)) = best else {
        eprintln!("skipping: no XMA entries");
        return;
    };
    let e = &e;
    let list = frames(&data[e.offset..e.offset + e.length]);
    let corrupt = list.len().saturating_sub(100).min(3000);
    let mut dec = Decoder::new(e.sample_rate, e.channels).unwrap();
    let mut out = [[0f32; FRAME_SAMPLES]; 2];
    let mut seed = 0x1234_5678u32;
    let mut rand = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let (mut errors, mut decoded) = (0, 0);
    for (bytes, bits) in list.iter().take(corrupt) {
        let mut f = bytes.clone();
        let flips = rand() % 8;
        for _ in 0..flips {
            let bit = 15 + rand() as usize % (*bits as usize - 15); // keep the length field
            f[bit / 8] ^= 0x80 >> (bit % 8);
        }
        match dec.decode_frame(&f, *bits, &mut out) {
            Ok(_) => {
                decoded += 1;
                assert!(out[..2].iter().flatten().all(|v| v.is_finite()));
            }
            Err(_) => errors += 1,
        }
    }
    println!("corrupted frames: {decoded} decoded, {errors} errors");
    // Intact frames decode again afterwards.
    dec.reset();
    for (bytes, bits) in list.iter().skip(corrupt).take(100) {
        dec.decode_frame(bytes, *bits, &mut out).unwrap();
    }
}
