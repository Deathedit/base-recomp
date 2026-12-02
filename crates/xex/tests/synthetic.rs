//! Synthetic XEX2 files built here (no game needed): a tiny PE image wrapped
//! with each compression type, plain and AES-encrypted, plus the error paths.

use aes::Aes128;
use aes::cipher::{BlockEncrypt, KeyInit, generic_array::GenericArray};
use sha1::{Digest, Sha1};
use xex::{HDR_ENTRY_POINT, HDR_FILE_FORMAT_INFO, HDR_IMAGE_BASE_ADDRESS, KEY_DEVKIT, KEY_RETAIL, Xex};

const BASE: u32 = 0x8200_0000;
const ENTRY: u32 = BASE + 0x1000;
const SESSION_KEY: [u8; 16] = *b"synthetic sessn!";
const SEC_OFF: usize = 0x40;
const FFI_OFF: usize = 0x200;

/// A minimal PE image: MZ, e_lfanew, "PE\0\0", a `.text` and an empty
/// `.pdata` section; the rest is a byte pattern with a zero gap at 0x2000.
fn pe_image(size: usize) -> Vec<u8> {
    let mut img: Vec<u8> = (0..size).map(|i| (i * 7 + i / 251) as u8).collect();
    img[..0x1000].fill(0);
    img[0x2000..0x3000].fill(0);
    img[0..2].copy_from_slice(b"MZ");
    let lfanew = 0x80usize;
    img[0x3C..0x40].copy_from_slice(&(lfanew as u32).to_le_bytes());
    img[lfanew..lfanew + 4].copy_from_slice(b"PE\0\0");
    img[lfanew + 4..lfanew + 6].copy_from_slice(&0x01F2u16.to_le_bytes());
    img[lfanew + 6..lfanew + 8].copy_from_slice(&2u16.to_le_bytes());
    let opt_size = 0xE0usize;
    img[lfanew + 20..lfanew + 22].copy_from_slice(&(opt_size as u16).to_le_bytes());
    img[lfanew + 24..lfanew + 26].copy_from_slice(&0x10Bu16.to_le_bytes());
    let sec0 = lfanew + 24 + opt_size;
    for (i, (name, vsize, rva, chars)) in
        [(b".text\0\0\0", 0x1000u32, 0x1000u32, 0x6000_0020u32), (b".pdata\0\0", 0, 0x2000, 0x4000_0040)]
            .into_iter()
            .enumerate()
    {
        let s = sec0 + i * 40;
        img[s..s + 8].copy_from_slice(name);
        img[s + 8..s + 12].copy_from_slice(&vsize.to_le_bytes());
        img[s + 12..s + 16].copy_from_slice(&rva.to_le_bytes());
        img[s + 16..s + 20].copy_from_slice(&vsize.to_le_bytes());
        img[s + 36..s + 40].copy_from_slice(&chars.to_le_bytes());
    }
    img
}

#[derive(Clone)]
enum Comp {
    None,
    /// (data size, zero size) pairs covering the image.
    Basic(Vec<(usize, usize)>),
    /// LZX uncompressed blocks: window size, chunks (frames) per XEX block.
    Lzx { window: u32, chunks_per_block: usize },
}

fn cbc_encrypt(key: &[u8; 16], data: &mut [u8]) {
    let c = Aes128::new(GenericArray::from_slice(key));
    let mut iv = [0u8; 16];
    for chunk in data.chunks_exact_mut(16) {
        for (b, v) in chunk.iter_mut().zip(iv.iter()) {
            *b ^= v;
        }
        c.encrypt_block(GenericArray::from_mut_slice(chunk));
        iv.copy_from_slice(chunk);
    }
}

/// MSB-first bit writer into little-endian 16-bit words (the LZX bitstream).
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u16,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: u32, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = self.acc << 1 | (v >> i & 1) as u16;
            self.n += 1;
            if self.n == 16 {
                self.out.extend(self.acc.to_le_bytes());
                (self.acc, self.n) = (0, 0);
            }
        }
    }
    /// Pads to the next 16-bit boundary (a whole word when already aligned).
    fn align(&mut self) {
        self.put(0, 16 - self.n);
    }
}

