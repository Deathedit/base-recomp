//! Tests across modules: the loader on the real XEX, guest code calling an
//! import through the function table, unmapped calls.

use crate::kernel::thread;
use crate::memory::{self, ld32, st32};
use crate::{heap, loader, runtime};
use abi::guest_import;
use std::sync::atomic::{AtomicU32, Ordering};

/// The real game's default.xex from `RECOMP_XEX` (tests that need it skip
/// when it's unset).
pub fn game_xex() -> Option<std::path::PathBuf> {
    match std::env::var_os("RECOMP_XEX").map(std::path::PathBuf::from) {
        Some(p) if p.is_file() => Some(p),
        Some(p) => {
            eprintln!("skipped: RECOMP_XEX={} is not a file", p.display());
            None
        }
        None => {
            eprintln!("skipped: RECOMP_XEX is not set");
            None
        }
    }
}

static HITS: AtomicU32 = AtomicU32::new(0);
static ARG: AtomicU32 = AtomicU32::new(0);

guest_import! {
    fn TestImport(ctx; a: u32) -> u32 {
        HITS.fetch_add(1, Ordering::SeqCst);
        ARG.store(ctx.r[3] as u32, Ordering::SeqCst);
        0x77
    }
}

const FAKE_THUNK: u32 = 0x82FF_FFF0;
const EMPTY_SLOT: u32 = 0x82FF_FFE0;
/// Where the test's own "guest" function goes in the function table. The
/// runtime links the real game (guest-index), so tests don't rely on the
/// guest crate's entry point behaving any particular way.
const TEST_ENTRY: u32 = 0x82FF_FE00;

/// Like guest-stub's entry: `*r3 = 0x1234` (if r3), then `bctrl` to r4 (if
/// r4), and return 0.
unsafe extern "C-unwind" fn test_entry(ctx: &mut abi::PpcContext) {
    let p = ctx.r[3] as u32;
    if p != 0 {
        unsafe { abi::mem::st32(p, 0x1234) };
    }
    let f = ctx.r[4] as u32;
    if f != 0 {
        ctx.ctr = f as u64;
        ctx.lr = TEST_ENTRY as u64 + 0x10;
        unsafe { abi::call_indirect(ctx, f) };
    }
    ctx.r[3] = 0;
}

fn install_test_entry() {
    unsafe { *abi::table_slot(TEST_ENTRY).unwrap() = Some(test_entry) };
}

#[test]
fn import_through_function_table() {
    runtime::test_init();
    unsafe { *abi::table_slot(FAKE_THUNK).unwrap() = Some(TestImport) };
    install_test_entry();
    let out = heap::alloc(4);
    let code = std::thread::Builder::new()
        .stack_size(thread::HOST_STACK_SIZE)
        .spawn(move || {
            thread::run_on_guest_context(0, |ctx| {
                thread::call_guest(ctx, TEST_ENTRY, &[out as u64, FAKE_THUNK as u64]) as u32
            })
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(code, 0, "the entry returns 0");
    assert_eq!(unsafe { ld32(out) }, 0x1234);
    assert_eq!(HITS.load(Ordering::SeqCst), 1, "the import ran once");
    assert_eq!(ARG.load(Ordering::SeqCst), out, "with the guest's r3");
}

#[test]
fn unmapped_call_is_reported() {
    runtime::test_init();
    install_test_entry();
    let r = std::thread::spawn(|| {
        thread::run_on_guest_context(0, |ctx| {
            thread::call_guest(ctx, TEST_ENTRY, &[0, EMPTY_SLOT as u64]);
            0
        })
    })
    .join();
    let err = r.expect_err("an unmapped call panics in tests");
    let msg = thread::panic_message(&*err);
    assert!(msg.contains("[unmapped]") && msg.contains("82FFFFE0"), "{msg}");
}

#[test]
fn loads_the_real_xex() {
    let Some(path) = game_xex() else { return };
    let x = xex::Xex::parse(&std::fs::read(&path).unwrap()).unwrap();
    runtime::test_init();
    let l = loader::load(&path).unwrap();
    assert_eq!(l.base, abi::TABLE_GUEST_BASE);
    assert_eq!(l.entry, x.entry);
    assert_eq!(l.stack_size, x.stack_size);
    assert_eq!(l.tls_slots, x.tls.map_or(0, |t| t.slot_count));
    let imports: usize = x.libraries.iter().map(|lib| lib.imports.len()).sum();
    assert_eq!(l.bindings.len(), imports, "one binding per import");
    unsafe {
        // The image: "MZ" at the base; the module struct.
        assert_eq!(memory::ld16(l.base), 0x4D5A);
        assert_eq!(ld32(l.module + 0x18), l.base);
        assert_eq!(ld32(l.module + 0x1C), l.entry);
        assert_eq!(ld32(l.module + 0x58), l.header);
        assert_eq!(&memory::read_bytes(l.header, 4), b"XEX2");
    }
    for b in &l.bindings {
        if b.variable {
            if let (Some(d), Some(slot)) = (b.data, b.slot) {
                assert_eq!(unsafe { ld32(slot) }, d, "{} slot", b.name);
            }
        } else if let Some(t) = b.thunk {
            if let Some(slot) = b.slot {
                assert_eq!(unsafe { ld32(slot) }, t, "{} slot holds its thunk", b.name);
            }
            assert!(abi::lookup(t).is_some(), "{} bound", b.name);
        }
    }
    let var = |n: &str| l.bindings.iter().find(|b| b.name == n).and_then(|b| b.data);
    unsafe {
        if let Some(m) = var("XexExecutableModuleHandle") {
            assert_eq!(ld32(m), l.module);
        }
        if let Some(c) = var("VdGpuClockInMHz") {
            assert_eq!(ld32(c), 500);
        }
        if let Some(tsb) = var("KeTimeStampBundle") {
            let t0 = ld32(tsb + 0x10);
            std::thread::sleep(std::time::Duration::from_millis(20));
            assert!(ld32(tsb + 0x10) > t0, "KeTimeStampBundle ticks");
        }
    }
    // RtlImageXexHeaderField: the entry point (an inline value).
    assert_eq!(loader::xex_header_field(xex::HDR_ENTRY_POINT), x.entry);
    // Calling a real import binding through the table: KeTlsAlloc.
    if let Some(t) = l.bindings.iter().find(|b| b.name == "KeTlsAlloc").and_then(|b| b.thunk) {
        let mut ctx = abi::PpcContext::default();
        unsafe { abi::call_indirect(&mut ctx, t) };
        assert!(ctx.r[3] < 64);
    }
    let _ = st32;
}
