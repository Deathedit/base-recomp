//! `<binary> [GAME_DIR] [options]`: runs the recompiled game (GAME_DIR default `game`).
//! The binary is `xrun` until `recomp-init` names it (`[title] runtime_binary`).
//!
//!   --headless             no window (the GPU front end still runs)
//!   --seconds N            stop after N seconds and dump every guest thread
//!   --trace-imports        log every import call and result
//!   --break-import NAME    log a back chain (and stop in a debugger) at NAME (repeatable)
//!   --dump-imports         list the import bindings and exit
//!   --log-dir DIR          where <binary>.log and files.log go (default .)
//!   --config FILE          the game config (default $RECOMP_CONFIG, else config/game.toml)
//!   --user DIR             writable storage for cache:/hdd: (default ./user)
//!   --symbols FILE         guest symbol names (default generated/symbols.tsv)
//!   --quiet                only warnings on stderr
//!   --autopress            press START / A on port 0 every 3 s (test runs past the title)
//!   --record FILE          record port 0 (per presented frame) to FILE
//!   --replay FILE          play FILE back on port 0

use recomp_runtime::kernel::thread;
use recomp_runtime::{debug, imports, loader, log, memory, platform, runtime};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

struct Args {
    game: PathBuf,
    headless: bool,
    seconds: Option<f64>,
    trace_imports: bool,
    breaks: Vec<String>,
    dump_imports: bool,
    log_dir: PathBuf,
    user: PathBuf,
    symbols: PathBuf,
    config: Option<PathBuf>,
    quiet: bool,
    autopress: bool,
    record: Option<PathBuf>,
    replay: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        game: PathBuf::from("game"),
        headless: false,
        seconds: None,
        trace_imports: false,
        breaks: Vec::new(),
        dump_imports: false,
        log_dir: PathBuf::from("."),
        user: PathBuf::from("user"),
        symbols: PathBuf::from("generated/symbols.tsv"),
        config: None,
        quiet: false,
        autopress: false,
        record: None,
        replay: None,
    };
    let mut it = std::env::args().skip(1);
    let mut positional = false;
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--headless" => a.headless = true,
            "--seconds" => a.seconds = Some(value("--seconds")?.parse().map_err(|e| format!("--seconds: {e}"))?),
            "--trace-imports" => a.trace_imports = true,
            "--break-import" => a.breaks.push(value("--break-import")?),
            "--dump-imports" => a.dump_imports = true,
            "--log-dir" => a.log_dir = value("--log-dir")?.into(),
            "--user" => a.user = value("--user")?.into(),
            "--symbols" => a.symbols = value("--symbols")?.into(),
            "--config" => a.config = Some(value("--config")?.into()),
            "--quiet" => a.quiet = true,
            "--autopress" => a.autopress = true,
            "--record" => a.record = Some(value("--record")?.into()),
            "--replay" => a.replay = Some(value("--replay")?.into()),
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if !positional => {
                a.game = s.into();
                positional = true;
            }
            s => return Err(format!("unexpected argument {s}")),
        }
    }
    Ok(a)
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{}: {e}", log::binary_name());
            }
            eprintln!("{}", include_str!("main.rs").lines().take_while(|l| l.starts_with("//!")).map(|l| l.trim_start_matches("//! ").trim_start_matches("//!")).collect::<Vec<_>>().join("\n"));
            std::process::exit(2);
        }
    };
    let _ = std::fs::create_dir_all(&args.log_dir);
    if let Err(e) = log::init(&args.log_dir, args.quiet) {
        eprintln!("{}: can't open the logs in {}: {e:#}", log::binary_name(), args.log_dir.display());
        std::process::exit(1);
    }
    tracing::info!(
        "[runtime] {} (recomp-runtime {}), git {}; command line: {}",
        log::binary_name(),
        env!("CARGO_PKG_VERSION"),
        env!("RECOMP_GIT_HASH"),
        std::env::args().collect::<Vec<_>>().join(" ")
    );
    let cfg = recomp_runtime::config::init(args.config.as_deref());
    tracing::info!("[runtime] started at {} (FILETIME), pid {}", platform::system_time(), std::process::id());
    if cfg.title.runtime_binary != log::binary_name() {
        tracing::warn!(
            "[runtime] this binary is {}, the config's runtime_binary {}: rename with `recomp-init --set-binary NAME`",
            log::binary_name(),
            cfg.title.runtime_binary
        );
    }

    if let Err(e) = memory::init() {
        tracing::error!("[memory] {e:#}");
        log::flush();
        std::process::exit(1);
    }
    imports::TRACE_ALL.store(args.trace_imports, Ordering::Relaxed);
    imports::set_breaks(&args.breaks);
    runtime::init_function_table();
    recomp_runtime::game::install();
    debug::init_symbols(args.symbols.exists().then_some(args.symbols.as_path()));
    debug::install_watches();
    debug::start_sampler();
    debug::start_peeks();

    let xex = args.game.join(&cfg.title.xex);
    let loaded = match loader::load(&xex) {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("[loader] {e:#}");
            log::flush();
            std::process::exit(1);
        }
    };
    if args.dump_imports {
        print!("{}", loader::format_bindings(loaded));
        let stubs: Vec<&str> =
            loaded.bindings.iter().filter(|b| !b.implemented).map(|b| b.name.as_str()).collect();
        println!("{} imports, {} stubs: {}", loaded.bindings.len(), stubs.len(), stubs.join(" "));
        return;
    }
    platform::install_fault_handler(debug::report_fault);
    thread::FATAL_PANICS.store(true, Ordering::Relaxed);
    if guest::IS_STUB && std::env::var_os("RECOMP_ALLOW_STUB").is_none() {
        let msg = "this binary is linked against generated/guest-stub, not the game's code: run xrecomp, then rebuild (see crates/recomp/README.md)";
        tracing::error!("[loader] {msg}");
        eprintln!("{}: {msg}", log::binary_name());
        log::flush();
        std::process::exit(1);
    }
    if loaded.entry != guest::ENTRY_POINT {
        tracing::warn!("[loader] the XEX entry {:08X} isn't the guest crate's {:08X}", loaded.entry, guest::ENTRY_POINT);
    }
    recomp_runtime::input::set_autopress(args.autopress);
    if let Some(f) = &args.record {
        recomp_runtime::input::set_record_file(f);
    }
    if let Some(f) = &args.replay {
        recomp_runtime::input::set_replay_file(f);
    }
    recomp_runtime::startup(&args.game, &args.user, args.headless);

    let (tx, rx) = std::sync::mpsc::channel::<u32>();
    let entry = guest::ENTRY_POINT;
    let stack = loaded.stack_size;
    std::thread::Builder::new()
        .name("guest-main".into())
        .stack_size(thread::HOST_STACK_SIZE)
        .spawn(move || {
            let code = thread::run_as_guest("main", entry, 0, 0, stack);
            let _ = tx.send(code);
        })
        .expect("can't start the main guest thread");

    let deadline = args.seconds.map(|s| std::time::Instant::now() + Duration::from_secs_f64(s));
    let outcome = recomp_runtime::main_loop(&rx, deadline, args.headless);
    match outcome {
        recomp_runtime::Outcome::EntryReturned(code) => {
            tracing::info!("[runtime] entry returned with r3 = {code:#x}");
        }
        recomp_runtime::Outcome::TimeUp => {
            tracing::info!("[runtime] --seconds elapsed");
            debug::dump_threads("--seconds");
        }
        recomp_runtime::Outcome::WindowClosed => {
            tracing::info!("[runtime] window closed");
            debug::dump_threads("window closed");
        }
    }
    recomp_runtime::gpu::log_totals();
    log::flush();
    platform::exit_now(0);
}
