//! A stand-in for `generated/guest-index` with the same API: `ENTRY_POINT`,
//! `FUNCTIONS` and `IS_STUB`. The runtime links it until `xrecomp` has run
//! (the `guest` workspace dependency in the root Cargo.toml points here in
//! a fresh skeleton; xrecomp switches it to guest-index), so the workspace
//! builds and tests with no game present.
//!
//! Its "guest" is one hand-written function that exercises the runtime the
//! way recompiled code would (memory, an indirect call through the function
//! table). Extend it freely for runtime tests; keep the API identical to
//! guest-index's.

#![allow(non_snake_case)]

use abi::{GuestFunction, PpcContext, call_indirect, mem};

/// True here, false in the generated guest-index: the runtime refuses to start
/// a game on the stub (unless `RECOMP_ALLOW_STUB=1`).
pub const IS_STUB: bool = true;

/// The stub's entry point: the first word of the usual XEX code base, a
/// placeholder (a real game's entry comes from its XEX).
pub const ENTRY_POINT: u32 = 0x8200_1000;

/// The entry point: stores 0x1234 at the word r3 points to (if non-zero),
/// then calls the function at r4 (if non-zero) the way `bctrl` would, and
/// returns 0.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn sub_82001000(ctx: &mut PpcContext) {
    let p = ctx.r[3] as u32;
    if p != 0 {
        unsafe { mem::st32(p, 0x1234) };
    }
    let f = ctx.r[4] as u32;
    if f != 0 {
        ctx.ctr = f as u64;
        ctx.lr = ENTRY_POINT as u64 + 0x10;
        unsafe { call_indirect(ctx, f) };
    }
    ctx.r[3] = 0;
}

pub static FUNCTIONS: &[GuestFunction] = &[GuestFunction { addr: ENTRY_POINT, size: 0x20, func: sub_82001000 }];
