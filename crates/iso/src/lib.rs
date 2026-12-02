//! Read-only XDVDFS / GDFX filesystem reader for Xbox 360 (and plain xiso) disc images.
//!
//! The game partition sits at a layout-dependent offset (XGD2, XGD3, XGD1 or 0 for an
//! extracted xiso). Sector 32 of the partition holds the volume descriptor, which points
//! at the root directory table. Directory tables are binary trees of dirents; files are
//! contiguous runs of 2048-byte sectors relative to the partition start.

use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Sector size of the XDVDFS filesystem.
pub const SECTOR: u64 = 2048;
/// Magic at the start (and at offset 0x7EC) of the volume descriptor.
pub const MAGIC: &[u8; 20] = b"MICROSOFT*XBOX*MEDIA";
/// Sector of the volume descriptor, relative to the partition.
const DESCRIPTOR_SECTOR: u64 = 32;
/// Directory attribute bit.
pub const ATTR_DIRECTORY: u8 = 0x10;
/// Largest directory table accepted (real ones are a few sectors).
const MAX_DIR_SIZE: u32 = 64 << 20;
/// Deepest directory nesting accepted.
const MAX_DEPTH: usize = 128;
/// Streaming copy buffer size.
const COPY_BUF: usize = 1 << 20;

/// Disc layout, i.e. where the game partition starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Original Xbox disc (partition at 0x18300000).
    Xgd1,
    /// Xbox 360 XGD2 disc (partition at 0xFD90000).
    Xgd2,
    /// Xbox 360 XGD3 disc (partition at 0x2080000).
    Xgd3,
    /// Bare XDVDFS image such as an extracted xiso (partition at 0).
    Plain,
}

impl Layout {
    /// Probe order: the 360 layouts first, plain last (its offset 0 is the video
    /// partition on a full disc image).
    const PROBE: [Layout; 4] = [Layout::Xgd2, Layout::Xgd3, Layout::Xgd1, Layout::Plain];

    /// Byte offset of the game partition in the image.
    pub fn partition_offset(self) -> u64 {
        match self {
            Layout::Xgd1 => 0x1830_0000,
            Layout::Xgd2 => 0x0FD9_0000,
            Layout::Xgd3 => 0x0208_0000,
            Layout::Plain => 0,
        }
    }
}

impl fmt::Display for Layout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Layout::Xgd1 => "XGD1",
            Layout::Xgd2 => "XGD2",
            Layout::Xgd3 => "XGD3",
            Layout::Plain => "plain XDVDFS",
        })
    }
}

/// One file or directory in the image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// '/'-separated path relative to the root, case as on disc.
    pub path: String,
    /// True for directories.
    pub is_dir: bool,
    /// File size in bytes (directory table size for directories).
    pub size: u64,
    /// Start sector relative to the partition.
    pub sector: u32,
    /// Raw dirent attributes (0x10 directory, 0x01 read-only, 0x02 hidden, ...).
    pub attributes: u8,
}

/// Extraction progress, passed to the `extract_all` callback.
#[derive(Debug, Clone, Copy)]
pub struct Progress<'a> {
    /// File bytes written so far.
    pub done_bytes: u64,
    /// Total file bytes to write.
    pub total_bytes: u64,
    /// Path of the file being written.
    pub file: &'a str,
    /// Files fully written so far.
    pub files_done: usize,
    /// Total number of files.
    pub files_total: usize,
}

/// Result of `extract_all`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// Files written.
    pub files: usize,
    /// Directories created (not counting the output root).
    pub dirs: usize,
    /// File bytes written.
    pub bytes: u64,
}

trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}

/// An opened disc image. Only ever read from.
pub struct Image {
    src: Mutex<Box<dyn Source>>,
    len: u64,
    layout: Layout,
    root_sector: u32,
    root_size: u32,
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("len", &self.len)
            .field("layout", &self.layout)
            .field("root_sector", &self.root_sector)
            .field("root_size", &self.root_size)
            .finish()
    }
}

impl Image {
    /// Opens a disc image file read-only and locates its XDVDFS partition.
    pub fn open(path: &Path) -> Result<Image> {
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        Image::from_reader(file).with_context(|| format!("reading {}", path.display()))
    }

