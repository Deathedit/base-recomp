//! recomp-init <game_dir | file.iso | default.xex> [options]
//!
//! Sets up a new game in the skeleton:
//! - with an ISO: lists it and (after confirmation, or `--yes`) extracts it
//!   to `game/` (`--extract-to DIR`);
//! - finds `default.xex` and prints what an agent needs to plan the work:
//!   title id and name, XEX format, compression, encryption, base, entry,
//!   image size, import libraries, .pdata count;
//! - runs the analysis to find the save/restore helpers and setjmp/longjmp,
//!   and writes `config/game.toml` (`--config PATH`) with TODOs for anything
//!   it couldn't find;
//! - names the runtime binary (`--binary NAME`, default the title's
//!   initials): `runtime_binary` in the config, and the Cargo binary in
//!   crates/runtime/Cargo.toml renamed to match (its log is NAME.log);
//! - prints a size summary (code bytes, functions, instructions, imports)
//!   and the next commands.
//!
//! `recomp-init --set-binary NAME` renames the runtime binary of a project
//! that's already set up (the config's `runtime_binary` and the Cargo
//! binary), with no XEX.
//!
//! Options:
//!   --binary NAME       the runtime binary's name (lowercase letters, digits,
//!                       - or _; default the title's initials, else "game")
//!   --config PATH       where to write the config (default config/game.toml)
//!   --extract-to DIR    where an ISO is extracted (default game)
//!   --yes, -y           don't ask before extracting
//!   --force             overwrite a config/game.toml that isn't the template
//!   --dry-run           print everything, write nothing (no extraction either)
//!   --template          print the empty config/game.toml template and exit

use analyse::{Analysis, HelperKind};
use anyhow::{Context, Result, bail};
use std::fmt::Write as _;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The first line of the committed template: a config starting with it may
/// be overwritten without `--force`.
const TEMPLATE_MARK: &str = "# config/game.toml: TEMPLATE";

struct Args {
    input: PathBuf,
    binary: Option<String>,
    set_binary: Option<String>,
    config: PathBuf,
    extract_to: PathBuf,
    yes: bool,
    force: bool,
    dry_run: bool,
}

