//! The runtime for a recompiled Xbox 360 game: it replaces the Xbox 360
//! kernel, XAM, GPU and audio for the guest code (`guest::FUNCTIONS`, from
//! `generated/guest-index`, or `generated/guest-stub` before the first
//! `xrecomp` run).

pub mod apu;
pub mod config;
pub mod debug;
pub mod game;
pub mod gpu;
pub mod heap;
pub mod imports;
pub mod input;
pub mod kernel;
pub mod loader;
pub mod log;
pub mod memory;
pub mod overlay;
pub mod platform;
pub mod runtime;
pub mod vfs;
pub mod xam;

use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// After loading: the file system, the GPU front end (and the window
/// unless headless).
pub fn startup(game: &Path, user: &Path, _headless: bool) {
    vfs::init(game, user);
    // SDL's gamepad subsystem, on the main thread before the window's SDL.
    input::init();
    apu::init();
    overlay::init(user);
}

pub enum Outcome {
    EntryReturned(u32),
    TimeUp,
    WindowClosed,
}

/// The main thread's loop until the guest entry returns, time is up or the
/// window closes.
pub fn main_loop(entry_done: &Receiver<u32>, deadline: Option<Instant>, headless: bool) -> Outcome {
    let mut window = None;
    if !headless {
        // RECOMP_WINDOW_SIZE=WxH: the window's initial size (default: the
        // video mode, [video] in config/game.toml, 1280x720 by default).
        let (ww, wh) = std::env::var("RECOMP_WINDOW_SIZE")
            .ok()
            .and_then(|v| config::parse_size(&v))
            .unwrap_or_else(config::video_mode);
        match gpu::window::Window::new(&config::title_name(), ww, wh) {
            Ok(mut w) => {
                if let Err(e) = w.present(gpu::test_pattern()) {
                    tracing::warn!("[window] the test pattern: {e:#}");
                }
                window = Some(w);
            }
            Err(e) => tracing::warn!("[window] no window ({e:#}); running headless"),
        }
    }
    if let Some(w) = window.as_mut() {
        let outcome = window_loop(w, entry_done, deadline);
        // Dropping the window quits SDL, audio included, while the audio
        // thread may still be using its stream.
        apu::shutdown();
        return outcome;
    }
    loop {
        let wait = deadline.map_or(Duration::from_millis(100), |d| {
            d.saturating_duration_since(Instant::now()).min(Duration::from_millis(100))
        });
        match entry_done.recv_timeout(wait) {
            Ok(code) => return Outcome::EntryReturned(code),
            Err(RecvTimeoutError::Disconnected) => return Outcome::EntryReturned(0xFFFF_FFFF),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Outcome::TimeUp;
        }
    }
}

fn window_loop(w: &mut gpu::window::Window, entry_done: &Receiver<u32>, deadline: Option<Instant>) -> Outcome {
    let mut seen = 0;
    let mut last_title = Instant::now();
    let mut title_frames = 0;
    let title = config::title_name();
    loop {
        if let gpu::window::Poll::Closed = w.poll() {
            return Outcome::WindowClosed;
        }
        match entry_done.try_recv() {
            Ok(code) => return Outcome::EntryReturned(code),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return Outcome::EntryReturned(0xFFFF_FFFF),
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Outcome::TimeUp;
        }
        if let Some((n, frame)) = gpu::take_frame(seen) {
            seen = n;
            if let Err(e) = w.present(frame) {
                tracing::warn!("[window] present: {e:#}");
            }
        } else {
            std::thread::sleep(Duration::from_millis(2));
        }
        if last_title.elapsed() >= Duration::from_secs(1) {
            let f = gpu::frames();
            w.set_title(&format!("{title} - {} fps", f - title_frames));
            title_frames = f;
            last_title = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests;
