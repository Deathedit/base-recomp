//! Generic checks against a real XEX: set `RECOMP_XEX` to a default.xex
//! (skipped when unset).

use sha1::{Digest, Sha1};
use xex::{PageKind, Xex};

#[test]
fn real_xex_parses() {
    let Ok(path) = std::env::var("RECOMP_XEX") else {
        eprintln!("skipping: RECOMP_XEX is not set");
        return;
    };
    let x = Xex::parse(&std::fs::read(&path).unwrap()).unwrap_or_else(|e| panic!("{path}: {e:#}"));
    let imports: usize = x.libraries.iter().map(|l| l.imports.len()).sum();
    eprintln!(
        "{path}: compression {}, encryption {}, base {:08X}, entry {:08X}, image {:#x} bytes (sha1 {:x}), \
         {} sections, {} pdata, {} libraries / {imports} imports, exec {:?}, name {:?}",
        x.compression_name(),
        x.encryption_name(),
        x.base,
        x.entry,
        x.image.len(),
        Sha1::digest(&x.image),
        x.sections.len(),
        x.pdata.len(),
        x.libraries.len(),
        x.exec,
        x.original_name,
    );
    assert_eq!(x.image.len(), x.image_size as usize);
    assert!(x.image.starts_with(b"MZ"));
    assert!(x.sections.iter().any(|s| s.is_code() && s.contains(x.entry)), "entry point outside code");
    assert!(x.pages.iter().any(|p| p.kind == PageKind::Code));
    assert!(!x.pdata.is_empty(), "no .pdata entries");
    assert!(x.libraries.iter().any(|l| l.name.eq_ignore_ascii_case("xboxkrnl.exe")));
    assert!(x.thunks().count() > 0);
}
