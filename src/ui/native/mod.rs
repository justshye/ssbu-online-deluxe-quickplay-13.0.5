mod utils;

use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
    Mutex,
};

use ssbu_pia_interface::{NetworkInterfaceType, NetworkStability, StationConnectionManager};
use utils::{PaneExt, TextBoxExt};

use skyline::nn::ui2d::{HorizontalPosition, Pane, PaneFlag, TextBoxFlag, VerticalPosition};

use crate::{
    input_poll::InputSnapshot,
    net::{latency_slider::LatencySliderManager, ldn::num_available_networks, pia::StationExt},
    render::profile::RenderProfileManager,
    ui::{check_overlay_toggle_buttons_pressed, NATIVE_POLLER},
};

static STREAMER_MODE: AtomicBool = AtomicBool::new(false);

/// vtable of the CSS title text box, i.e. of `nn::ui2d::TextBox`. Used to tell
/// text boxes apart from other panes when looking for the Elite Smash header.
static TEXTBOX_VTABLE: AtomicU64 = AtomicU64::new(0);
/// Last text written to the CSS banner (with the zero-width marker in front).
static BANNER_TEXT: Mutex<String> = Mutex::new(String::new());

const ELITE_HEADER_MAX_PANES: usize = 300;
const MAX_ELITE_HEADER_DUMPS: u8 = 2;
static ELITE_HEADER_DUMPS_DONE: AtomicU8 = AtomicU8::new(0);

const MAX_LAYOUT_DUMPS: u8 = 3;
static LAYOUT_DUMP_PENDING: AtomicBool = AtomicBool::new(false);
static LAYOUT_DUMPS_DONE: AtomicU8 = AtomicU8::new(0);

/// Asks the next CSS update to write the pane layout to the event log. Used to
/// map the layouts of the online modes (Elite Smash looks different from
/// quickplay). Limited to a few dumps per boot.
pub fn request_css_layout_dump() {
    LAYOUT_DUMP_PENDING.store(true, Ordering::Relaxed);
}

unsafe fn dump_css_layout_once(banner_pane1_ptr: *mut Pane) {
    if !LAYOUT_DUMP_PENDING.swap(false, Ordering::Relaxed)
        || LAYOUT_DUMPS_DONE.fetch_add(1, Ordering::Relaxed) >= MAX_LAYOUT_DUMPS
    {
        return;
    }
    let mut root = &mut *banner_pane1_ptr;
    for _ in 0..4 {
        match (root as &Pane).parent() {
            Some(parent) => root = parent,
            None => break,
        }
    }
    crate::utils::log_event(&format!(
        "css layout (4 levels above the banner):\n{}",
        root.tree_string(200)
    ));
}

/// Latency and profile controls shared by every screen that shows them.
/// Skipped while the overlay is being used, since it reads the same buttons.
fn poll_settings(input_snapshot: &InputSnapshot) {
    let toggle_overlay_buttons = check_overlay_toggle_buttons_pressed(input_snapshot);
    if crate::ui::overlay::is_window_interactable() || !toggle_overlay_buttons.is_empty() {
        return;
    }
    LatencySliderManager::instance().poll(
        input_snapshot,
        ninput::Buttons::LEFT,
        ninput::Buttons::RIGHT,
    );
    RenderProfileManager::instance().poll(
        input_snapshot,
        ninput::Buttons::DOWN,
        ninput::Buttons::UP,
    );
}

/// Reads the CSS controls when the banner can't be drawn (the fallback panel
/// of the overlay shows the values instead).
pub fn poll_css_controls() {
    NATIVE_POLLER.poll();
    let input_snapshot = NATIVE_POLLER.snapshot();
    if !poll_streamer_mode(&input_snapshot) {
        poll_settings(&input_snapshot);
    }
}

fn format_ping_with_interface(rtt: Option<u64>, interface_type: NetworkInterfaceType) -> String {
    let interface_type_str = match interface_type {
        NetworkInterfaceType::Wifi => " [Wifi]",
        NetworkInterfaceType::Ethernet => " [Wired]",
        NetworkInterfaceType::Emulated => " [Emu]",
        NetworkInterfaceType::Invalid => "",
    };
    match rtt {
        Some(rtt) => format!("{}ms{}", rtt, interface_type_str),
        None => format!("---{}", interface_type_str),
    }
}

