//! Per-match ping and frame-time statistics, written to events.log when the
//! match ends. Meant to tell whether ping spikes come from the connection or
//! from this console (a console that drops frames also answers pia late).
//!
//! Nothing is written to the SD card during the match: samples are kept in
//! memory and flushed at match end, so the logging itself can't cause a frame
//! drop.

use std::sync::Mutex;

use ssbu_pia_interface::{NetworkStability, StationConnectionManager};
use ultelier::sync_guest;

/// A ping change this big (from the last noted value) is written down.
const RTT_JUMP_MS: u64 = 30;
const MAX_JUMPS_KEPT: usize = 20;
/// A frame slower than this counts as a dropped frame.
const SLOW_FRAME_MS: f64 = 18.0;

struct MatchStats {
    active: bool,
    frames: u64,
    rtt_samples: u64,
    rtt_sum: u64,
    rtt_min: u64,
    rtt_max: u64,
    rtt_noted: Option<u64>,
    slow_frames: u64,
    worst_frame_ms: f64,
    unstable_frames: u64,
    jumps: Vec<String>,
}

static STATS: Mutex<MatchStats> = Mutex::new(MatchStats {
    active: false,
    frames: 0,
    rtt_samples: 0,
    rtt_sum: 0,
    rtt_min: u64::MAX,
    rtt_max: 0,
    rtt_noted: None,
    slow_frames: 0,
    worst_frame_ms: 0.0,
    unstable_frames: 0,
    jumps: Vec::new(),
});

fn stability_name(stability: NetworkStability) -> &'static str {
    match stability {
        NetworkStability::Stable => "stable",
        NetworkStability::Inconsistent => "inconsistent",
        NetworkStability::Unstable => "unstable",
    }
}

pub(crate) fn match_init() {
    let Ok(mut s) = STATS.lock() else {
        return;
    };
    s.active = crate::net::is_connected();
    s.frames = 0;
    s.rtt_samples = 0;
    s.rtt_sum = 0;
    s.rtt_min = u64::MAX;
    s.rtt_max = 0;
    s.rtt_noted = None;
    s.slow_frames = 0;
    s.worst_frame_ms = 0.0;
    s.unstable_frames = 0;
    s.jumps.clear();
    let active = s.active;
    drop(s);

    if active {
        let stations = StationConnectionManager::get_connected_stations();
        let pings: Vec<String> = stations
            .iter()
            .map(|st| match st.get_rtt() {
                Some(rtt) => format!("{rtt}ms"),
                None => String::from("no ping"),
            })
            .collect();
        crate::utils::log_event(&format!(
            "match start: pia manager sees {} station(s) [{}]",
            stations.len(),
            pings.join(", ")
        ));
    }
}

/// Called every frame from the overlay draw loop.
pub(crate) fn tick() {
    if !crate::net::is_in_valid_online_game() {
        return;
    }
    // never wait on the lock from the draw loop
    let Ok(mut s) = STATS.try_lock() else {
        return;
    };
    if !s.active {
        return;
    }
    s.frames += 1;

    let frame_ms = sync_guest::instant_frametime_ms().unwrap_or(0.0);
    if frame_ms > SLOW_FRAME_MS {
        s.slow_frames += 1;
    }
    if frame_ms > s.worst_frame_ms {
        s.worst_frame_ms = frame_ms;
    }

    let stability = StationConnectionManager::get_network_stability();
    if stability == NetworkStability::Unstable {
        s.unstable_frames += 1;
    }

    let Some(rtt) = StationConnectionManager::get_rtt() else {
        return;
    };
    s.rtt_samples += 1;
    s.rtt_sum += rtt;
    s.rtt_min = s.rtt_min.min(rtt);
    s.rtt_max = s.rtt_max.max(rtt);
    match s.rtt_noted {
        None => s.rtt_noted = Some(rtt),
        Some(noted) if rtt.abs_diff(noted) >= RTT_JUMP_MS => {
            if s.jumps.len() < MAX_JUMPS_KEPT {
                let line = format!(
                    "  frame {}: ping {} -> {} ms ({}), this frame {:.2} ms, fps {}, dropped frames so far {}",
                    s.frames,
                    noted,
                    rtt,
                    stability_name(stability),
                    frame_ms,
                    sync_guest::smooth_fps().unwrap_or(0),
                    s.slow_frames
                );
                s.jumps.push(line);
            }
            s.rtt_noted = Some(rtt);
        }
        _ => {}
    }
}

pub(crate) fn match_cleanup() {
    let Ok(mut s) = STATS.lock() else {
        return;
    };
    if !s.active || s.frames == 0 {
        s.active = false;
        return;
    }
    s.active = false;

    let avg = if s.rtt_samples > 0 {
        s.rtt_sum / s.rtt_samples
    } else {
        0
    };
    let min = if s.rtt_samples > 0 { s.rtt_min } else { 0 };
    let mut out = format!(
        "match stats: {} frames, ping min/avg/max {}/{}/{} ms, unstable {} frames, dropped frames {} (worst {:.2} ms), ping jumps >= {} ms: {}",
        s.frames,
        min,
        avg,
        s.rtt_max,
        s.unstable_frames,
        s.slow_frames,
        s.worst_frame_ms,
        RTT_JUMP_MS,
        s.jumps.len()
    );
    for line in s.jumps.iter() {
        out.push('\n');
        out.push_str(line);
    }
    drop(s);
    crate::utils::log_event(&out);
}