fn usage() -> String {
    include_str!("recomp-init.rs")
        .lines()
        .take_while(|l| l.starts_with("//!"))
        .map(|l| l.trim_start_matches("//! ").trim_start_matches("//!"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_args() -> Result<Args> {
    let mut input = None;
    let mut a = Args {
        input: PathBuf::new(),
        binary: None,
        set_binary: None,
        config: PathBuf::from("config/game.toml"),
        extract_to: PathBuf::from("game"),
        yes: false,
        force: false,
        dry_run: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--binary" => a.binary = Some(it.next().context("--binary needs a name")?),
            "--set-binary" => a.set_binary = Some(it.next().context("--set-binary needs a name")?),
            "--config" => a.config = it.next().context("--config needs a path")?.into(),
            "--extract-to" => a.extract_to = it.next().context("--extract-to needs a directory")?.into(),
            "--yes" | "-y" => a.yes = true,
            "--force" => a.force = true,
            "--dry-run" => a.dry_run = true,
            "--template" => {
                print!("{}", render_config(None));
                std::process::exit(0);
            }
            "-h" | "--help" => {
                println!("{}", usage());
                std::process::exit(0);
            }
            s if s.starts_with('-') => bail!("unknown option {s}\n\n{}", usage()),
            s if input.is_none() => input = Some(PathBuf::from(s)),
            s => bail!("unexpected argument {s}"),
        }
    }
    if a.set_binary.is_some() {
        return Ok(a);
    }
    a.input = input.with_context(usage)?;
    Ok(a)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("recomp-init: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = parse_args()?;
    if let Some(name) = &args.set_binary {
        return set_binary(&args.config, name, args.dry_run);
    }
    let xex_path = locate_input(&args)?;
    println!("XEX: {}", xex_path.display());
    let file = std::fs::read(&xex_path).with_context(|| format!("reading {}", xex_path.display()))?;
    let x = xex::Xex::parse(&file).with_context(|| format!("parsing {}", xex_path.display()))?;
    let mut info = Info::gather(&x);
    info.runtime_binary = match &args.binary {
        Some(n) => n.clone(),
        None => default_binary(info.title_name.as_deref()),
    };
    check_binary_name(&info.runtime_binary)?;
    info.print(&x);

    eprintln!("\nanalysing (functions, helpers, setjmp)...");
    let t0 = Instant::now();
    let an = match Analysis::run(&x, &analyse::Config::default()) {
        Ok(a) => Some(a),
        Err(e) => {
            eprintln!("analysis failed: {e:#}\n(the helpers and setjmp are left as TODO)");
            None
        }
    };
    if an.is_some() {
        eprintln!("analysis took {:.1?}", t0.elapsed());
    }
    let found = Found::from_analysis(an.as_ref());
    found.print();

    // The config.
    let xex_rel = config_path_for(&xex_path);
    let text = render_config(Some(&Filled { info: &info, found: &found, xex: xex_rel.clone() }));
    if args.dry_run {
        println!("\n--dry-run: config/game.toml would be:\n\n{text}");
        println!("--dry-run: the runtime binary would be named {}", info.runtime_binary);
    } else {
        write_config(&args.config, &text, args.force)?;
        println!("\nwrote {}", args.config.display());
        rename_cargo_binary(&info.runtime_binary)?;
    }

    // Size summary.
    let code_bytes: u64 = x.code_ranges().iter().map(|r| r.1 as u64).sum();
    let imports: usize = x.libraries.iter().map(|l| l.imports.len()).sum();
    println!("\nsize summary");
    println!("  code bytes      {code_bytes} ({:.1} MiB)", code_bytes as f64 / (1 << 20) as f64);
    if let Some(a) = &an {
        let insns: usize = a.functions.iter().map(|f| f.insns()).sum();
        println!("  functions       {}", a.functions.len());
        println!("  instructions    {insns}");
        println!("  jump tables     {}", a.jump_tables.len());
        println!("  size class      {}", size_class(insns));
    } else {
        println!("  functions       unknown (analysis failed); .pdata lists {}", x.pdata.len());
    }
    println!("  imports         {imports} ({} libraries)", x.libraries.len());

    // Next steps.
    let cfg = args.config.display();
    println!("\nnext:");
    if !xex_rel.starts_with("game/") {
        println!("  # optional: link or copy the game into ./game (git-ignored), then fix `xex` in {cfg}");
    }
    println!("  nix-shell --run 'cargo run --release -j 8 --bin xrecomp -- {cfg}'   # writes generated/ (and links it)");
    println!("  nix-shell --run 'cargo build --release -j 8 --bin {}'", info.runtime_binary);
    let game_dir = xex_path.parent().map(|p| p.display().to_string()).unwrap_or_else(|| "game".into());
    println!("  target/release/{} {game_dir} --log-dir build/run   # add --headless --seconds 60 for a test run", info.runtime_binary);
    Ok(())
}

// ---- input: a directory, an ISO or a XEX ----

fn locate_input(args: &Args) -> Result<PathBuf> {
    let p = &args.input;
    let meta = std::fs::metadata(p).with_context(|| format!("{}", p.display()))?;
    if meta.is_dir() {
        return find_xex(p);
    }
    let mut magic = [0u8; 4];
    {
        use std::io::Read;
        let mut f = std::fs::File::open(p).with_context(|| format!("opening {}", p.display()))?;
        let _ = f.read(&mut magic);
    }
    if &magic[..3] == b"XEX" {
        return Ok(p.clone());
    }
    // A disc image.
    let img = iso::Image::open(p)?;
    let entries = img.entries()?;
    let (files, bytes) = entries.iter().filter(|e| !e.is_dir).fold((0usize, 0u64), |(n, b), e| (n + 1, b + e.size));
    println!("{}: {} disc image (partition at {:#x}), {files} files, {:.2} GiB", p.display(), img.layout(), img.partition_offset(), bytes as f64 / (1u64 << 30) as f64);
    let has_xex = entries.iter().any(|e| e.path.eq_ignore_ascii_case("default.xex"));
    if !has_xex {
        println!("warning: no default.xex at the root of the disc");
    }
    let out = &args.extract_to;
    if args.dry_run {
        println!("--dry-run: would extract to {}", out.display());
        bail!("--dry-run with an ISO: nothing extracted, so there is no XEX to survey");
    }
    if out.exists() && std::fs::read_dir(out).map(|mut d| d.next().is_some()).unwrap_or(false) {
        println!("note: {} is not empty; files with the same names are overwritten", out.display());
    }
    if !args.yes && !confirm(&format!("Extract {} to {}? [y/N] ", p.display(), out.display()))? {
        bail!("not extracted (pass --yes to skip the question)");
    }
    let t0 = Instant::now();
    let mut last = Instant::now() - std::time::Duration::from_secs(1);
    let summary = img.extract_all(out, &mut |pr: &iso::Progress| {
        if last.elapsed().as_millis() >= 250 || pr.done_bytes == pr.total_bytes {
            last = Instant::now();
            let pct = if pr.total_bytes == 0 { 100.0 } else { pr.done_bytes as f64 * 100.0 / pr.total_bytes as f64 };
            let name: String = pr.file.chars().rev().take(48).collect::<Vec<_>>().into_iter().rev().collect();
            eprint!("\r{pct:5.1}%  {}/{} files  {name:<48}", pr.files_done, pr.files_total);
            let _ = std::io::stderr().flush();
        }
    })?;
    eprintln!();
    println!(
        "extracted {} files, {} directories, {:.2} GiB to {} in {:.1?}",
        summary.files,
        summary.dirs,
        summary.bytes as f64 / (1u64 << 30) as f64,
        out.display(),
        t0.elapsed()
    );
    find_xex(out)
}

fn confirm(question: &str) -> Result<bool> {
    print!("{question}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

/// `default.xex` in `dir` (any case), else the only `.xex` under it, else
/// the shallowest `default.xex` below it.
fn find_xex(dir: &Path) -> Result<PathBuf> {
    let mut all = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 4 {
                    stack.push((p, depth + 1));
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xex")) {
                all.push((depth, p));
            }
        }
    }
    all.sort();
    let is_default = |p: &Path| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("default.xex"));
    if let Some((_, p)) = all.iter().find(|(_, p)| is_default(p)) {
        return Ok(p.clone());
    }
    match all.as_slice() {
        [(_, p)] => Ok(p.clone()),
        [] => bail!("no default.xex (or any .xex) under {}", dir.display()),
        many => bail!(
            "no default.xex under {}; several .xex files, pass one: {}",
            dir.display(),
            many.iter().map(|(_, p)| p.display().to_string()).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// The `xex` value for the config: relative to the current directory (the
/// repository root) when inside it, else absolute.
fn config_path_for(xex: &Path) -> String {
    let abs = xex.canonicalize().unwrap_or_else(|_| xex.to_path_buf());
    let cwd = std::env::current_dir().ok().and_then(|c| c.canonicalize().ok());
    let rel = cwd.and_then(|c| abs.strip_prefix(&c).ok().map(Path::to_path_buf));
    rel.unwrap_or(abs).to_string_lossy().replace('\\', "/")
}

// ---- what the XEX says ----

struct Info {
    title_id: Option<u32>,
    title_name: Option<String>,
    xex_name: String,
    runtime_binary: String,
}

impl Info {
    fn gather(x: &xex::Xex) -> Info {
        let title_name = x
            .xdbf()
            .and_then(|b| xex::xdbf::Xdbf::parse(b).ok())
            .and_then(|db| db.title_name())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Info { title_id: x.exec.map(|e| e.title_id), title_name, xex_name: "default.xex".into(), runtime_binary: "xrun".into() }
    }

    fn print(&self, x: &xex::Xex) {
        let id = self.title_id.map_or("unknown (no execution info)".into(), |t| format!("{t:08X}"));
        println!("title id        {id}");
        println!("title name      {}", self.title_name.as_deref().unwrap_or("unknown (no XDBF title string)"));
        println!("runtime binary  {} (log {}.log)", self.runtime_binary, self.runtime_binary);
        if let Some(e) = x.exec {
            println!("version         {} (base {})", version(e.version), version(e.base_version));
            println!("media id        {:08X}, disc {}/{}", e.media_id, e.disc_number, e.disc_count);
        }
        println!("format          XEX2, module flags {:#010x}", x.module_flags);
        println!("compression     {}", x.compression_name());
        println!("encryption      {}", x.encryption_name());
        println!("original name   {}", x.original_name.as_deref().unwrap_or("-"));
        println!("base            {:#010x}", x.base);
        println!("entry           {:#010x}", x.entry);
        println!("image size      {:#x} ({:.1} MiB)", x.image_size, x.image_size as f64 / (1 << 20) as f64);
        println!("stack size      {:#x}", x.stack_size);
        println!(".pdata          {} functions", x.pdata.len());
        if x.base != abi_base() {
            println!("warning: the runtime maps the image at {:#010x}; this XEX's base differs (see crates/abi TABLE_GUEST_BASE)", abi_base());
        }
        let libs: Vec<String> = x.static_libraries.iter().map(|l| format!("{} {}.{}.{}.{}", l.name, l.major, l.minor, l.build, l.qfe)).collect();
        if !libs.is_empty() {
            println!("static libs     {}", libs.join(", "));
        }
        println!("import libraries:");
        for l in &x.libraries {
            let funcs = l.imports.iter().filter(|i| i.thunk.is_some()).count();
            let unnamed = l.imports.iter().filter(|i| i.name.is_none()).count();
            println!(
                "  {:16} {:4} imports ({funcs} functions, {} variables{}), version {}",
                l.name,
                l.imports.len(),
                l.imports.len() - funcs,
                if unnamed > 0 { format!(", {unnamed} unnamed ordinals") } else { String::new() },
                version(l.version)
            );
        }
    }
}

/// The XEX base the runtime expects (abi::TABLE_GUEST_BASE; not a
/// dependency of the tools, so mirrored here).
fn abi_base() -> u32 {
    0x8200_0000
}

/// Xbox version word: major.minor.build.qfe.
fn version(v: u32) -> String {
    format!("{}.{}.{}.{}", v >> 28, (v >> 24) & 0xF, (v >> 8) & 0xFFFF, v & 0xFF)
}

fn size_class(insns: usize) -> &'static str {
    match insns {
        0..=300_000 => "small (one recompiler/runtime pass is enough; 1 stream)",
        300_001..=1_000_000 => "medium (2 streams: recompiler + runtime)",
        _ => "large (2 streams; expect long guest compiles, keep shard_insns near 30000)",
    }
}

// ---- what the analysis found ----

struct Found {
    /// (config key, address) for the eight helpers, None when not found.
    helpers: Vec<(&'static str, Option<u32>)>,
    setjmp: Option<u32>,
    longjmp: Option<u32>,
    analysed: bool,
}

const HELPER_KEYS: [(&str, HelperKind, u32); 8] = [
    ("savegprlr_14", HelperKind::SaveGprLr, 14),
    ("restgprlr_14", HelperKind::RestGprLr, 14),
    ("savefpr_14", HelperKind::SaveFpr, 14),
    ("restfpr_14", HelperKind::RestFpr, 14),
    ("savevmx_14", HelperKind::SaveVmx, 14),
    ("savevmx_64", HelperKind::SaveVmx, 64),
    ("restvmx_14", HelperKind::RestVmx, 14),
    ("restvmx_64", HelperKind::RestVmx, 64),
];

impl Found {
    fn from_analysis(an: Option<&Analysis>) -> Found {
        let helpers = HELPER_KEYS
            .iter()
            .map(|&(key, kind, first)| {
                let addr = an.and_then(|a| a.helpers.iter().find(|h| h.kind == kind && h.first_reg == first).map(|h| h.start));
                (key, addr)
            })
            .collect();
        Found { helpers, setjmp: an.and_then(|a| a.setjmp), longjmp: an.and_then(|a| a.longjmp), analysed: an.is_some() }
    }

    fn print(&self) {
        println!("\nsave/restore helpers (byte patterns):");
        for (k, a) in &self.helpers {
            println!("  {k:14} {}", a.map_or("not found (TODO)".into(), |a| format!("{a:#010x}")));
        }
        println!("setjmp          {}", self.setjmp.map_or("not found (TODO)".into(), |a| format!("{a:#010x}")));
        println!("longjmp         {}", self.longjmp.map_or("not found (TODO)".into(), |a| format!("{a:#010x}")));
    }
}

// ---- config/game.toml ----

struct Filled<'a> {
    info: &'a Info,
    found: &'a Found,
    xex: String,
}

fn toml_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04X}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The config text: the template when `f` is None, else filled in.
fn render_config(f: Option<&Filled>) -> String {
    let mut s = String::new();
    let todo = "  # TODO";
    if f.is_some() {
        s.push_str("# config/game.toml: written by recomp-init; edit by hand from here on.\n");
    } else {
        s.push_str(TEMPLATE_MARK);
        s.push_str(" (run recomp-init <game_dir or file.iso> to fill it in).\n");
    }
    s.push_str(
        "# The per-game configuration, read by xrecomp, the runtime and the tools. Paths are\n\
         # relative to the repository root.\n\n",
    );
    let xex = f.map_or("game/default.xex".to_string(), |f| f.xex.clone());
    let _ = writeln!(s, "# The XEX the recompiler reads (xrecomp --xex overrides it).\nxex = {}", toml_str(&xex));
    s.push_str(
        "# Where the generated crates go.\n\
         out = \"generated\"\n\
         # Instructions per address-contiguous shard crate, and the size above which\n\
         # a function goes to its own crate, guest-big (huge functions compile slowly).\n\
         shard_insns = 30000\n\
         big_function_insns = 4000\n\
         # Guest registers in Rust locals: \"leaf\" (functions without calls; the\n\
         # default), \"all\" or \"off\" (crates/recomp/src/locals.rs).\n\
         register_locals = \"leaf\"\n\
         # Profiles of the guest crates (written to the root Cargo.toml by xrecomp).\n\
         # dev_opt_level = 1\n\
         # release_opt_level = 2\n\
         # big_opt_level = 1\n\
         # codegen_units = 4\n\n\
         # Data inside the code pages that must never be decoded (a pointer or table\n\
         # after a blr): [{ start = 0x8XXXXXXX, end = 0x8XXXXXXX }]. generated/report.txt\n\
         # (invalid words, label checker failures, uncovered runs) points at them.\n\
         invalid_instructions = []\n\n\
         # Function extents overriding .pdata and the analysis: [{ address, size }].\n\
         functions = []\n\n\
         # Jump tables the analysis misses or gets wrong:\n\
         # [{ bctr = 0x8XXXXXXX, targets = [0x8XXXXXXX, ...] }].\n\
         switch_overrides = []\n\n",
    );

    s.push_str("[title]\n");
    match f.and_then(|f| f.info.title_name.as_deref()) {
        Some(n) => {
            let _ = writeln!(s, "name = {}", toml_str(n));
        }
        None => {
            let _ = writeln!(s, "name = \"\"{todo}: the game's name (window title, overlay)");
        }
    }
    match f.and_then(|f| f.info.title_id) {
        Some(t) => {
            let _ = writeln!(s, "title_id = \"{t:08X}\"");
        }
        None => {
            let _ = writeln!(s, "title_id = \"\"{todo}: 8 hex digits, from the XEX's execution info");
        }
    }
    let xex_name = f.map_or("default.xex", |f| f.info.xex_name.as_str());
    let runtime = f.map_or("xrun", |f| f.info.runtime_binary.as_str());
    let _ = writeln!(s, "# The XEX inside the game directory that the runtime loads.\nxex = {}", toml_str(xex_name));
    let _ = writeln!(
        s,
        "# The runtime binary's name, and its log's (NAME.log). recomp-init renames the Cargo\n\
         # binary in crates/runtime/Cargo.toml to match; `recomp-init --set-binary NAME` changes both.\n\
         runtime_binary = {}",
        toml_str(runtime)
    );
    s.push_str("# The frame rate the overlay's stats measure against (30 when unset).\n# target_fps = 30\n\n");

    s.push_str(
        "[video]\n\
         # The display mode reported to the game (VdQueryVideoMode, XGetVideoMode) and\n\
         # the window's default size. RECOMP_VIDEO_MODE=WxH overrides it.\n\
         width = 1280\n\
         height = 720\n\n",
    );

    s.push_str(
        "# MSVC's register save/restore helpers (__savegprlr_14 ...), found by byte\n\
         # pattern on every xrecomp run and checked against these (a mismatch is an\n\
         # error). Calls to them are inlined. Leave a line commented out when the\n\
         # game has no such helper.\n\
         [helpers]\n",
    );
    for (k, _, _) in HELPER_KEYS {
        let a = f.and_then(|f| f.found.helpers.iter().find(|(key, _)| *key == k).and_then(|(_, a)| *a));
        match a {
            Some(a) => {
                let _ = writeln!(s, "{k} = 0x{a:08X}");
            }
            None if f.is_some_and(|f| f.found.analysed) => {
                let _ = writeln!(s, "# {k} = 0x8XXXXXXX{todo}: not found by the byte patterns");
            }
            None => {
                let _ = writeln!(s, "# {k} = 0x8XXXXXXX{todo}");
            }
        }
    }
    s.push_str(
        "\n# setjmp (mfcr r4; stfd f14,0(r3)) and longjmp (ld r1,0x90(r7) ... mtcrf 0xFF,r4):\n\
         # each setjmp call site gets a catch_unwind frame; longjmp becomes\n\
         # abi::guest_longjmp. Leave them commented out if the game has none.\n\
         [setjmp]\n",
    );
    for (k, a) in [("setjmp", f.and_then(|f| f.found.setjmp)), ("longjmp", f.and_then(|f| f.found.longjmp))] {
        match a {
            Some(a) => {
                let _ = writeln!(s, "{k} = 0x{a:08X}");
            }
            None if f.is_some_and(|f| f.found.analysed) => {
                let _ = writeln!(s, "# {k} = 0x8XXXXXXX{todo}: not found by the patterns");
            }
            None => {
                let _ = writeln!(s, "# {k} = 0x8XXXXXXX{todo}");
            }
        }
    }
    s
}

// ---- the runtime binary's name ----

/// Names the workspace's other binaries and packages use.
const TAKEN: [&str; 8] = ["xrecomp", "xdump", "xdis", "xenos-dis", "xma-wav", "iso-extract", "recomp-init", "recomp-runtime"];

fn check_binary_name(n: &str) -> Result<()> {
    let ok = n.len() <= 32
        && n.starts_with(|c: char| c.is_ascii_lowercase())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !ok {
        bail!("binary name {n:?}: use 1-32 lowercase letters, digits, - or _, starting with a letter");
    }
    if TAKEN.contains(&n) {
        bail!("binary name {n:?} is taken by another tool in the workspace");
    }
    Ok(())
}

/// The title's initials ("Some Racing Game" -> "srg"); a one-word title
/// gives the word (up to 12 characters); "game" when neither is a valid name.
fn default_binary(title: Option<&str>) -> String {
    let title = title.unwrap_or("");
    let words: Vec<&str> = title.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let name: String = if words.len() >= 2 {
        words.iter().filter_map(|w| w.chars().next()).collect()
    } else {
        words.first().map_or("", |w| w).chars().take(12).collect()
    };
    let name = name.to_ascii_lowercase();
    if check_binary_name(&name).is_ok() { name } else { "game".into() }
}

/// The runtime crate's manifest (this checkout's, wherever recomp-init runs).
fn runtime_manifest() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/Cargo.toml")
}

/// `text` (crates/runtime/Cargo.toml) with its `[[bin]]` named `name`.
fn with_bin_name(text: &str, name: &str) -> Result<String> {
    const KEY: &str = "[[bin]]\nname = \"";
    let start = text.find(KEY).context("no `[[bin]]` with a `name` line first")? + KEY.len();
    let end = start + text[start..].find('"').context("unterminated bin name")?;
    Ok(format!("{}{name}{}", &text[..start], &text[end..]))
}

fn rename_cargo_binary(name: &str) -> Result<()> {
    let path = runtime_manifest();
    let old = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let new = with_bin_name(&old, name).with_context(|| path.display().to_string())?;
    if new != old {
        std::fs::write(&path, new).with_context(|| format!("writing {}", path.display()))?;
    }
    println!("runtime binary: {name} (crates/runtime/Cargo.toml; its log is {name}.log)");
    Ok(())
}

/// `text` (config/game.toml) with `[title] runtime_binary` set to `name`.
fn with_runtime_binary(text: &str, name: &str) -> Result<String> {
    let line = format!("runtime_binary = {}", toml_str(name));
    let mut out = Vec::new();
    let (mut in_title, mut done) = (false, false);
    for l in text.lines() {
        let t = l.trim_start();
        if t.starts_with('[') {
            if in_title && !done {
                out.push(line.clone());
                done = true;
            }
            in_title = t.starts_with("[title]");
        } else if in_title && t.starts_with("runtime_binary") && t[14..].trim_start().starts_with('=') {
            out.push(line.clone());
            done = true;
            continue;
        }
        out.push(l.to_string());
    }
    if !done {
        if !in_title {
            bail!("no [title] section");
        }
        out.push(line);
    }
    Ok(out.join("\n") + "\n")
}

fn set_binary(config: &Path, name: &str, dry_run: bool) -> Result<()> {
    check_binary_name(name)?;
    let old = std::fs::read_to_string(config).with_context(|| format!("reading {}", config.display()))?;
    let new = with_runtime_binary(&old, name).with_context(|| config.display().to_string())?;
    if dry_run {
        println!("--dry-run: {} would get runtime_binary = {name:?}, and crates/runtime/Cargo.toml's binary that name", config.display());
        return Ok(());
    }
    if new != old {
        std::fs::write(config, new).with_context(|| format!("writing {}", config.display()))?;
    }
    rename_cargo_binary(name)?;
    println!("next: nix-shell --run 'cargo build --release -j 8 --bin {name}'   (an old binary in target/release stays until you remove it)");
    Ok(())
}

fn write_config(path: &Path, text: &str, force: bool) -> Result<()> {
    if let Ok(old) = std::fs::read_to_string(path) {
        if old == text {
            return Ok(());
        }
        if !old.starts_with(TEMPLATE_MARK) && !force {
            bail!("{} exists and isn't the template; pass --force to overwrite it (or --config another path)", path.display());
        }
        if !old.starts_with(TEMPLATE_MARK) {
            let bak = path.with_extension("toml.bak");
            std::fs::write(&bak, &old).with_context(|| format!("writing {}", bak.display()))?;
            println!("previous config kept as {}", bak.display());
        }
    }
    if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d).with_context(|| format!("creating {}", d.display()))?;
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_and_has_no_values() {
        let t = render_config(None);
        assert!(t.starts_with(TEMPLATE_MARK));
        let c: analyse::Config = toml::from_str(&t).unwrap();
        assert!(c.helpers.as_ref().is_some_and(|h| h.savegprlr_14.is_none()));
        assert!(c.setjmp.as_ref().is_some_and(|s| s.setjmp.is_none()));
        assert_eq!(c.xex, "game/default.xex");
        let title = c.title.unwrap();
        assert_eq!(title["xex"].as_str(), Some("default.xex"));
        assert_eq!(title["runtime_binary"].as_str(), Some("xrun"));
    }

    #[test]
    fn filled_config_parses() {
        let info = Info { title_id: Some(0x1234_5678), title_name: Some("A \"Game\"".into()), xex_name: "default.xex".into(), runtime_binary: "xrun".into() };
        let mut found = Found::from_analysis(None);
        found.analysed = true;
        found.helpers[0].1 = Some(0x8200_1000);
        found.setjmp = Some(0x8200_2000);
        let t = render_config(Some(&Filled { info: &info, found: &found, xex: "game/default.xex".into() }));
        let c: analyse::Config = toml::from_str(&t).unwrap();
        assert_eq!(c.helpers.unwrap().savegprlr_14, Some(0x8200_1000));
        assert_eq!(c.setjmp.as_ref().unwrap().setjmp, Some(0x8200_2000));
        assert_eq!(c.setjmp.unwrap().longjmp, None);
        let title = c.title.unwrap();
        assert_eq!(title["name"].as_str(), Some("A \"Game\""));
        assert_eq!(title["title_id"].as_str(), Some("12345678"));
    }

    #[test]
    fn committed_template_parses() {
        // The repository's config/game.toml (the template in a fresh
        // skeleton, a game's config later) must stay readable.
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/game.toml");
        if let Ok(t) = std::fs::read_to_string(p) {
            let _: analyse::Config = toml::from_str(&t).unwrap();
        }
    }

    #[test]
    fn binary_names() {
        assert_eq!(default_binary(Some("Some Racing Game")), "srg");
        assert_eq!(default_binary(Some("Racer")), "racer");
        assert_eq!(default_binary(Some("3 Kings")), "game");
        assert_eq!(default_binary(None), "game");
        assert!(check_binary_name("xrecomp").is_err());
        assert!(check_binary_name("My Game").is_err());
        assert!(check_binary_name("srg-2").is_ok());
        let m = "[package]\nname = \"recomp-runtime\"\n\n[[bin]]\nname = \"xrun\"\npath = \"src/main.rs\"\n";
        assert_eq!(with_bin_name(m, "srg").unwrap(), m.replace("\"xrun\"", "\"srg\""));
        let c = "xex = \"a\"\n[title]\nname = \"x\"\nruntime_binary = \"xrun\"\n[video]\nwidth = 1\n";
        assert_eq!(with_runtime_binary(c, "srg").unwrap(), c.replace("\"xrun\"", "\"srg\""));
        let c2 = "[title]\nname = \"x\"\n[video]\n";
        assert_eq!(with_runtime_binary(c2, "srg").unwrap(), "[title]\nname = \"x\"\nruntime_binary = \"srg\"\n[video]\n");
    }

    #[test]
    fn runtime_manifest_has_a_bin_name() {
        let t = std::fs::read_to_string(runtime_manifest()).unwrap();
        assert!(with_bin_name(&t, "x").is_ok());
    }

    #[test]
    fn versions() {
        assert_eq!(version(0x2000_0C8F), "2.0.12.143");
    }
}