    /// Like `open`, from any seekable reader (e.g. an in-memory `Cursor`).
    pub fn from_reader<R: Read + Seek + Send + 'static>(mut reader: R) -> Result<Image> {
        let len = reader.seek(SeekFrom::End(0)).context("seeking to end of image")?;
        let mut src: Box<dyn Source> = Box::new(reader);
        for layout in Layout::PROBE {
            let pos = layout.partition_offset() + DESCRIPTOR_SECTOR * SECTOR;
            if pos + SECTOR > len {
                continue;
            }
            let mut vd = [0u8; SECTOR as usize];
            read_exact_at(&mut *src, pos, &mut vd)?;
            if &vd[..20] != MAGIC {
                continue;
            }
            let root_sector = u32::from_le_bytes(vd[20..24].try_into().unwrap());
            let root_size = u32::from_le_bytes(vd[24..28].try_into().unwrap());
            return Ok(Image { src: Mutex::new(src), len, layout, root_sector, root_size });
        }
        bail!(
            "no XDVDFS volume descriptor at any known partition offset \
             (XGD2 0xFD90000, XGD3 0x2080000, XGD1 0x18300000, plain 0): \
             not an Xbox 360 disc image?"
        )
    }

    /// Detected disc layout.
    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// Byte offset of the game partition in the image.
    pub fn partition_offset(&self) -> u64 {
        self.layout.partition_offset()
    }

    /// All files and directories, depth-first, each directory before its contents,
    /// siblings in directory-tree (in-order) order.
    pub fn entries(&self) -> Result<Vec<Entry>> {
        let mut out = Vec::new();
        let mut dirs = HashSet::new();
        self.walk(self.root_sector, self.root_size, "", 0, &mut dirs, &mut out)?;
        Ok(out)
    }

    /// Extracts everything under `out` (created if needed; existing files are
    /// overwritten). `progress` is called at the start of each file, after every copied
    /// chunk (about 1 MiB) and when the file is complete (`files_done` incremented), so
    /// callers should throttle their own output. The last call has
    /// `files_done == files_total` and `done_bytes == total_bytes`.
    pub fn extract_all(&self, out: &Path, progress: &mut dyn FnMut(&Progress)) -> Result<Summary> {
        let entries = self.entries()?;
        let files_total = entries.iter().filter(|e| !e.is_dir).count();
        let total_bytes = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
        fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;

        let mut sum = Summary { files: 0, dirs: 0, bytes: 0 };
        let mut buf = vec![0u8; COPY_BUF];
        for e in &entries {
            let dest = join(out, &e.path);
            if e.is_dir {
                fs::create_dir_all(&dest).with_context(|| format!("creating {}", dest.display()))?;
                sum.dirs += 1;
                continue;
            }
            let mut report = |done_bytes, files_done| {
                progress(&Progress { done_bytes, total_bytes, file: &e.path, files_done, files_total })
            };
            report(sum.bytes, sum.files);
            let mut w = File::create(&dest).with_context(|| format!("creating {}", dest.display()))?;
            let mut pos = self.data_offset(e)?;
            let mut left = e.size;
            while left > 0 {
                let n = left.min(buf.len() as u64) as usize;
                self.read_at(pos, &mut buf[..n]).with_context(|| format!("reading {}", e.path))?;
                w.write_all(&buf[..n]).with_context(|| format!("writing {}", dest.display()))?;
                pos += n as u64;
                left -= n as u64;
                sum.bytes += n as u64;
                report(sum.bytes, sum.files);
            }
            w.flush()?;
            sum.files += 1;
            report(sum.bytes, sum.files);
        }
        Ok(sum)
    }

    /// Reads one file's contents into memory (meant for small files such as default.xex).
    pub fn read_file(&self, entry: &Entry) -> Result<Vec<u8>> {
        ensure!(!entry.is_dir, "{} is a directory", entry.path);
        let mut v = vec![0u8; usize::try_from(entry.size)?];
        self.read_at(self.data_offset(entry)?, &mut v)?;
        Ok(v)
    }

    /// Absolute byte offset of a file's data, bounds-checked against the image length.
    fn data_offset(&self, e: &Entry) -> Result<u64> {
        let pos = self.partition_offset() + e.sector as u64 * SECTOR;
        ensure!(
            e.size == 0 || pos + e.size <= self.len,
            "{} (sector {:#x}, {} bytes) extends past the end of the image ({} bytes): truncated image?",
            e.path,
            e.sector,
            e.size,
            self.len
        );
        Ok(pos)
    }

    fn read_at(&self, pos: u64, buf: &mut [u8]) -> Result<()> {
        let mut src = self.src.lock().unwrap_or_else(|p| p.into_inner());
        read_exact_at(&mut **src, pos, buf)
    }

    fn walk(
        &self,
        sector: u32,
        size: u32,
        prefix: &str,
        depth: usize,
        dirs: &mut HashSet<u32>,
        out: &mut Vec<Entry>,
    ) -> Result<()> {
        let at = if prefix.is_empty() { "/" } else { prefix };
        if size == 0 {
            return Ok(());
        }
        ensure!(depth <= MAX_DEPTH, "directories nested deeper than {MAX_DEPTH} at {at}");
        ensure!(size <= MAX_DIR_SIZE, "directory table of {at} is {size} bytes: corrupt image?");
        ensure!(dirs.insert(sector), "directory {at} loops back to sector {sector:#x}");
        let pos = self.partition_offset() + sector as u64 * SECTOR;
        ensure!(
            pos + size as u64 <= self.len,
            "directory table of {at} (sector {sector:#x}) is past the end of the image: truncated image?"
        );
        let mut table = vec![0u8; size as usize];
        self.read_at(pos, &mut table)?;

        for d in parse_table(&table).with_context(|| format!("in directory {at}"))? {
            let path = if prefix.is_empty() { d.name.clone() } else { format!("{prefix}/{}", d.name) };
            let is_dir = d.attributes & ATTR_DIRECTORY != 0;
            out.push(Entry { path: path.clone(), is_dir, size: d.size as u64, sector: d.sector, attributes: d.attributes });
            if is_dir {
                self.walk(d.sector, d.size, &path, depth + 1, dirs, out)?;
            }
        }
        Ok(())
    }
}