/// One LZX chunk holding a single uncompressed block for one output frame.
fn lzx_chunk(frame: &[u8], first: bool) -> Vec<u8> {
    let mut b = Bits::default();
    if first {
        b.put(0, 1); // no E8 translation
    }
    b.put(3, 3); // uncompressed block
    b.put(frame.len() as u32, 24);
    b.align();
    let mut out = b.out;
    for r in [1u32, 1, 1] {
        out.extend(r.to_le_bytes());
    }
    out.extend_from_slice(frame);
    if frame.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// The XEX2 normal-compression payload: blocks of chunks, each block led by
/// the next block's size and SHA-1. Returns (payload, first block size, hash).
fn lzx_payload(image: &[u8], chunks_per_block: usize) -> (Vec<u8>, u32, [u8; 20]) {
    let chunks: Vec<Vec<u8>> =
        image.chunks(0x8000).enumerate().map(|(i, f)| lzx_chunk(f, i == 0)).collect();
    let bodies: Vec<Vec<u8>> = chunks
        .chunks(chunks_per_block)
        .map(|cs| {
            let mut body = Vec::new();
            for c in cs {
                body.extend((c.len() as u16).to_be_bytes());
                body.extend(c);
            }
            body.extend([0, 0]);
            body
        })
        .collect();
    let mut next = (0u32, [0u8; 20]);
    let mut blocks = Vec::new();
    for body in bodies.iter().rev() {
        let mut block = next.0.to_be_bytes().to_vec();
        block.extend(next.1);
        block.extend(body);
        next = (block.len() as u32, Sha1::digest(&block).into());
        blocks.push(block);
    }
    (blocks.into_iter().rev().flatten().collect(), next.0, next.1)
}

/// A XEX2 file wrapping `image`; `key` is the master key (retail/devkit)
/// to encrypt with, or None for an unencrypted file.
fn build(image: &[u8], comp: &Comp, key: Option<[u8; 16]>) -> Vec<u8> {
    let (comp_id, mut ffi_tail, mut payload) = match comp {
        Comp::None => (0u16, Vec::new(), image.to_vec()),
        Comp::Basic(blocks) => {
            let (mut tail, mut payload, mut at) = (Vec::new(), Vec::new(), 0);
            for &(data, zero) in blocks {
                tail.extend((data as u32).to_be_bytes());
                tail.extend((zero as u32).to_be_bytes());
                payload.extend_from_slice(&image[at..at + data]);
                assert!(image[at + data..at + data + zero].iter().all(|&b| b == 0));
                at += data + zero;
            }
            assert_eq!(at, image.len());
            (1, tail, payload)
        }
        Comp::Lzx { window, chunks_per_block } => {
            let (payload, size, hash) = lzx_payload(image, *chunks_per_block);
            let mut tail = window.to_be_bytes().to_vec();
            tail.extend(size.to_be_bytes());
            tail.extend(hash);
            (2, tail, payload)
        }
    };
    payload.resize(payload.len().next_multiple_of(16), 0);
    let mut session_field = SESSION_KEY;
    if let Some(master) = key {
        cbc_encrypt(&SESSION_KEY, &mut payload);
        Aes128::new(GenericArray::from_slice(&master))
            .encrypt_block(GenericArray::from_mut_slice(&mut session_field));
    }

    let mut ffi = ((8 + ffi_tail.len()) as u32).to_be_bytes().to_vec();
    ffi.extend((key.is_some() as u16).to_be_bytes());
    ffi.extend(comp_id.to_be_bytes());
    ffi.append(&mut ffi_tail);
    let pe_off = (FFI_OFF + ffi.len()).next_multiple_of(0x100);

    let mut f = vec![0u8; pe_off];
    let put32 = |f: &mut Vec<u8>, o: usize, v: u32| f[o..o + 4].copy_from_slice(&v.to_be_bytes());
    f[0..4].copy_from_slice(b"XEX2");
    put32(&mut f, 4, 1); // title module
    put32(&mut f, 8, pe_off as u32);
    put32(&mut f, 16, SEC_OFF as u32);
    let opts = [(HDR_FILE_FORMAT_INFO, FFI_OFF as u32), (HDR_ENTRY_POINT, ENTRY), (HDR_IMAGE_BASE_ADDRESS, BASE)];
    put32(&mut f, 20, opts.len() as u32);
    for (i, (k, v)) in opts.into_iter().enumerate() {
        put32(&mut f, 24 + i * 8, k);
        put32(&mut f, 28 + i * 8, v);
    }
    // Security info: one page descriptor covering the image as code.
    put32(&mut f, SEC_OFF, 0x184 + 24);
    put32(&mut f, SEC_OFF + 4, image.len() as u32);
    put32(&mut f, SEC_OFF + 0x110, BASE);
    f[SEC_OFF + 0x150..SEC_OFF + 0x160].copy_from_slice(&session_field);
    put32(&mut f, SEC_OFF + 0x180, 1);
    put32(&mut f, SEC_OFF + 0x184, (image.len().div_ceil(0x10000) as u32) << 4 | 1);
    f[FFI_OFF..FFI_OFF + ffi.len()].copy_from_slice(&ffi);
    f.extend(payload);
    f
}

/// Parses `file` and checks it reproduces `image` with the expected metadata.
fn check(file: &[u8], image: &[u8], compression: &str, key_used: &str) -> Xex {
    let x = Xex::parse(file).unwrap_or_else(|e| panic!("{e:#}"));
    assert_eq!(x.image, image, "image bytes differ");
    assert_eq!((x.base, x.entry, x.image_size as usize), (BASE, ENTRY, image.len()));
    assert_eq!(x.compression_name(), compression);
    assert_eq!(x.key_used, key_used);
    assert_eq!(x.encrypted, key_used != "none");
    let names: Vec<&str> = x.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, [".text", ".pdata"]);
    assert!(x.sections[0].is_code() && x.sections[0].contains(ENTRY));
    assert!(x.pdata.is_empty());
    assert_eq!(x.code_ranges(), [(BASE, image.len().next_multiple_of(0x10000) as u32)]);
    x
}

