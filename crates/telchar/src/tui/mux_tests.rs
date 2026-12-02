//! Tests for drawing inside multiplexers (D83). Nothing here reads the real
//! environment, config or rc files: each test gives its own.

use super::*;
use ratatui::layout::Rect;
use std::collections::HashMap;
use unicode_width::UnicodeWidthStr;

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let m: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |k| m.get(k).cloned()
}

// --- The 256-color mapping ---

#[test]
fn rgb_corners_map_to_the_cube_corners() {
    assert_eq!(nearest_256(0, 0, 0), 16);
    assert_eq!(nearest_256(255, 255, 255), 231);
    assert_eq!(nearest_256(255, 0, 0), 196);
    assert_eq!(nearest_256(0, 255, 0), 46);
    assert_eq!(nearest_256(0, 0, 255), 21);
    assert_eq!(nearest_256(255, 255, 0), 226);
    assert_eq!(nearest_256(0, 255, 255), 51);
    assert_eq!(nearest_256(255, 0, 255), 201);
}

#[test]
fn grays_use_the_gray_ramp() {
    assert_eq!(nearest_256(8, 8, 8), 232);
    assert_eq!(nearest_256(128, 128, 128), 244);
    assert_eq!(nearest_256(238, 238, 238), 255);
    assert_eq!(nearest_256(50, 50, 50), 236);
    assert_eq!(nearest_256(50, 51, 49), 236, "near-gray too");
    // Just past the ramp's ends, the cube's black and white are nearer.
    assert_eq!(nearest_256(1, 1, 1), 16);
    assert_eq!(nearest_256(254, 254, 254), 231);
}

#[test]
fn values_either_side_of_a_cube_midpoint_split_between_its_neighbours() {
    // Blue between levels 0 and 95 (midpoint 47.5), red and green fixed.
    assert_eq!(nearest_256(255, 0, 47), 196);
    assert_eq!(nearest_256(255, 0, 48), 197);
    // Green between 215 and 255 (midpoint 235).
    assert_eq!(nearest_256(0, 235, 0), 40);
    assert_eq!(nearest_256(0, 236, 0), 46);
}

#[test]
fn the_low_sixteen_are_never_chosen() {
    // Exactly xterm's colors 1, 9 and 15: still a cube or ramp index.
    for (r, g, b) in [(205, 0, 0), (255, 0, 0), (255, 255, 255), (229, 229, 229)] {
        assert!(nearest_256(r, g, b) >= 16, "{r},{g},{b}");
    }
}

/// Bounded property: every 256-color index above 15 maps to itself, and a
/// lattice of RGB values (every channel in steps of 7, plus random values
/// from a fixed seed) maps into 16..=255 to a color no farther than any
/// other candidate.
#[test]
fn every_rgb_maps_into_the_cube_or_ramp_and_indices_map_to_themselves() {
    for i in 16..=255u8 {
        let (r, g, b) = xterm_rgb(i);
        assert_eq!(nearest_256(r, g, b), i, "index {i}");
    }
    let check = |r: u8, g: u8, b: u8| {
        let i = nearest_256(r, g, b);
        assert!((16..=255).contains(&i));
        let d = distance((r, g, b), xterm_rgb(i));
        // No other candidate is strictly nearer (spot-check the ramp ends
        // and the cube corners alongside the search's own answer).
        for j in [16u8, 21, 46, 196, 231, 232, 255] {
            assert!(
                d <= distance((r, g, b), xterm_rgb(j)),
                "{r},{g},{b} -> {i} vs {j}"
            );
        }
    };
    for r in (0..=255u8).step_by(7) {
        for g in (0..=255u8).step_by(7) {
            for b in (0..=255u8).step_by(7) {
                check(r, g, b);
            }
        }
    }
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    for _ in 0..2000 {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        let v = seed.wrapping_mul(0x2545_f491_4f6c_dd1d);
        check(v as u8, (v >> 8) as u8, (v >> 16) as u8);
    }
}

// --- Detecting screen ---

#[test]
fn sty_means_screen() {
    assert!(inside_screen(env(&[("STY", "1234.pts-0.host")])));
    // Even with tmux's variable too (tmux run inside screen).
    assert!(inside_screen(env(&[
        ("STY", "1.x"),
        ("TMUX", "/tmp/t,1,0")
    ])));
}

#[test]
fn a_screen_term_without_tmux_means_screen() {
    assert!(inside_screen(env(&[("TERM", "screen")])));
    assert!(inside_screen(env(&[("TERM", "screen.xterm-256color")])));
    assert!(inside_screen(env(&[("TERM", "screen-256color")])));
}

#[test]
fn tmux_with_a_screen_term_is_not_screen() {
    assert!(!inside_screen(env(&[
        ("TERM", "screen-256color"),
        ("TMUX", "/tmp/tmux-501/default,123,0"),
    ])));
}

#[test]
fn neither_is_not_screen() {
    assert!(!inside_screen(env(&[])));
    assert!(!inside_screen(env(&[("TERM", "xterm-256color")])));
    assert!(!inside_screen(env(&[
        ("TERM", "tmux-256color"),
        ("TMUX", "x")
    ])));
    // Empty values count as unset.
    assert!(!inside_screen(env(&[("STY", ""), ("TERM", "xterm")])));
    assert!(
        !inside_screen(env(&[("TERM", "myscreen")])),
        "a prefix only"
    );
}

