//! XEX2 (Xbox 360 executable) loader.
//!
//! `Xex::parse` reads the headers, decrypts (AES-128-CBC, retail key, then
//! devkit key) and decompresses (none, basic, or normal/LZX via `lzxd`) the
//! PE image, and parses what the recompiler and runtime need: entry point,
//! base, import libraries bound to export names by ordinal, PE sections,
//! `.pdata`, TLS, page kinds, exec info.
//!
//! XEX1 (pre-release) files and title update / patch XEXes (delta
//! compression or patch module flags) are rejected with a clear error;
//! malformed or truncated input gives an error, never a panic.

use aes::Aes128;
use aes::cipher::{BlockDecrypt, KeyInit, generic_array::GenericArray};
use anyhow::{Context, Result, anyhow, bail, ensure};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;

pub mod xdbf;

include!(concat!(env!("OUT_DIR"), "/exports.rs"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    Function,
    Variable,
}

#[derive(Clone, Copy, Debug)]
pub struct Export {
    pub ordinal: u16,
    pub name: &'static str,
    pub kind: ExportKind,
}

/// The export of `module` ("xboxkrnl.exe" / "xam.xex") with this ordinal.
pub fn lookup_export(module: &str, ordinal: u16) -> Option<&'static Export> {
    let table = match module.to_ascii_lowercase().as_str() {
        "xboxkrnl.exe" => XBOXKRNL,
        "xam.xex" => XAM,
        _ => return None,
    };
    table.iter().find(|e| e.ordinal == ordinal)
}

pub const KEY_RETAIL: [u8; 16] = [
    0x20, 0xB1, 0x85, 0xA5, 0x9D, 0x28, 0xFD, 0xC3, 0x40, 0x58, 0x3F, 0xBB, 0x08, 0x96, 0xBF, 0x91,
];
pub const KEY_DEVKIT: [u8; 16] = [0; 16];

// Optional header keys.
pub const HDR_RESOURCE_INFO: u32 = 0x0000_02FF;
pub const HDR_FILE_FORMAT_INFO: u32 = 0x0000_03FF;
pub const HDR_ENTRY_POINT: u32 = 0x0001_0100;
pub const HDR_IMAGE_BASE_ADDRESS: u32 = 0x0001_0201;
pub const HDR_IMPORT_LIBRARIES: u32 = 0x0001_03FF;
pub const HDR_ORIGINAL_PE_NAME: u32 = 0x0001_83FF;
pub const HDR_STATIC_LIBRARIES: u32 = 0x0002_00FF;
pub const HDR_TLS_INFO: u32 = 0x0002_0104;
pub const HDR_DEFAULT_STACK_SIZE: u32 = 0x0002_0200;
pub const HDR_DEFAULT_HEAP_SIZE: u32 = 0x0002_0401;
pub const HDR_SYSTEM_FLAGS: u32 = 0x0003_0000;
pub const HDR_EXECUTION_INFO: u32 = 0x0004_0006;

#[inline]
pub fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(b[o..o + 4].try_into().unwrap())
}
#[inline]
pub fn be16(b: &[u8], o: usize) -> u16 {
    u16::from_be_bytes(b[o..o + 2].try_into().unwrap())
}
#[inline]
fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageKind {
    Code,
    Data,
    ReadOnly,
    Other(u8),
}

#[derive(Clone, Debug)]
pub struct PageRange {
    /// Guest address.
    pub start: u32,
    pub size: u32,
    pub kind: PageKind,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    /// Guest address.
    pub addr: u32,
    pub size: u32,
    pub characteristics: u32,
}