fn err(file: &[u8]) -> String {
    match Xex::parse(file) {
        Ok(_) => panic!("parse unexpectedly succeeded"),
        Err(e) => format!("{e:#}"),
    }
}

fn basic() -> Comp {
    Comp::Basic(vec![(0x2000, 0x1000), (0x1D000, 0)])
}
const LZX: Comp = Comp::Lzx { window: 0x1_0000, chunks_per_block: 2 };
/// Image size for LZX: three frames, the last one short and odd-sized.
const LZX_SIZE: usize = 0x14001;

#[test]
fn none_unencrypted() {
    let img = pe_image(0x20000);
    let x = check(&build(&img, &Comp::None, None), &img, "none", "none");
    assert_eq!((x.encryption_name(), x.lzx_window), ("none", None));
}

#[test]
fn basic_unencrypted() {
    let img = pe_image(0x20000);
    check(&build(&img, &basic(), None), &img, "basic", "none");
}

#[test]
fn basic_retail_key() {
    let img = pe_image(0x20000);
    let x = check(&build(&img, &basic(), Some(KEY_RETAIL)), &img, "basic", "retail");
    assert_eq!(x.encryption_name(), "AES (retail key)");
}

#[test]
fn basic_devkit_key_fallback() {
    let img = pe_image(0x20000);
    let x = check(&build(&img, &basic(), Some(KEY_DEVKIT)), &img, "basic", "devkit");
    assert_eq!(x.encryption_name(), "AES (devkit key)");
}

#[test]
fn none_devkit_key_fallback() {
    let img = pe_image(0x20000);
    check(&build(&img, &Comp::None, Some(KEY_DEVKIT)), &img, "none", "devkit");
}

#[test]
fn lzx_unencrypted() {
    let img = pe_image(LZX_SIZE);
    let x = check(&build(&img, &LZX, None), &img, "normal (LZX)", "none");
    assert_eq!(x.lzx_window, Some(0x1_0000));
}

#[test]
fn lzx_single_block() {
    let img = pe_image(0x20000);
    let comp = Comp::Lzx { window: 0x8000, chunks_per_block: 16 };
    check(&build(&img, &comp, None), &img, "normal (LZX)", "none");
}

#[test]
fn lzx_retail_key() {
    let img = pe_image(LZX_SIZE);
    check(&build(&img, &LZX, Some(KEY_RETAIL)), &img, "normal (LZX)", "retail");
}

#[test]
fn lzx_devkit_key_fallback() {
    let img = pe_image(LZX_SIZE);
    let x = check(&build(&img, &LZX, Some(KEY_DEVKIT)), &img, "normal (LZX)", "devkit");
    assert_eq!(x.encryption_name(), "AES (devkit key)");
}