fn poll_station_cycle(input_snapshot: &InputSnapshot) -> i8 {
    let station_cycle_poll = input_snapshot.check_buttons_pressed_with_cooldown(&[
        ninput::Buttons::ZL | ninput::Buttons::ZR | ninput::Buttons::LEFT,
        ninput::Buttons::ZL | ninput::Buttons::ZR | ninput::Buttons::RIGHT,
        ninput::Buttons::L | ninput::Buttons::R | ninput::Buttons::LEFT,
        ninput::Buttons::L | ninput::Buttons::R | ninput::Buttons::RIGHT,
    ]);
    if station_cycle_poll.intersects(ninput::Buttons::LEFT) {
        return -1;
    } else if station_cycle_poll.intersects(ninput::Buttons::RIGHT) {
        return 1;
    }
    0
}

fn poll_streamer_mode(input_snapshot: &InputSnapshot) -> bool {
    let streamer_mode_poll = input_snapshot.check_buttons_pressed_with_cooldown(&[
        ninput::Buttons::L | ninput::Buttons::R | ninput::Buttons::ZL | ninput::Buttons::Y,
        ninput::Buttons::L | ninput::Buttons::R | ninput::Buttons::ZR | ninput::Buttons::Y,
    ]);

    let streamer_mode = STREAMER_MODE.load(Ordering::SeqCst);
    if !streamer_mode_poll.is_empty() {
        STREAMER_MODE.store(!streamer_mode, Ordering::SeqCst);
        return !streamer_mode;
    }
    streamer_mode
}

