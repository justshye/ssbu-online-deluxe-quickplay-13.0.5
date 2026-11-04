#![allow(dead_code)]

use skyline::nn::os::Tick;
use std::time::Duration;

extern "C" {
    #[link_name = "\u{1}_ZN2nn2os22GetSystemTickFrequencyEv"]
    fn get_tick_freq_internal() -> u64;
}

#[inline]
pub fn get_tick_frequency() -> u64 {
    unsafe { get_tick_freq_internal() }
}

#[inline]
pub fn duration_since_tick(tick: Tick) -> Duration {
    unsafe {
        let elapsed_ticks = skyline::nn::os::GetSystemTick() - tick;
        Duration::from_secs_f64(elapsed_ticks as f64 / get_tick_freq_internal() as f64)
    }
}

#[inline]
pub fn is_emulator() -> bool {
    unsafe {
        let base_address = skyline::hooks::getRegionAddress(skyline::hooks::Region::Text) as u64;
        return base_address == 0x80004000 || base_address == 0x8504000;
    }
}

#[inline]
pub fn lookup_symbol_addr(symbol: &'static [u8]) -> Option<usize> {
    let mut addr = 0usize;
    unsafe {
        if skyline::nn::ro::LookupSymbol(&mut addr, symbol.as_ptr()) == 0 && addr != 0 {
            Some(addr)
        } else {
            None
        }
    }
}

const EVENT_LOG_PATH: &str = "sd:/ultimate/ssbu_online_deluxe/events.log";
const EVENT_LOG_MAX_LINES: u32 = 400;

struct EventLogState {
    started: bool,
    has_last: bool,
    lines: u32,
    last: String,
    repeats: u32,
    /// Lines not written to the SD card yet (held back during a match).
    pending: Vec<String>,
}

static EVENT_LOG: std::sync::Mutex<EventLogState> = std::sync::Mutex::new(EventLogState {
    started: false,
    has_last: false,
    lines: 0,
    last: String::new(),
    repeats: 0,
    pending: Vec::new(),
});

/// Appends one line to the event log on the SD card. The file is started from
/// scratch on every boot, so it only ever holds the current session.
///
/// Only meant for rare events (scene changes, match start/end...). As a safety
/// net, repeated identical lines are collapsed and the file stops growing after
/// `EVENT_LOG_MAX_LINES`, so a noisy caller can never turn into constant SD
/// writes.
///
/// While a match is running nothing touches the SD card (a slow write can cost
/// a frame): lines are kept in memory with their time and written out with the
/// first line logged after the match.
pub fn log_event(message: &str) {
    use std::io::Write;

    let Ok(mut state) = EVENT_LOG.lock() else {
        return;
    };
    if state.has_last && state.last == message {
        state.repeats += 1;
    } else if state.lines < EVENT_LOG_MAX_LINES {
        let tick =
            unsafe { skyline::nn::os::GetSystemTick() } as f64 / get_tick_frequency() as f64;
        if state.repeats > 0 {
            let note = format!(
                "           (previous line repeated {} more times)",
                state.repeats
            );
            state.pending.push(note);
        }
        state.lines += 1;
        let line = if state.lines == EVENT_LOG_MAX_LINES {
            format!("[{tick:9.2}] event log full, stopping here")
        } else {
            format!("[{tick:9.2}] {message}")
        };
        state.pending.push(line);
        state.last = message.to_string();
        state.has_last = true;
        state.repeats = 0;
    }

    if state.pending.is_empty() || crate::net::is_in_real_game() {
        return;
    }

    let file = if state.started {
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(EVENT_LOG_PATH)
    } else {
        let _ = std::fs::create_dir_all("sd:/ultimate/ssbu_online_deluxe");
        std::fs::File::create(EVENT_LOG_PATH)
    };
    let Ok(mut file) = file else {
        // drop them rather than let them pile up; `lines` keeps this bounded
        state.pending.clear();
        return;
    };
    state.started = true;

    let mut out = state.pending.join("\n");
    out.push('\n');
    let _ = file.write_all(out.as_bytes());
    state.pending.clear();
}
