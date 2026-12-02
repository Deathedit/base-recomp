//! Per-game fixes. Empty in the skeleton: add the fixes your game needs here.
//!
//! `install()` runs once at startup, after the function table is filled and
//! before the guest's entry point. `RECOMP_NO_GAME_FIXES=1` skips it, which
//! is the quickest way to check whether a bug comes from a fix.
//!
//! There are two ways to change what a guest function does:
//!
//! 1. **A function-table slot swap** (here, no recompile needed). Point the
//!    table's slot for the guest address at a host function with
//!    [`override_slot`], keeping the original so the replacement can call
//!    it. Only calls that go through the table see the swap: indirect calls
//!    (`bctrl`, virtual methods, callbacks), thread entry points and calls
//!    from the runtime. Direct `bl` calls between recompiled functions are
//!    linked statically and keep calling the original. Typical use: a
//!    vtable method or a per-frame callback.
//!
//!    ```ignore
//!    const SOME_CALLBACK: u32 = 0x8200_0000; // the guest address
//!    static SOME_CALLBACK_ORIG: OnceLock<abi::GuestFn> = OnceLock::new();
//!
//!    pub fn install() {
//!        if std::env::var_os("RECOMP_NO_GAME_FIXES").is_some() { return; }
//!        override_slot(SOME_CALLBACK, &SOME_CALLBACK_ORIG, some_callback);
//!    }
//!
//!    unsafe extern "C-unwind" fn some_callback(ctx: &mut PpcContext) {
//!        let orig = *SOME_CALLBACK_ORIG.get().unwrap();
//!        // ... adjust ctx.r[3..] or guest memory, then:
//!        unsafe { orig(ctx) };
//!    }
//!    ```
//!
//! 2. **A recompiler hook** (every call, direct ones included). Add the
//!    address to `config/hooks.toml` and re-run `xrecomp`: the recompiler
//!    then emits the original as `orig_sub_XXXXXXXX` and expects the
//!    runtime to define `sub_XXXXXXXX` (`#[unsafe(no_mangle)] pub unsafe
//!    extern "C-unwind" fn sub_XXXXXXXX(ctx: &mut PpcContext)`), which may
//!    call `orig_sub_XXXXXXXX` through an `unsafe extern "C-unwind"` block.
//!    Use this when direct callers must see the change, or for functions
//!    that must be replaced outright (busy-wait loops, hardware probes).
//!
//! Keep each fix small, documented (what the console does differently and
//! why the host needs the fix), and logged once with `tracing::info!`.

use std::sync::OnceLock;

/// Installs the game's fixes. Called once by the runtime at startup.
pub fn install() {
    if std::env::var_os("RECOMP_NO_GAME_FIXES").is_some() {
        tracing::info!("[game] RECOMP_NO_GAME_FIXES: no game fixes");
        return;
    }
    // override_slot(ADDR, &ADDR_ORIG, replacement);
}

/// Points the function table's slot for `addr` at `f`, keeping the old
/// function in `orig` (so `f` can call it).
#[allow(dead_code)]
pub fn override_slot(addr: u32, orig: &'static OnceLock<abi::GuestFn>, f: abi::GuestFn) {
    let Some(slot) = abi::table_slot(addr) else { return };
    let Some(old) = (unsafe { *slot }) else {
        tracing::warn!("[game] {addr:08X}: no guest function to override");
        return;
    };
    if orig.set(old).is_ok() {
        unsafe { *slot = Some(f) };
    }
}