/// Draws the quickplay banner. Returns false when the expected panes are not
/// there (a different layout, like Elite Smash), without touching anything.
pub unsafe fn update_css_ui(banner_pane1_ptr: *mut Pane) -> bool {
    static mut LAST_GAME_BANNER_TEXT: String = String::new();
    static mut CURR_STATION_INDEX: usize = 0;
    const CELL_WIDTH: usize = 15;

    dump_css_layout_once(banner_pane1_ptr);

    let panes = (*banner_pane1_ptr)
        .parent()
        .and_then(|p| p.traverse_backward(2))
        .map(|bg| bg as *mut Pane)
        .and_then(|bg| {
            (*bg)
                .traverse_upward(2)
                .and_then(|p| p.prev())
                .map(|p2| (bg, p2 as *mut Pane))
        });
    let Some((banner_pane1_bg_ptr, banner_pane2_ptr)) = panes else {
        return false;
    };

    TEXTBOX_VTABLE.store((*banner_pane1_ptr).vtable, Ordering::Relaxed);

    NATIVE_POLLER.poll();
    let input_snapshot = NATIVE_POLLER.snapshot();
    let streamer_mode = poll_streamer_mode(&input_snapshot);

    let with_panes = |f: &mut dyn FnMut(usize, &mut Pane)| {
        for (i, pane_ptr) in [banner_pane1_ptr, banner_pane2_ptr].iter().enumerate() {
            let pane = &mut **pane_ptr;
            f(i, pane);
        }
    };

    with_panes(&mut |_, p| {
        let tb = p.as_textbox();
        if tb.text_buf.is_null() {
            return;
        }
        let text_buf_slice =
            std::slice::from_raw_parts(tb.text_buf as *mut u16, tb.text_buf_len as usize);
        let len = text_buf_slice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(tb.text_buf_len as usize);
        let pane_text = String::from_utf16_lossy(&text_buf_slice[..len]);

        if !pane_text.starts_with('\u{200B}')
            && !pane_text.is_empty()
            && LAST_GAME_BANNER_TEXT != pane_text
        {
            LAST_GAME_BANNER_TEXT = pane_text.clone();
        }
    });

    let (banner_display_str, color) = if streamer_mode {
        let color = (255, 255, 255, 255);
        (LAST_GAME_BANNER_TEXT.clone(), color)
    } else {
        let toggle_overlay_buttons = check_overlay_toggle_buttons_pressed(&input_snapshot);
        if !crate::ui::overlay::is_window_interactable() && toggle_overlay_buttons.is_empty() {
            let direction = poll_station_cycle(&input_snapshot);
            LatencySliderManager::instance().poll(
                &input_snapshot,
                ninput::Buttons::LEFT,
                ninput::Buttons::RIGHT,
            );
            RenderProfileManager::instance().poll(
                &input_snapshot,
                ninput::Buttons::DOWN,
                ninput::Buttons::UP,
            );
            let num_stations = StationConnectionManager::num_connected_stations();
            if num_stations > 0 {
                CURR_STATION_INDEX = (CURR_STATION_INDEX as isize + direction as isize)
                    .rem_euclid(num_stations as isize)
                    as usize;
            } else {
                CURR_STATION_INDEX = 0;
            }
        }
        let latency = LatencySliderManager::instance().selected_latency();
        let rp = RenderProfileManager::instance().selected_render_profile();
        let rp_is_auto = RenderProfileManager::instance().is_auto_mode();

        let (station_line_str, color) = if let Some(station) =
            StationConnectionManager::get_connected_station(CURR_STATION_INDEX)
        {
            let station_ping = station.get_rtt();
            let station_latency = station.get_latency();
            let station_rp = station.get_render_profile();
            let station_network_stability = station.get_network_stability();
            let station_latency_str = station_latency
                .map(|l| l.to_string())
                .unwrap_or_else(|| String::from("---"));
            let station_ping_str =
                format_ping_with_interface(station_ping, station.get_network_interface_type());
            let station_rp_str = station_rp
                .map(|p| p.to_string())
                .unwrap_or_else(|| String::from("---"));
            let opp_cell_1 = format!("{:^width$}", station_rp_str, width = CELL_WIDTH);
            let opp_cell_2 = format!(
                "{:^width$}",
                format!("{} ({})", station_latency_str, station_ping_str),
                width = CELL_WIDTH
            );
            let (r, g, b, a) = match station_network_stability {
                NetworkStability::Stable => (0, 255, 0, 255),
                NetworkStability::Inconsistent => (255, 255, 0, 255),
                NetworkStability::Unstable => (255, 0, 0, 255),
            };
            let opp_name = station.get_main_account_name().unwrap_or_else(|| "???");
            let color = (r, g, b, a);
            (
                format!("\n{}: {} | {}", opp_name, opp_cell_1, opp_cell_2),
                color,
            )
        } else {
            let color = (255, 255, 255, 255);
            (format!(""), color)
        };

        let local_rp_str = if rp_is_auto {
            format!("Auto({})", rp)
        } else {
            rp.to_string()
        };
        let local_cell_1 = format!("{:^width$}", local_rp_str, width = CELL_WIDTH);
        let local_cell_2 = format!("{:^width$}", latency.to_string(), width = CELL_WIDTH);
        let local_line_str = format!("You: {} | {}", local_cell_1, local_cell_2);

        (format!("{}{}\0", local_line_str, station_line_str), color)
    };

    if let Ok(mut text) = BANNER_TEXT.lock() {
        *text = format!("\u{200B}{}", banner_display_str.trim_end_matches('\0'));
    }

    (*banner_pane1_bg_ptr).set_visible(streamer_mode);
    with_panes(&mut |i, pane| {
        let pane_tb = pane.as_textbox();
        pane_tb.set_text_string(&format!("\u{200B}{}", banner_display_str));
        pane_tb.set_color(color.0, color.1, color.2, color.3);
        if streamer_mode {
            pane_tb.line_space = 0.0;
            pane_tb.char_space = 0.0;
            if i == 0 {
                pane_tb.font_size_x = 41.0;
                pane_tb.font_size_y = 71.0;
                (*pane_tb.p_material).set_color_int(0, 250, 173, 0, 0);
                (*pane_tb.p_material).set_color_int(1, 0, 0, 0, 255);
                pane_tb.text_position = 0;
            } else {
                pane_tb.font_size_x = 40.96;
                pane_tb.font_size_y = 70.4;
                (*pane_tb.p_material).set_color_int(0, 0, 0, 0, 0);
                (*pane_tb.p_material).set_color_int(1, 197, 197, 197, 255);
                pane_tb.text_position = 8;
            }
        } else {
            pane_tb.font_size_x = 25.48;
            pane_tb.font_size_y = 51.0;
            pane_tb.line_space = -8.0;
            pane_tb.char_space = 1.0;

            pane_tb.set_default_material_colors();
            pane_tb.set_text_alignment(HorizontalPosition::Center, VerticalPosition::Center);
        }
        pane_tb.flags |= 1 << PaneFlag::IsGlobalMatrixDirty as u8;
        pane_tb.bits |= 1 << TextBoxFlag::IsPTDirty as u8;
    });
    true
}

