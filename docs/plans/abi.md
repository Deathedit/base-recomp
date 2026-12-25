# The ABI contract (frozen)

The recompiler (`xrecomp`, generated code) and the runtime (the per-game binary) meet only here. Layout changes
go through the coordinator. The recompiler stream may add helper *functions* in
`crates/abi/src/{int,cr,fpu,vmx,sj}.rs`.

## Guest functions
- Every guest function: `#[unsafe(no_mangle)] pub unsafe extern "C-unwind" fn sub_8XXXXXXX(ctx: &mut abi::PpcContext)`
  (8 upper-case hex digits). `abi::GuestFn` is that type.
- Hooks: an address listed in `config/hooks.toml` is emitted as `orig_sub_8XXXXXXX`. The runtime
  defines `sub_8XXXXXXX` (same signature, `#[unsafe(no_mangle)]`) and may call the original through an
  `unsafe extern "C-unwind" { fn orig_sub_8XXXXXXX(ctx: &mut PpcContext); }` declaration.
  A missing or duplicate hook is a link error, on purpose (Rust has no weak symbols).
- Cross-shard direct calls: `unsafe extern "C-unwind" { fn sub_X(ctx: &mut PpcContext); }` blocks,
  resolved by lld at the final link. Shards depend only on `abi`.
- `bl X`: `ctx.lr = <return address>; sub_X(ctx);`. LR is always maintained (hooks and backtraces
  use it).
- **Registers in locals** (`register_locals`, `crates/recomp/src/locals.rs`; default `leaf`): a
  function may keep the registers it uses in Rust locals, loaded from `ctx` on entry and stored back
  before every call and return. The contract above holds at every call and return; *between* them
  `ctx` is stale, so a fault's register dump, back chain, sampling and thread dumps show registers as
  of the last call or return. Use `--register-locals off` when you need exact registers mid-function.

## Imports
- Import thunks are **not** emitted as functions. A `bl` to a thunk becomes
  `abi::call_indirect(ctx, 0x8XXXXXXX) // Name`.
- The runtime puts each import's implementation (`abi::guest_import!`), or a logging stub, into the
  function table at the thunk address, from `xex::Xex::thunks()`. Data imports: the runtime writes
  the variable's guest address into the import's `slot`.

## Function table / indirect calls
- `abi::FUNC_TABLE_BASE` (host) = `GUEST_BASE + 4 GiB`; one `Option<GuestFn>` per guest word of
  `[TABLE_GUEST_BASE, +TABLE_SPAN)` (0x82000000 + 0x01000000 by default; a title whose image lies
  elsewhere or is larger needs these changed by the coordinator first). Zero means unmapped.
- `abi::call_indirect(ctx, target)`: a table lookup, else `abi::unmapped_call` (the runtime installs
  the handler with `abi::set_unmapped_handler`).
- The runtime fills the table from the guest crate's `FUNCTIONS`, then the import thunks.

## Guest crate API (`generated/guest-index`, generated; `generated/guest-stub`, hand-written)
```rust
pub const ENTRY_POINT: u32;
pub static FUNCTIONS: &[abi::GuestFunction];   // sorted by addr; every emitted function (keeps them linked)
```
The runtime depends on it as `guest = { package = "guest-stub" | "guest-index", path = ... }`.
`guest-stub` lets the runtime build and run its tests before anything is generated.

## Memory
- `abi::GUEST_BASE = 0x1_0000_0000` (const). The runtime reserves `[GUEST_BASE, FUNC_TABLE_BASE + FUNC_TABLE_SIZE)`
  at that fixed address, or exits.
- `abi::mem::{ld8,ld16,ld32,ld64,st*,ldf32,ldf64,stf32,stf64,ldv,stv,host,ptr}`: big-endian, and
  u32 effective addresses wrap.

## Registers (`abi::PpcContext`, repr(C, align 64))
`r[u64;32], lr, ctr, xer{so,ov,ca}, cr[CrField{lt,gt,eq,so};8], fpscr, reserve_addr, reserve_val,
msr, host (runtime's per-thread pointer), spare[5], f[f64;32], v[V128;128]`.
- `V128` is byte-reversed relative to guest memory: host lane i of N = guest element N-1-i.
- FPU: the runtime sets DAZ|FTZ per guest thread and never changes the host rounding mode.

## setjmp / longjmp
- `abi::guest_longjmp(buf, val) -> !` unwinds with an `abi::LongJmp { buf, val }` payload.
- A function containing a setjmp site runs its body inside `catch_unwind`. On a `LongJmp` whose
  `buf` matches, it restores the context snapshot taken at setjmp, sets r3 = max(val,1), and
  re-enters at the label after the call (the recompiler owns the details; helpers in `abi::sj`).
- Hence `panic = "unwind"` everywhere, and `extern "C-unwind"` on every guest function.

## Imports as Rust
```rust
abi::guest_import! { pub fn NtClose(handle: u32) -> u32 { ... } }
abi::guest_import! { pub fn KeDelayExecutionThread(ctx; mode: u32, alertable: bool, timeout: u32) -> u32 { ... } }
```
Integer args come in r3..r10, then the stack (`r1+0x50+8*(i-8)`); floats in f1..f13. Results go to
r3 (u: zero-extended, i: sign-extended) or f1.

## Recompiler inputs (`config/`)
- `game.toml`: written by `recomp-init`, edited by hand. `xex`, `out`, `shard_insns`,
  `big_function_insns`, `invalid_instructions`, `functions` (extent overrides), `switch_overrides`,
  `[helpers]` (checked against pattern matches each run), `[setjmp]`, and `[title]` (`name`,
  `title_id`, `xex` file name, `runtime_binary` (the runtime binary's and its log's name; recomp-init renames the Cargo binary to match), `target_fps` (default 30, read by
  the overlay)), and `[video]` (`width`/`height`, default 1280x720; `RECOMP_VIDEO_MODE=WxH` overrides).
- `hooks.toml`: guest addresses the runtime overrides (owned by the runtime stream).
- `switch_tables.toml`: jump tables found by the analysis (generated; overrides go in `game.toml`).
