//! Builds small synthetic XDVDFS images and checks listing and extraction.

use iso::{Entry, Image, Layout, MAGIC};
use std::fs::{self, File};
use std::io::{Cursor, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const SECTOR: usize = 2048;

enum Node {
    File { name: String, attr: u8, data: Vec<u8> },
    Dir { name: String, kids: Vec<Node> },
    /// A dirent written verbatim (for corrupt-image tests).
    Raw { name: String, attr: u8, sector: u32, size: u32 },
}

fn file(name: &str, data: Vec<u8>) -> Node {
    Node::File { name: name.into(), attr: 0x80, data }
}

fn dir(name: &str, kids: Vec<Node>) -> Node {
    Node::Dir { name: name.into(), kids }
}

/// Deterministic pseudo-random bytes.
fn bytes(seed: u32, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

fn name_of(n: &Node) -> &str {
    match n {
        Node::File { name, .. } | Node::Dir { name, .. } | Node::Raw { name, .. } => name,
    }
}

/// Image builder: descriptor at sector 32, data from sector 33.
struct Builder {
    img: Vec<u8>,
    /// Some directory table spilled over a sector boundary (needed 0xFFFF padding).
    padded: bool,
    /// Some tree node had both a left and a right child.
    both_children: bool,
}

impl Builder {
    fn alloc(&mut self, data: &[u8]) -> u32 {
        let s = (self.img.len() / SECTOR) as u32;
        self.img.extend_from_slice(data);
        self.img.resize(self.img.len().next_multiple_of(SECTOR), 0);
        s
    }

    /// Lays out a directory's contents and its table; returns (sector, size).
    fn dir(&mut self, kids: &[Node]) -> (u32, u32) {
        if kids.is_empty() {
            return (0, 0);
        }
        let mut recs: Vec<(String, u8, u32, u32)> = kids
            .iter()
            .map(|k| match k {
                Node::File { name, attr, data } => {
                    let s = if data.is_empty() { 0 } else { self.alloc(data) };
                    (name.clone(), *attr, s, data.len() as u32)
                }
                Node::Dir { name, kids } => {
                    let (s, z) = self.dir(kids);
                    (name.clone(), 0x10, s, z)
                }
                Node::Raw { name, attr, sector, size } => (name.clone(), *attr, *sector, *size),
            })
            .collect();
        recs.sort_by_key(|r| r.0.to_ascii_uppercase());

        // Balanced BST over the sorted names, laid out in pre-order (root at offset 0).
        type Links = [(Option<usize>, Option<usize>)];
        fn bst(lo: usize, hi: usize, child: &mut Links, order: &mut Vec<usize>) -> Option<usize> {
            if lo >= hi {
                return None;
            }
            let mid = (lo + hi) / 2;
            order.push(mid);
            child[mid] = (bst(lo, mid, child, order), bst(mid + 1, hi, child, order));
            Some(mid)
        }
        let mut child = vec![(None, None); recs.len()];
        let mut order = Vec::new();
        bst(0, recs.len(), &mut child, &mut order);

        let mut offs = vec![0usize; recs.len()];
        let mut pos = 0usize;
        for &i in &order {
            let len = 14 + recs[i].0.len();
            if pos / SECTOR != (pos + len - 1) / SECTOR {
                pos = pos.next_multiple_of(SECTOR);
                self.padded = true;
            }
            offs[i] = pos;
            pos = (pos + len).next_multiple_of(4);
        }
        let mut t = vec![0xFFu8; pos.next_multiple_of(SECTOR)];
        for (i, (name, attr, sector, size)) in recs.iter().enumerate() {
            let o = offs[i];
            let (l, r) = child[i];
            self.both_children |= l.is_some() && r.is_some();
            t[o..o + 2].copy_from_slice(&l.map_or(0, |c| (offs[c] / 4) as u16).to_le_bytes());
            t[o + 2..o + 4].copy_from_slice(&r.map_or(0, |c| (offs[c] / 4) as u16).to_le_bytes());
            t[o + 4..o + 8].copy_from_slice(&sector.to_le_bytes());
            t[o + 8..o + 12].copy_from_slice(&size.to_le_bytes());
            t[o + 12] = *attr;
            t[o + 13] = name.len() as u8;
            t[o + 14..o + 14 + name.len()].copy_from_slice(name.as_bytes());
        }
        (self.alloc(&t), t.len() as u32)
    }
}

/// Builds a plain XDVDFS image; returns (image, root sector).
fn build(root: &[Node]) -> (Vec<u8>, u32, Builder) {
    let mut b = Builder { img: vec![0; 33 * SECTOR], padded: false, both_children: false };
    let (rs, rz) = b.dir(root);
    let vd = &mut b.img[32 * SECTOR..33 * SECTOR];
    vd[..20].copy_from_slice(MAGIC);
    vd[20..24].copy_from_slice(&rs.to_le_bytes());
    vd[24..28].copy_from_slice(&rz.to_le_bytes());
    vd[28..36].copy_from_slice(&0x01C0_0000_0000_0000u64.to_le_bytes());
    vd[0x7EC..0x800].copy_from_slice(MAGIC);
    let img = std::mem::take(&mut b.img);
    (img, rs, b)
}

fn sample() -> Vec<Node> {
    let long = |i: u32| format!("{}{:02}.bin", "x".repeat(200), i);
    vec![
        file("default.xex", bytes(1, 5000)), // spans three sectors
        dir(
            "Media",
            vec![
                file("Intro.WMV", bytes(2, 3000)),
                dir("sub", vec![file("deep.bin", bytes(3, 10))]),
                file("aBc.TxT", b"hello".to_vec()),
            ],
        ),
        dir("EmptyDir", vec![]),
        file("zero.dat", vec![]),
        Node::File { name: "ReadMe.TXT".into(), attr: 0x21, data: b"read me\n".to_vec() },
        file("aUdio.bin", bytes(4, 2048)),
        file("Zeta.bin", bytes(5, 1)),
        file("beta.BIN", bytes(6, 4097)),
        // 200-byte names: about nine per sector, so this table needs 0xFFFF padding.
        dir("Long", (0..12).map(|i| file(&long(i), bytes(100 + i, i as usize * 7))).collect()),
    ]
}

/// Expected listing: depth-first, siblings sorted case-insensitively (tree in-order).
fn expected(nodes: &[Node], prefix: &str, out: &mut Vec<(String, bool, u64, u8)>) {
    let mut v: Vec<&Node> = nodes.iter().collect();
    v.sort_by_key(|n| name_of(n).to_ascii_uppercase());
    for n in v {
        let path = if prefix.is_empty() { name_of(n).to_string() } else { format!("{prefix}/{}", name_of(n)) };
        match n {
            Node::File { attr, data, .. } => out.push((path, false, data.len() as u64, *attr)),
            Node::Dir { kids, .. } => {
                let mut sub = Vec::new();
                expected(kids, &path, &mut sub);
                let size = if kids.is_empty() { 0 } else { u64::MAX }; // table size checked loosely
                out.push((path, true, size, 0x10));
                out.extend(sub);
            }
            Node::Raw { .. } => unreachable!(),
        }
    }
}

fn check_contents(nodes: &[Node], dir: &Path) -> usize {
    let mut n = 0;
    for node in nodes {
        let p = dir.join(name_of(node));
        match node {
            Node::File { data, .. } => {
                assert_eq!(&fs::read(&p).unwrap(), data, "{}", p.display());
                n += 1;
            }
            Node::Dir { kids, .. } => {
                assert!(p.is_dir(), "{}", p.display());
                n += 1 + check_contents(kids, &p);
            }
            Node::Raw { .. } => unreachable!(),
        }
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), nodes.len(), "extra files in {}", dir.display());
    n
}

fn tmp(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("recomp-iso-test-{}-{n}-{tag}", std::process::id()))
}