/// Elite Smash on/off flag and header of the CSS object (13.0.5). The CSS
/// update calls the game's elite toggle with itself; that toggle reads
/// `css+0x16a` and plays `black_base_vip` on the part behind `css+0x1a0` and
/// `title_off` on the normal title (the one `update_css_ui` writes to).
const CSS_ELITE_ACTIVE_OFFSET: u64 = 0x16a;
const CSS_ELITE_HEADER_OFFSET: u64 = 0x1a0;

pub unsafe fn is_css_elite_active(css: u64) -> bool {
    *((css + CSS_ELITE_ACTIVE_OFFSET) as *const u8) != 0
}

/// A real pane has a short printable ASCII name.
unsafe fn looks_like_pane(ptr: u64) -> bool {
    // heap objects are 8-byte aligned and live in the 39-bit user address
    // space; anything else is not a pane
    if ptr < 0x1000_0000 || ptr >= (1 << 39) || ptr & 7 != 0 {
        return false;
    }
    let name = (*(ptr as *const Pane)).get_name();
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_graphic())
}

/// `css+0x1a0` -> list -> entry; `entry+0x10` is the layout handle the game
/// plays `black_base_vip` on (the play-animation function reads the layout at
/// `handle+8`). Like the title handle at `css+0xe58`, the handle keeps its
/// root pane at `+0x10`.
unsafe fn elite_header_root(css: u64) -> Option<&'static mut Pane> {
    let list = *((css + CSS_ELITE_HEADER_OFFSET) as *const u64);
    if list == 0 {
        return None;
    }
    let entry = *(list as *const u64);
    if entry == 0 {
        return None;
    }
    let handle = *((entry + 0x10) as *const u64);
    if handle == 0 {
        return None;
    }
    let pane = *((handle + 0x10) as *const u64);
    if looks_like_pane(pane) {
        return Some(&mut *(pane as *mut Pane));
    }
    None
}

/// Text boxes under `root` that hold the header title: the ones whose name
/// mentions "title" (shadow copies included). If none is named like that, every
/// visible text box with some text in it (the header only holds its title).
/// The tree is walked without recursion.
unsafe fn find_title_text_boxes(root: &Pane, textbox_vtable: u64) -> Vec<*mut Pane> {
    let mut named = Vec::new();
    let mut visible = Vec::new();
    let mut stack = vec![root as *const Pane as *mut Pane];
    let mut visited = 0;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > ELITE_HEADER_MAX_PANES {
            break;
        }
        let pane = &mut *node;
        if pane.vtable == textbox_vtable {
            if pane.get_name().to_lowercase().contains("title") {
                named.push(node);
            } else if pane.is_visible() {
                let tb = pane.as_textbox();
                if !tb.text_buf.is_null() && tb.text_len > 0 {
                    visible.push(node);
                }
            }
        }
        let mut child = pane.children();
        while let Some(c) = child {
            stack.push(c as *mut Pane);
            child = c.next();
        }
    }
    if named.is_empty() {
        visible
    } else {
        named
    }
}