impl Section {
    pub fn is_code(&self) -> bool {
        self.characteristics & 0x2000_0020 != 0
    }
    pub fn contains(&self, a: u32) -> bool {
        a >= self.addr && a - self.addr < self.size
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Pdata {
    pub begin: u32,
    /// Function length in bytes.
    pub size: u32,
    pub prolog_insns: u32,
    pub flag_32bit: bool,
    pub exception: bool,
}

#[derive(Clone, Debug)]
pub struct Import {
    pub ordinal: u16,
    /// From Xenia's tables; None for an ordinal they don't list.
    pub name: Option<&'static str>,
    pub kind: Option<ExportKind>,
    /// Address of the type-0 record: the import's variable slot (for a data
    /// import the loader writes the variable's guest address here; for a
    /// function, the thunk address).
    pub slot: Option<u32>,
    /// Address of the type-1 record: the 16-byte thunk code callers `bl` to.
    pub thunk: Option<u32>,
}

impl Import {
    pub fn display_name(&self) -> String {
        match self.name {
            Some(n) => n.to_string(),
            None => format!("Ordinal_{:04X}", self.ordinal),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ImportLibrary {
    pub name: String,
    pub version: u32,
    pub version_min: u32,
    pub imports: Vec<Import>,
}

#[derive(Clone, Copy, Debug)]
pub struct TlsInfo {
    pub slot_count: u32,
    pub raw_data_address: u32,
    pub data_size: u32,
    pub raw_data_size: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ExecInfo {
    pub media_id: u32,
    pub version: u32,
    pub base_version: u32,
    pub title_id: u32,
    pub platform: u8,
    pub executable_type: u8,
    pub disc_number: u8,
    pub disc_count: u8,
    pub savegame_id: u32,
}

#[derive(Clone, Debug)]
pub struct StaticLibrary {
    pub name: String,
    pub major: u16,
    pub minor: u16,
    pub build: u16,
    pub qfe: u16,
}

pub struct Xex {
    /// The raw XEX header (file bytes before the image), for
    /// `RtlImageXexHeaderField` and the module struct.
    pub header: Vec<u8>,
    pub module_flags: u32,
    /// Optional headers: key -> inline value or file offset of its data.
    pub opt: BTreeMap<u32, u32>,
    pub base: u32,
    pub entry: u32,
    pub image_size: u32,
    pub image_flags: u32,
    pub export_table: u32,
    pub stack_size: u32,
    pub heap_size: u32,
    pub system_flags: u32,
    /// Key that decrypted the image: "retail", "devkit" or "none".
    pub key_used: &'static str,
    /// Whether the payload is AES-encrypted.
    pub encrypted: bool,
    /// File format compression: 0 none, 1 basic, 2 normal (LZX).
    pub compression: u16,
    /// LZX window size (normal compression only).
    pub lzx_window: Option<u32>,
    /// The decrypted, decompressed image, mapped at `base`.
    pub image: Vec<u8>,
    pub pages: Vec<PageRange>,
    pub sections: Vec<Section>,
    pub pdata: Vec<Pdata>,
    pub libraries: Vec<ImportLibrary>,
    pub static_libraries: Vec<StaticLibrary>,
    pub tls: Option<TlsInfo>,
    pub exec: Option<ExecInfo>,
    pub original_name: Option<String>,
}

/// `len` bytes of `b` at `off`, or a bounds error instead of a panic.
fn slice(b: &[u8], off: usize, len: usize) -> Result<&[u8]> {
    off.checked_add(len).and_then(|end| b.get(off..end)).with_context(|| {
        format!("out of bounds: {len:#x} bytes at offset {off:#x} of a {:#x}-byte buffer", b.len())
    })
}
fn rd32(b: &[u8], o: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(slice(b, o, 4)?.try_into().unwrap()))
}
fn rd16(b: &[u8], o: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(slice(b, o, 2)?.try_into().unwrap()))
}
fn rd32le(b: &[u8], o: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(slice(b, o, 4)?.try_into().unwrap()))
}
fn rd16le(b: &[u8], o: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(slice(b, o, 2)?.try_into().unwrap()))
}

/// Module flags marking a title update / patch (MODULE_PATCH, PATCH_FULL,
/// PATCH_DELTA).
pub const MODULE_PATCH_MASK: u32 = 0x10 | 0x20 | 0x40;
/// Optional header present in delta patches.
pub const HDR_DELTA_PATCH_DESCRIPTOR: u32 = 0x0000_05FF;
const PATCH_ERR: &str = "this is a title update / patch XEX (xexp); point at the base default.xex";
/// Upper bound on the image size (the console has 512 MiB).
const MAX_IMAGE_SIZE: u32 = 0x2000_0000;
/// LZX output frame size.
const LZX_FRAME: usize = 0x8000;

fn aes_ecb_decrypt_block(key: &[u8; 16], block: &mut [u8; 16]) {
    let c = Aes128::new(GenericArray::from_slice(key));
    c.decrypt_block(GenericArray::from_mut_slice(block));
}

/// AES-128-CBC decryption with a running IV (continues across calls).
struct CbcDec {
    c: Aes128,
    iv: [u8; 16],
}

impl CbcDec {
    fn new(key: &[u8; 16]) -> Self {
        CbcDec { c: Aes128::new(GenericArray::from_slice(key)), iv: [0; 16] }
    }
    fn decrypt(&mut self, data: &mut [u8]) {
        for chunk in data.chunks_exact_mut(16) {
            let ct: [u8; 16] = chunk.try_into().unwrap();
            self.c.decrypt_block(GenericArray::from_mut_slice(chunk));
            for (b, v) in chunk.iter_mut().zip(self.iv.iter()) {
                *b ^= v;
            }
            self.iv = ct;
        }
    }
}

/// True if `img` starts with "MZ" and has "PE\0\0" at `e_lfanew`.
fn looks_like_pe(img: &[u8]) -> bool {
    img.starts_with(b"MZ")
        && rd32le(img, 0x3C).is_ok_and(|l| slice(img, l as usize, 4).is_ok_and(|s| s == b"PE\0\0"))
}

fn lzx_window_size(w: u32) -> Result<lzxd::WindowSize> {
    use lzxd::WindowSize::*;
    Ok(match w {
        0x8000 => KB32,
        0x1_0000 => KB64,
        0x2_0000 => KB128,
        0x4_0000 => KB256,
        0x8_0000 => KB512,
        0x10_0000 => MB1,
        0x20_0000 => MB2,
        _ => bail!("LZX window size {w:#x} is not a power of two between 32 KiB and 2 MiB"),
    })
}

/// Normal (LZX) compression, after Xenia's `ReadImageCompressed`: the
/// (decrypted) payload is a chain of blocks, each starting with the next
/// block's size and SHA-1 and holding u16-BE-sized chunks up to a zero size;
/// each chunk is one LZX frame of up to 32 KiB of output.
fn lzx_decompress(payload: &[u8], window: u32, first: (usize, [u8; 20]), image_size: usize) -> Result<Vec<u8>> {
    let ws = lzx_window_size(window)?;
    let mut chunks: Vec<&[u8]> = Vec::new();
    let (mut block, mut off, mut idx) = (first, 0usize, 0usize);
    while block.0 != 0 {
        let (size, hash) = block;
        let data = slice(payload, off, size).with_context(|| {
            format!("LZX block {idx} ({size:#x} bytes at payload offset {off:#x}) runs past the end of the file")
        })?;
        ensure!(size >= 24, "LZX block {idx} is too small ({size} bytes)");
        ensure!(
            Sha1::digest(data).as_slice() == hash,
            "LZX block {idx}: SHA-1 mismatch (wrong key or corrupt file)"
        );
        block = (rd32(data, 0)? as usize, data[4..24].try_into().unwrap());
        let mut p = 24;
        loop {
            let n = rd16(data, p).with_context(|| format!("LZX block {idx}: chunk list runs past the block end"))?;
            p += 2;
            if n == 0 {
                break;
            }
            chunks.push(
                slice(data, p, n as usize).with_context(|| format!("LZX block {idx}: chunk runs past the block end"))?,
            );
            p += n as usize;
        }
        off += size;
        idx += 1;
    }
    let mut out = Vec::with_capacity(image_size);
    let mut lzx = lzxd::Lzxd::new(ws);
    for (i, chunk) in chunks.iter().enumerate() {
        let want = (image_size - out.len()).min(LZX_FRAME);
        if want == 0 {
            break;
        }
        // lzxd may panic on garbage (e.g. a wrong key); treat that as an error.
        let frame = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            lzx.decompress_next(chunk, want).map(|f| f.to_vec())
        }))
        .map_err(|_| anyhow!("LZX decoder panicked in frame {i}"))?
        .map_err(|e| anyhow!("LZX decompression failed in frame {i}: {e}"))?;
        ensure!(frame.len() == want, "LZX frame {i} decoded {:#x} bytes, expected {want:#x}", frame.len());
        out.extend_from_slice(&frame);
    }
    ensure!(out.len() == image_size, "LZX stream ends after {:#x} of {image_size:#x} image bytes", out.len());
    Ok(out)
}