fn check_entries(entries: &[Entry], tree: &[Node]) {
    let mut want = Vec::new();
    expected(tree, "", &mut want);
    assert_eq!(entries.len(), want.len());
    for (e, (path, is_dir, size, attr)) in entries.iter().zip(&want) {
        assert_eq!((&e.path, e.is_dir, e.attributes), (path, *is_dir, *attr));
        if *size != u64::MAX {
            assert_eq!(e.size, *size, "{path}");
        } else {
            assert!(e.size > 0 && e.size % SECTOR as u64 == 0, "{path}");
        }
    }
}

/// Lists and extracts `img_path`, checking everything against `tree`.
fn check_image(img_path: &Path, tree: &[Node], layout: Layout) {
    let image = Image::open(img_path).unwrap();
    assert_eq!(image.layout(), layout);
    assert_eq!(image.partition_offset(), layout.partition_offset());
    let entries = image.entries().unwrap();
    check_entries(&entries, tree);

    let out = tmp("out");
    let mut calls = 0;
    let mut last_done = 0;
    let mut last_files = 0;
    let sum = image
        .extract_all(&out, &mut |p| {
            assert!(p.done_bytes >= last_done && p.done_bytes <= p.total_bytes);
            assert!(p.files_done <= p.files_total);
            last_files = p.files_done;
            last_done = p.done_bytes;
            calls += 1;
        })
        .unwrap();
    let files = entries.iter().filter(|e| !e.is_dir).count();
    let bytes: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    assert_eq!(sum, iso::Summary { files, dirs: entries.len() - files, bytes });
    assert_eq!((last_done, last_files), (bytes, files));
    assert!(calls >= files);
    assert_eq!(check_contents(tree, &out), entries.len());

    // Re-extracting over existing output works.
    image.extract_all(&out, &mut |_| {}).unwrap();
    fs::remove_dir_all(&out).unwrap();
}