#[test]
fn lzx_bad_window() {
    let img = pe_image(LZX_SIZE);
    let e = err(&build(&img, &Comp::Lzx { window: 0x3000, chunks_per_block: 2 }, None));
    assert!(e.contains("LZX window size 0x3000 is not a power of two"), "{e}");
}

#[test]
fn lzx_corrupt_block() {
    let img = pe_image(LZX_SIZE);
    let mut f = build(&img, &LZX, None);
    let n = f.len();
    f[n - 0x100] ^= 1;
    let e = err(&f);
    assert!(e.contains("SHA-1 mismatch"), "{e}");
}

#[test]
fn wrong_key_names_both_causes() {
    let img = pe_image(LZX_SIZE);
    let e = err(&build(&img, &LZX, Some(*b"neither of those")));
    assert!(e.contains("retail key: LZX block 0: SHA-1 mismatch"), "{e}");
    assert!(e.contains("devkit key: LZX block 0: SHA-1 mismatch"), "{e}");
    let img = pe_image(0x20000);
    let e = err(&build(&img, &basic(), Some(*b"neither of those")));
    assert!(e.contains("retail key: the image has no MZ/PE header"), "{e}");
    assert!(e.contains("devkit key: the image has no MZ/PE header"), "{e}");
}

#[test]
fn xex1_rejected() {
    let mut f = build(&pe_image(0x20000), &Comp::None, None);
    for magic in [b"XEX1", b"XEX%", b"XEX-", b"XEX?"] {
        f[0..4].copy_from_slice(magic);
        assert_eq!(err(&f), "XEX1 (pre-release) executables are not supported; only XEX2");
    }
    f[0..4].copy_from_slice(b"MZ\x90\0");
    assert!(err(&f).starts_with("not a XEX2 file"));
}

#[test]
fn patch_rejected() {
    let patch = "this is a title update / patch XEX (xexp); point at the base default.xex";
    let f = build(&pe_image(0x20000), &Comp::None, None);
    for flag in [0x10u8, 0x20, 0x40] {
        let mut g = f.clone();
        g[7] |= flag;
        assert_eq!(err(&g), patch);
    }
    let mut g = f.clone();
    g[FFI_OFF + 7] = 3; // delta compression
    assert_eq!(err(&g), patch);
}

#[test]
fn unknown_compression_and_encryption_named() {
    let f = build(&pe_image(0x20000), &Comp::None, None);
    let mut g = f.clone();
    g[FFI_OFF + 7] = 9;
    assert_eq!(err(&g), "unsupported compression type 9");
    let mut g = f.clone();
    g[FFI_OFF + 5] = 7;
    assert_eq!(err(&g), "unsupported encryption type 7");
}

#[test]
fn truncated_files_error_without_panic() {
    let cases = [
        (pe_image(0x20000), basic(), Some(KEY_DEVKIT)),
        (pe_image(LZX_SIZE), LZX, None),
        (pe_image(LZX_SIZE), LZX, Some(KEY_DEVKIT)),
        (pe_image(0x20000), Comp::None, None),
    ];
    for (img, comp, key) in cases {
        let f = build(&img, &comp, key);
        let none = matches!(comp, Comp::None);
        for len in (0..0x400).chain((0x400..f.len()).step_by(0x3FF)) {
            let r = Xex::parse(&f[..len]);
            // Uncompressed images zero-fill a short payload; past the PE
            // header that still parses.
            if !none || len <= 0x300 {
                assert!(r.is_err(), "length {len:#x} parsed");
            }
        }
    }
    assert!(err(&build(&pe_image(0x20000), &Comp::None, None)[..0x30]).contains("out of bounds"));
}

#[test]
fn corrupt_bytes_never_panic() {
    for (img, comp, key) in [(pe_image(LZX_SIZE), LZX, Some(KEY_DEVKIT)), (pe_image(0x20000), basic(), None)] {
        let f = build(&img, &comp, key);
        for i in (0..0x400).chain((0x400..f.len()).step_by(0x101)) {
            for v in [0x00, 0xFF, f[i] ^ 0x80] {
                let mut g = f.clone();
                g[i] = v;
                let _ = Xex::parse(&g);
            }
        }
    }
}