fn read_exact_at(src: &mut dyn Source, pos: u64, buf: &mut [u8]) -> Result<()> {
    src.seek(SeekFrom::Start(pos))?;
    src.read_exact(buf).with_context(|| format!("reading {} bytes at {pos:#x}", buf.len()))
}

fn join(out: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(out.to_path_buf(), |p, c| p.join(c))
}

struct Dirent {
    name: String,
    sector: u32,
    size: u32,
    attributes: u8,
}

/// Walks a directory table's binary tree in order (iteratively; cycles rejected).
fn parse_table(table: &[u8]) -> Result<Vec<Dirent>> {
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    let mut stack: Vec<(Dirent, Option<usize>)> = Vec::new();
    let mut cur = Some(0usize);
    loop {
        while let Some(off) = cur {
            ensure!(visited.insert(off), "directory tree loops back to offset {off:#x}");
            match parse_dirent(table, off)? {
                Some((d, left, right)) => {
                    stack.push((d, right));
                    cur = left;
                }
                None => cur = None,
            }
        }
        let Some((d, right)) = stack.pop() else { break };
        out.push(d);
        cur = right;
    }
    Ok(out)
}

/// Parses the dirent at `off`; `None` for 0xFFFF padding. Child offsets are in bytes.
fn parse_dirent(t: &[u8], off: usize) -> Result<Option<(Dirent, Option<usize>, Option<usize>)>> {
    ensure!(off + 4 <= t.len(), "dirent offset {off:#x} is outside the {}-byte table", t.len());
    let u16_at = |o: usize| u16::from_le_bytes([t[o], t[o + 1]]);
    let (left, right) = (u16_at(off), u16_at(off + 2));
    if left == 0xFFFF && right == 0xFFFF {
        return Ok(None);
    }
    ensure!(off + 14 <= t.len(), "dirent at {off:#x} is truncated");
    let u32_at = |o: usize| u32::from_le_bytes(t[o..o + 4].try_into().unwrap());
    let name_len = t[off + 13] as usize;
    ensure!(off + 14 + name_len <= t.len(), "dirent name at {off:#x} is truncated");
    let raw = &t[off + 14..off + 14 + name_len];
    // Names are single-byte; Latin-1 keeps every byte (ASCII unchanged).
    let name: String = raw.iter().map(|&b| b as char).collect();
    validate_name(&name).with_context(|| format!("dirent at {off:#x}"))?;
    let child = |v: u16| (v != 0).then_some(v as usize * 4);
    let d = Dirent { name, sector: u32_at(off + 4), size: u32_at(off + 8), attributes: t[off + 12] };
    Ok(Some((d, child(left), child(right))))
}

/// Rejects names that could escape the output directory.
fn validate_name(name: &str) -> Result<()> {
    ensure!(!name.is_empty(), "empty file name");
    ensure!(
        name != "." && name != ".." && !name.contains(['/', '\\', '\0']),
        "unsafe file name {name:?} (path separator, NUL or dot entry)"
    );
    Ok(())
}