#[test]
fn plain_list_and_extract() {
    let tree = sample();
    let (img, _, b) = build(&tree);
    assert!(b.padded, "test image should exercise 0xFFFF sector padding");
    assert!(b.both_children, "test image should have nodes with two children");
    let path = tmp("plain.iso");
    fs::write(&path, &img).unwrap();
    check_image(&path, &tree, Layout::Plain);

    let image = Image::open(&path).unwrap();
    let entries = image.entries().unwrap();
    let zero = entries.iter().find(|e| e.path == "zero.dat").unwrap();
    assert_eq!((zero.size, zero.sector), (0, 0));
    let empty = entries.iter().find(|e| e.path == "EmptyDir").unwrap();
    assert!(empty.is_dir && empty.size == 0);
    assert!(entries.iter().any(|e| e.path == "Media/sub/deep.bin"));
    let xex = entries.iter().find(|e| e.path == "default.xex").unwrap();
    assert_eq!(image.read_file(xex).unwrap(), bytes(1, 5000));
    fs::remove_file(&path).unwrap();
}

#[test]
fn in_memory_reader() {
    let tree = sample();
    let (img, _, _) = build(&tree);
    let image = Image::from_reader(Cursor::new(img)).unwrap();
    assert_eq!(image.layout(), Layout::Plain);
    check_entries(&image.entries().unwrap(), &tree);
}

fn sparse_at(offset: u64, img: &[u8], tag: &str) -> PathBuf {
    let path = tmp(tag);
    let mut f = File::create(&path).unwrap();
    f.seek(SeekFrom::Start(offset)).unwrap();
    f.write_all(img).unwrap();
    path
}

#[test]
fn xgd2_offset() {
    let tree = sample();
    let (img, _, _) = build(&tree);
    let path = sparse_at(0xFD9_0000, &img, "xgd2.iso");
    check_image(&path, &tree, Layout::Xgd2);
    fs::remove_file(&path).unwrap();
}

#[test]
fn xgd3_offset() {
    let tree = sample();
    let (img, _, _) = build(&tree);
    let path = sparse_at(0x208_0000, &img, "xgd3.iso");
    check_image(&path, &tree, Layout::Xgd3);
    fs::remove_file(&path).unwrap();
}

#[test]
fn not_an_iso() {
    for (tag, data) in [("text", b"just some text\n".repeat(10_000)), ("tiny", vec![0u8; 100])] {
        let path = tmp(tag);
        fs::write(&path, &data).unwrap();
        let err = format!("{:#}", Image::open(&path).unwrap_err());
        assert!(err.contains("no XDVDFS volume descriptor"), "{err}");
        fs::remove_file(&path).unwrap();
    }
    let err = Image::open(&tmp("missing")).unwrap_err();
    assert!(format!("{err:#}").contains("opening"));
}

#[test]
fn unsafe_names_rejected() {
    for bad in ["..", ".", "a/b", "a\\b", "nul\0x"] {
        let tree = vec![file("ok.bin", vec![1]), file(bad, vec![2]), file("zz.bin", vec![3])];
        let (img, _, _) = build(&tree);
        let image = Image::from_reader(Cursor::new(img)).unwrap();
        let err = format!("{:#}", image.entries().unwrap_err());
        assert!(err.contains("unsafe file name"), "{bad:?}: {err}");
        let out = tmp("unsafe-out");
        assert!(image.extract_all(&out, &mut |_| {}).is_err());
        assert!(!out.exists(), "nothing should be written for a bad image");
    }
    // Dots inside a name are fine.
    let tree = vec![file("a..b", vec![1])];
    let (img, _, _) = build(&tree);
    let image = Image::from_reader(Cursor::new(img)).unwrap();
    assert_eq!(image.entries().unwrap()[0].path, "a..b");
}

#[test]
fn directory_cycle_rejected() {
    let raw = |sector| vec![file("a.bin", vec![1]), Node::Raw { name: "loop".into(), attr: 0x10, sector, size: 2048 }];
    // Allocation is deterministic, so the root sector is the same in both builds.
    let (_, root, _) = build(&raw(0));
    let (img, root2, _) = build(&raw(root));
    assert_eq!(root, root2);
    let image = Image::from_reader(Cursor::new(img)).unwrap();
    let err = format!("{:#}", image.entries().unwrap_err());
    assert!(err.contains("loops back"), "{err}");
}

#[test]
fn truncated_file_rejected() {
    let tree = vec![Node::Raw { name: "big.bin".into(), attr: 0x80, sector: 40, size: 1 << 30 }];
    let (img, _, _) = build(&tree);
    let image = Image::from_reader(Cursor::new(img)).unwrap();
    assert_eq!(image.entries().unwrap().len(), 1);
    let out = tmp("trunc-out");
    let err = format!("{:#}", image.extract_all(&out, &mut |_| {}).unwrap_err());
    assert!(err.contains("past the end"), "{err}");
    let _ = fs::remove_dir_all(&out);
}