/// Rejects anything but XEX2 with a message naming what it is.
fn check_magic(file: &[u8]) -> Result<()> {
    match file.get(0..4) {
        Some(b"XEX2") => Ok(()),
        Some(b"XEX1" | b"XEX0" | b"XEX%" | b"XEX-" | b"XEX?") => {
            bail!("XEX1 (pre-release) executables are not supported; only XEX2")
        }
        Some(m) => bail!("not a XEX2 file (magic {m:02X?})"),
        None => bail!("not a XEX2 file (only {} bytes)", file.len()),
    }
}

impl Xex {
    /// Parses a XEX2 file: headers, decryption, decompression, PE sections,
    /// `.pdata`, imports, TLS, exec info. Never panics on malformed input.
    pub fn parse(file: &[u8]) -> Result<Xex> {
        check_magic(file)?;
        let hdr = |o: usize| rd32(file, o).context("XEX header truncated");
        let module_flags = hdr(4)?;
        ensure!(module_flags & MODULE_PATCH_MASK == 0, PATCH_ERR);
        let pe_off = hdr(8)? as usize;
        let sec_off = hdr(16)? as usize;
        let count = hdr(20)? as usize;
        let mut opt = BTreeMap::new();
        for i in 0..count {
            let o = 24 + i * 8;
            opt.insert(hdr(o)?, hdr(o + 4)?);
        }
        let get = |k: u32| opt.get(&k).copied();
        ensure!(get(HDR_DELTA_PATCH_DESCRIPTOR).is_none(), PATCH_ERR);
        let header = slice(file, 0, pe_off).context("XEX header: image offset past the end of the file")?.to_vec();
        let payload = &file[pe_off..];

        let sec = |o: usize| rd32(file, sec_off.saturating_add(o)).context("XEX security info truncated");
        let image_size = sec(4)?;
        ensure!(image_size <= MAX_IMAGE_SIZE, "image size {image_size:#x} is too large");
        let image_flags = sec(0x10C)?;
        let load_addr = sec(0x110)?;
        let session_key: [u8; 16] = slice(file, sec_off.saturating_add(0x150), 16)
            .context("XEX security info truncated")?
            .try_into()
            .unwrap();
        let export_table = sec(0x160)?;
        let page_count = sec(0x180)? as usize;

        let base = get(HDR_IMAGE_BASE_ADDRESS).unwrap_or(load_addr);
        let entry = get(HDR_ENTRY_POINT).context("no entry point header")?;

        // Pages: 64 KiB unless the 4 KiB page flag is set.
        let page_size: u32 = if image_flags & 0x1000_0000 != 0 { 0x1000 } else { 0x10000 };
        let mut pages = Vec::new();
        let mut addr = base;
        for i in 0..page_count {
            let info = sec(0x184 + i * 24)?;
            let n = info >> 4;
            let kind = match info & 0xF {
                1 => PageKind::Code,
                2 => PageKind::Data,
                3 => PageKind::ReadOnly,
                k => PageKind::Other(k as u8),
            };
            let size = n.wrapping_mul(page_size);
            pages.push(PageRange { start: addr, size, kind });
            addr = addr.wrapping_add(size);
        }

        let ffi_off = get(HDR_FILE_FORMAT_INFO).context("no file format info header")? as usize;
        let ffi_size = rd32(file, ffi_off).context("file format info truncated")? as usize;
        let ffi = slice(file, ffi_off, ffi_size.max(8)).context("file format info truncated")?;
        let encryption = rd16(ffi, 4)?;
        let compression = rd16(ffi, 6)?;
        match compression {
            0..=2 => {}
            3 => bail!(PATCH_ERR),
            c => bail!("unsupported compression type {c}"),
        }
        ensure!(encryption <= 1, "unsupported encryption type {encryption}");
        let lzx = if compression == 2 {
            let c = || "LZX compression header truncated";
            let window = rd32(ffi, 8).context(c())?;
            let size = rd32(ffi, 12).context(c())? as usize;
            let hash: [u8; 20] = slice(ffi, 16, 20).context(c())?.try_into().unwrap();
            Some((window, size, hash))
        } else {
            None
        };

        let decompress = |key: Option<&[u8; 16]>| -> Result<Vec<u8>> {
            let mut dec = key.map(CbcDec::new);
            match compression {
                0 => {
                    let mut img = vec![0u8; image_size as usize];
                    let n = payload.len().min(img.len());
                    img[..n].copy_from_slice(&payload[..n]);
                    if let Some(d) = dec.as_mut() {
                        d.decrypt(&mut img[..n & !15]);
                    }
                    Ok(img)
                }
                1 => {
                    let mut img = vec![0u8; image_size as usize];
                    let (mut src, mut dst) = (0usize, 0usize);
                    for i in 0..(ffi_size.saturating_sub(8)) / 8 {
                        let data_size = rd32(ffi, 8 + i * 8)? as usize;
                        let zero_size = rd32(ffi, 12 + i * 8)? as usize;
                        let mut data = slice(payload, src, data_size)
                            .with_context(|| format!("basic block {i} runs past the end of the file"))?
                            .to_vec();
                        ensure!(
                            dst.saturating_add(data_size).saturating_add(zero_size) <= img.len(),
                            "basic block {i} runs past the image end"
                        );
                        if let Some(d) = dec.as_mut() {
                            d.decrypt(&mut data);
                        }
                        img[dst..dst + data_size].copy_from_slice(&data);
                        src += data_size;
                        dst += data_size + zero_size;
                    }
                    Ok(img)
                }
                _ => {
                    let (window, size, hash) = lzx.unwrap();
                    let mut data = payload.to_vec();
                    if let Some(d) = dec.as_mut() {
                        let n = data.len() & !15;
                        d.decrypt(&mut data[..n]);
                    }
                    lzx_decompress(&data, window, (size, hash), image_size as usize)
                }
            }
        };

        let (image, key_used) = if encryption == 0 {
            let img = decompress(None)?;
            ensure!(looks_like_pe(&img), "the image has no MZ/PE header");
            (img, "none")
        } else {
            let mut found = None;
            let mut errs = Vec::new();
            for (name, key) in [("retail", KEY_RETAIL), ("devkit", KEY_DEVKIT)] {
                let mut k = session_key;
                aes_ecb_decrypt_block(&key, &mut k);
                match decompress(Some(&k)) {
                    Ok(img) if looks_like_pe(&img) => {
                        found = Some((img, name));
                        break;
                    }
                    Ok(_) => errs.push(format!("{name} key: the image has no MZ/PE header")),
                    Err(e) => errs.push(format!("{name} key: {e:#}")),
                }
            }
            found.with_context(|| format!("can't decrypt the image ({})", errs.join("; ")))?
        };

        let mut x = Xex {
            header,
            module_flags,
            opt: opt.clone(),
            base,
            entry,
            image_size,
            image_flags,
            export_table,
            stack_size: get(HDR_DEFAULT_STACK_SIZE).unwrap_or(0x40000),
            heap_size: get(HDR_DEFAULT_HEAP_SIZE).unwrap_or(0),
            system_flags: get(HDR_SYSTEM_FLAGS).unwrap_or(0),
            key_used,
            encrypted: encryption != 0,
            compression,
            lzx_window: lzx.map(|l| l.0),
            image,
            pages,
            sections: Vec::new(),
            pdata: Vec::new(),
            libraries: Vec::new(),
            static_libraries: Vec::new(),
            tls: None,
            exec: None,
            original_name: None,
        };
        x.parse_pe().context("PE image")?;
        x.parse_imports(file).context("import libraries header")?;
        if let Some(o) = get(HDR_TLS_INFO) {
            let r = |i: usize| rd32(file, (o as usize).saturating_add(i)).context("TLS info header truncated");
            x.tls = Some(TlsInfo { slot_count: r(0)?, raw_data_address: r(4)?, data_size: r(8)?, raw_data_size: r(12)? });
        }
        if let Some(o) = get(HDR_EXECUTION_INFO) {
            let e = slice(file, o as usize, 24).context("execution info header truncated")?;
            x.exec = Some(ExecInfo {
                media_id: be32(e, 0),
                version: be32(e, 4),
                base_version: be32(e, 8),
                title_id: be32(e, 12),
                platform: e[16],
                executable_type: e[17],
                disc_number: e[18],
                disc_count: e[19],
                savegame_id: be32(e, 20),
            });
        }
        if let Some(o) = get(HDR_ORIGINAL_PE_NAME) {
            let o = o as usize;
            let n = rd32(file, o).context("original PE name header truncated")? as usize;
            let s = slice(file, o + 4, n.saturating_sub(4)).context("original PE name header truncated")?;
            let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
            x.original_name = Some(String::from_utf8_lossy(&s[..end]).into_owned());
        }
        if let Some(o) = get(HDR_STATIC_LIBRARIES) {
            let o = o as usize;
            let c = || "static libraries header truncated";
            let n = (rd32(file, o).context(c())? as usize).saturating_sub(4) / 16;
            for i in 0..n {
                let e = slice(file, o + 4 + i * 16, 16).context(c())?;
                let end = e[..8].iter().position(|&c| c == 0).unwrap_or(8);
                x.static_libraries.push(StaticLibrary {
                    name: String::from_utf8_lossy(&e[..end]).into_owned(),
                    major: be16(e, 8),
                    minor: be16(e, 10),
                    build: be16(e, 12),
                    qfe: be16(e, 14) & 0xFF,
                });
            }
        }
        Ok(x)
    }