/// While Elite Smash is on, the game hides the normal title and shows its own
/// header ("Quickplay (Elite Smash)") instead. This writes the same banner
/// text into that header. Returns false when the header text could not be
/// found, so the caller can show the overlay panel instead.
pub unsafe fn update_elite_banner(css: u64) -> bool {
    let textbox_vtable = TEXTBOX_VTABLE.load(Ordering::Relaxed);
    if textbox_vtable == 0 {
        return false;
    }
    let Some(root) = elite_header_root(css) else {
        return false;
    };
    let panes = find_title_text_boxes(root, textbox_vtable);

    if ELITE_HEADER_DUMPS_DONE.load(Ordering::Relaxed) < MAX_ELITE_HEADER_DUMPS {
        ELITE_HEADER_DUMPS_DONE.fetch_add(1, Ordering::Relaxed);
        crate::utils::log_event(&format!(
            "elite header layout ({} title text boxes):\n{}",
            panes.len(),
            root.tree_string(150)
        ));
    }
    if panes.is_empty() {
        return false;
    }
    // streamer mode keeps the game's own header
    if STREAMER_MODE.load(Ordering::SeqCst) {
        return true;
    }
    let Ok(text) = BANNER_TEXT.lock().map(|t| t.clone()) else {
        return false;
    };
    if text.is_empty() {
        return false;
    }
    for pane in panes {
        let tb = (*pane).as_textbox();
        if tb.text_buf.is_null() {
            continue;
        }
        tb.set_text_string(&text);
        tb.flags |= 1 << PaneFlag::IsGlobalMatrixDirty as u8;
        tb.bits |= 1 << TextBoxFlag::IsPTDirty as u8;
    }
    true
}

pub unsafe fn update_local_online_ui(pane_handle: *mut Pane) {
    NATIVE_POLLER.poll();
    let input_snapshot = NATIVE_POLLER.snapshot();
    let streamer_mode = poll_streamer_mode(&input_snapshot);
    let display_string = if streamer_mode {
        format!("{}", num_available_networks())
    } else {
        let toggle_overlay_buttons = check_overlay_toggle_buttons_pressed(&input_snapshot);
        if !crate::ui::overlay::is_window_interactable() && toggle_overlay_buttons.is_empty() {
            LatencySliderManager::instance().poll(
                &input_snapshot,
                ninput::Buttons::LEFT,
                ninput::Buttons::RIGHT,
            );
        }
        LatencySliderManager::instance()
            .selected_latency()
            .to_string()
    };
    (*pane_handle)
        .as_textbox()
        .set_text_string(display_string.as_str());
}

pub unsafe fn update_online_arena_ui(pane_handle: *mut Pane, room_id: String) {
    NATIVE_POLLER.poll();
    let input_snapshot = NATIVE_POLLER.snapshot();
    let streamer_mode = poll_streamer_mode(&input_snapshot);

    let pane_tb = (*pane_handle).as_textbox();
    if streamer_mode {
        pane_tb.pos_y = -114.0;
        pane_tb.flags |= 1 << PaneFlag::IsGlobalMatrixDirty as u8;
        pane_tb.bits |= 1 << TextBoxFlag::IsPTDirty as u8;
        (*pane_tb.p_material).set_color_int(0, 0, 0, 0, 0);
        (*pane_tb.p_material).set_color_int(1, 62, 164, 164, 255);
        pane_tb.set_color(255, 255, 255, 255);
        pane_tb.set_text_string(&format!("ID: {}", room_id));
        return;
    }

    let toggle_overlay_buttons = check_overlay_toggle_buttons_pressed(&input_snapshot);
    if !crate::ui::overlay::is_window_interactable() && toggle_overlay_buttons.is_empty() {
        LatencySliderManager::instance().poll(
            &input_snapshot,
            ninput::Buttons::LEFT,
            ninput::Buttons::RIGHT,
        );
        RenderProfileManager::instance().poll(
            &input_snapshot,
            ninput::Buttons::DOWN,
            ninput::Buttons::UP,
        );
    }

    let mut station_lines = String::new();
    let stations = StationConnectionManager::get_connected_stations();
    for station in stations.iter() {
        let station_ping = station.get_rtt();
        let station_latency = station.get_latency();
        let station_rp = station.get_render_profile();
        let station_latency_str = station_latency
            .map(|l| l.to_string())
            .unwrap_or_else(|| String::from("---"));
        let station_ping_str =
            format_ping_with_interface(station_ping, station.get_network_interface_type());
        let station_rp_str = station_rp
            .map(|p| p.to_string())
            .unwrap_or_else(|| String::from("---"));
        let opp_name = station.get_main_account_name().unwrap_or_else(|| "???");
        let line = format!(
            "\n{}: {} | {} ({})",
            opp_name, station_rp_str, station_latency_str, station_ping_str
        );
        station_lines.push_str(line.as_str());
    }

    let latency = LatencySliderManager::instance().selected_latency();
    let rp = RenderProfileManager::instance().selected_render_profile();
    let rp_is_auto = RenderProfileManager::instance().is_auto_mode();
    let local_rp_str = if rp_is_auto {
        format!("Auto({})", rp)
    } else {
        rp.to_string()
    };
    let local_line_str = format!("\nYou: {} | {}", local_rp_str, latency.to_string());
    let room_id_str = format!("ROOM ID: {}", room_id);

    let (r, g, b, a) = match StationConnectionManager::get_network_stability() {
        NetworkStability::Stable => (0, 255, 0, 255),
        NetworkStability::Inconsistent => (255, 255, 0, 255),
        NetworkStability::Unstable => (255, 0, 0, 255),
    };

    pane_tb.pos_y = -115.0 - (22.5 * stations.len() as f32);
    pane_tb.flags |= 1 << PaneFlag::IsGlobalMatrixDirty as u8;
    pane_tb.bits |= 1 << TextBoxFlag::IsPTDirty as u8;
    pane_tb.set_default_material_colors();
    pane_tb.set_color(r, g, b, a);
    pane_tb.set_text_string(&format!(
        "{}{}{}",
        room_id_str, local_line_str, station_lines
    ));
}