// --- tui.colors ---

/// Regression (D83): colors come from the config alone. Screen never turns
/// 256 colors on, since one with `truecolor on` would be stuck with them.
#[test]
fn only_the_config_chooses_256_colors_never_screen() {
    for screen in [true, false] {
        assert!(!Output::new(Colors::Truecolor, screen).indexed);
        assert!(!Output::new(Colors::default(), screen).indexed);
        assert!(Output::new(Colors::Indexed, screen).indexed);
        // The hammer follows screen alone.
        assert_eq!(Output::new(Colors::Truecolor, screen).screen, screen);
        assert_eq!(Output::new(Colors::Indexed, screen).screen, screen);
    }
    assert_eq!(Output::new(Colors::default(), false), Output::default());
}

#[test]
fn the_config_reads_truecolor_and_256() {
    use super::super::settings::load;
    use serde_json::json;
    let colors = |v: serde_json::Value| load(&json!({ "colors": v }));
    assert_eq!(load(&json!({})).0.colors, Colors::Truecolor, "the default");
    assert_eq!(colors(json!("truecolor")).0.colors, Colors::Truecolor);
    assert_eq!(colors(json!("256")).0.colors, Colors::Indexed);
    assert_eq!(colors(json!(256)).0.colors, Colors::Indexed);
    // `auto` is gone: nothing is guessed.
    for bad in [
        json!("auto"),
        json!("24bit"),
        json!(true),
        json!(16),
        json!(""),
        json!("TrueColor"),
    ] {
        let (s, e) = colors(bad.clone());
        assert_eq!(s.colors, Colors::Truecolor, "{bad}");
        assert_eq!(e, ["tui.colors: must be \"truecolor\" or \"256\""], "{bad}");
    }
}

// --- Adapting a frame ---

#[test]
fn a_frame_in_256_mode_keeps_no_rgb_color() {
    let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
    buf[(0, 0)].fg = Color::Rgb(255, 0, 0);
    buf[(0, 0)].bg = Color::Rgb(0, 0, 0);
    buf[(0, 0)].underline_color = Color::Rgb(128, 128, 128);
    buf[(1, 0)].fg = Color::Indexed(3);
    buf[(2, 0)].fg = Color::Yellow;
    adapt(&mut buf, Output::new(Colors::Indexed, false));
    assert_eq!(buf[(0, 0)].fg, Color::Indexed(196));
    assert_eq!(buf[(0, 0)].bg, Color::Indexed(16));
    assert_eq!(buf[(0, 0)].underline_color, Color::Indexed(244));
    // Colors that are not 24-bit stay as they were.
    assert_eq!(buf[(1, 0)].fg, Color::Indexed(3));
    assert_eq!(buf[(2, 0)].fg, Color::Yellow);
    assert_eq!(buf[(2, 0)].bg, Color::Reset);
}

#[test]
fn truecolor_leaves_the_frame_alone() {
    let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
    buf[(0, 0)].fg = Color::Rgb(1, 2, 3);
    buf[(1, 0)].set_symbol("\u{2692}\u{FE0E}");
    let before = buf.clone();
    adapt(&mut buf, Output::default());
    assert_eq!(buf, before);
    // Screen with truecolor on: colors stay, the selector goes.
    adapt(&mut buf, Output::new(Colors::Truecolor, true));
    assert_eq!(buf[(0, 0)].fg, Color::Rgb(1, 2, 3));
    assert_eq!(buf[(1, 0)].symbol(), "\u{2692}");
}

#[test]
fn the_selector_goes_only_inside_screen_and_the_width_stays_one() {
    let hammer = "\u{2692}\u{FE0E}";
    let mut buf = Buffer::empty(Rect::new(0, 0, 1, 1));
    buf[(0, 0)].set_symbol(hammer);
    adapt(&mut buf, Output::new(Colors::Indexed, false));
    assert_eq!(buf[(0, 0)].symbol(), hammer);
    assert_eq!(buf[(0, 0)].symbol().width(), 1);
    adapt(&mut buf, Output::new(Colors::Truecolor, true));
    assert_eq!(buf[(0, 0)].symbol(), "\u{2692}");
    assert_eq!(buf[(0, 0)].symbol().width(), 1);
    // A lone selector becomes a space, never an empty cell.
    buf[(0, 0)].set_symbol("\u{FE0E}");
    adapt(&mut buf, Output::new(Colors::Truecolor, true));
    assert_eq!(buf[(0, 0)].symbol(), " ");
}

#[test]
fn the_cache_gives_the_same_answer_as_the_search_past_its_size() {
    let mut cache = Cache::default();
    for round in 0..2 {
        for v in 0..200u8 {
            let c = (v, 255 - v, v / 2);
            assert_eq!(
                cache.map(Color::Rgb(c.0, c.1, c.2)),
                Color::Indexed(nearest_256(c.0, c.1, c.2)),
                "round {round}"
            );
        }
    }
    assert!(cache.0.len() <= 64);
}