    /// Human-readable compression type: "none", "basic", "normal (LZX)",
    /// "delta" or "unknown".
    pub fn compression_name(&self) -> &'static str {
        match self.compression {
            0 => "none",
            1 => "basic",
            2 => "normal (LZX)",
            3 => "delta",
            _ => "unknown",
        }
    }

    /// Human-readable encryption: "none", "AES (retail key)" or
    /// "AES (devkit key)".
    pub fn encryption_name(&self) -> &'static str {
        match self.key_used {
            "retail" => "AES (retail key)",
            "devkit" => "AES (devkit key)",
            _ => "none",
        }
    }

    fn parse_pe(&mut self) -> Result<()> {
        let img = &self.image;
        let lfanew = rd32le(img, 0x3C)? as usize;
        ensure!(slice(img, lfanew, 4)? == b"PE\0\0", "no PE header");
        let nsec = rd16le(img, lfanew + 6)? as usize;
        let opt_size = rd16le(img, lfanew + 20)? as usize;
        let sec0 = lfanew + 24 + opt_size;
        for i in 0..nsec {
            let s = slice(img, sec0 + i * 40, 40).context("section table truncated")?;
            let end = s[..8].iter().position(|&c| c == 0).unwrap_or(8);
            let (vsize, rva, rawsize) = (le32(s, 8), le32(s, 12), le32(s, 16));
            self.sections.push(Section {
                name: String::from_utf8_lossy(&s[..end]).into_owned(),
                addr: self.base.wrapping_add(rva),
                size: vsize.max(rawsize),
                characteristics: le32(s, 36),
            });
        }
        if let Some(p) = self.sections.iter().find(|s| s.name == ".pdata") {
            let off = p.addr.wrapping_sub(self.base) as usize;
            let n = (p.size as usize / 8).min(img.len().saturating_sub(off) / 8);
            for i in 0..n {
                let begin = be32(img, off + i * 8);
                let d = be32(img, off + i * 8 + 4);
                if begin == 0 {
                    break;
                }
                self.pdata.push(Pdata {
                    begin,
                    size: ((d >> 8) & 0x3F_FFFF) * 4,
                    prolog_insns: d & 0xFF,
                    flag_32bit: d >> 30 & 1 != 0,
                    exception: d >> 31 != 0,
                });
            }
        }
        Ok(())
    }

    fn parse_imports(&mut self, file: &[u8]) -> Result<()> {
        let Some(&o) = self.opt.get(&HDR_IMPORT_LIBRARIES) else { return Ok(()) };
        let o = o as usize;
        let str_size = rd32(file, o + 4)? as usize;
        let nlib = rd32(file, o + 8)? as usize;
        let strings: Vec<String> = slice(file, o + 12, str_size)?
            .split(|&c| c == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        let mut p = o + 12 + str_size;
        for _ in 0..nlib {
            let size = rd32(file, p)? as usize;
            let version = rd32(file, p + 0x1C)?;
            let version_min = rd32(file, p + 0x20)?;
            let name_idx = rd16(file, p + 0x24)? as usize;
            let nrec = rd16(file, p + 0x26)? as usize;
            let name = strings.get(name_idx).cloned().unwrap_or_default();
            let mut by_ord: BTreeMap<u16, Import> = BTreeMap::new();
            for r in 0..nrec {
                let rec = rd32(file, p + 0x28 + r * 4)?;
                let v = self.read32(rec).with_context(|| format!("import record {rec:#x}"))?;
                let ordinal = (v & 0xFFFF) as u16;
                let exp = lookup_export(&name, ordinal);
                let e = by_ord.entry(ordinal).or_insert_with(|| Import {
                    ordinal,
                    name: exp.map(|e| e.name),
                    kind: exp.map(|e| e.kind),
                    slot: None,
                    thunk: None,
                });
                match v >> 24 {
                    0 => e.slot = Some(rec),
                    1 => e.thunk = Some(rec),
                    t => bail!("import record {rec:#x}: type {t}"),
                }
            }
            self.libraries.push(ImportLibrary {
                name,
                version,
                version_min,
                imports: by_ord.into_values().collect(),
            });
            p = p.saturating_add(size);
        }
        Ok(())
    }

    /// A big-endian word of the image at a guest address.
    pub fn read32(&self, addr: u32) -> Option<u32> {
        let off = addr.checked_sub(self.base)? as usize;
        self.image.get(off..off.checked_add(4)?).map(|b| be32(b, 0))
    }

    pub fn contains(&self, addr: u32) -> bool {
        addr >= self.base && ((addr - self.base) as usize) < self.image.len()
    }

    /// Bytes of the image from a guest address.
    pub fn bytes_at(&self, addr: u32, len: usize) -> Option<&[u8]> {
        let off = addr.checked_sub(self.base)? as usize;
        self.image.get(off..off.checked_add(len)?)
    }

    /// Guest ranges of executable code (from the page descriptors).
    pub fn code_ranges(&self) -> Vec<(u32, u32)> {
        let mut v: Vec<(u32, u32)> = Vec::new();
        for p in self.pages.iter().filter(|p| p.kind == PageKind::Code) {
            match v.last_mut() {
                Some(last) if last.0 + last.1 == p.start => last.1 += p.size,
                _ => v.push((p.start, p.size)),
            }
        }
        v
    }

    /// The value (inline) or file offset of an optional header.
    pub fn opt_header(&self, key: u32) -> Option<u32> {
        self.opt.get(&key).copied()
    }

    /// Every function import with a thunk: (thunk address, library, import).
    pub fn thunks(&self) -> impl Iterator<Item = (u32, &ImportLibrary, &Import)> {
        self.libraries
            .iter()
            .flat_map(|l| l.imports.iter().filter_map(move |i| i.thunk.map(|t| (t, l, i))))
    }
}