//unsafe fn set_arena_msg_pane_text(msg_pane_root: &mut Pane, italics: bool, msg: &str) {
//    let r = msg_pane_root.children().unwrap();
//    let normal_tb = r.children().unwrap();
//    normal_tb.set_visible(!italics);
//    let italics_tb = normal_tb.next().unwrap();
//    italics_tb.set_visible(italics);
//
//    let tb = match italics {
//        true => italics_tb,
//        false => normal_tb,
//    };
//    let tb = tb.as_textbox();
//    tb.set_visible(true);
//    tb.set_influenced_alpha(false);
//    tb.alpha = 255;
//    tb.global_alpha = 255;
//    tb.set_default_material_colors();
//    tb.set_color(255, 255, 255, 255);
//    tb.set_text_string(msg);
//}
//
//unsafe fn handle_arena_layout(root_pane: &Pane) {
//    let r = root_pane.find_child("set_parts_logw", true).unwrap();
//    let r = r.children().unwrap();
//    let r = r.children().unwrap();
//    let r = r.traverse_forward(3).unwrap();
//    let new_msg_pane_root = r.children().unwrap();
//    let curr_msg_pane_holder = new_msg_pane_root.next().unwrap();
//    let old_msg_pane_holder = curr_msg_pane_holder.next().unwrap();
//
//    for holder in [&curr_msg_pane_holder, &old_msg_pane_holder] {
//        let mut current = holder.children();
//        while let Some(msg_pane_root) = current {
//            set_arena_msg_pane_text(msg_pane_root, true, "TEST 01");
//            current = msg_pane_root.next();
//        }
//    }
//    set_arena_msg_pane_text(new_msg_pane_root, false, "TEST NEW");
//}
//
//#[skyline::hook(offset = 0x4b640, inline)]
//unsafe fn on_draw_ui2d(ctx: &InlineCtx) {
//    if !is_online() || is_in_game() {
//        return;
//    }
//    let layout = ctx.registers[0].x() as *mut Layout;
//    let layout_name = skyline::from_c_str((*layout).layout_name);
//    let root_pane = (*layout).root_pane;
//    let root_pane = &*root_pane;
//
//    if layout_name == "online_buddy" {
//        handle_arena_layout(root_pane);
//    }
//}
//
//pub fn install() {
//    skyline::install_hook!(on_draw_ui2d);
//}
