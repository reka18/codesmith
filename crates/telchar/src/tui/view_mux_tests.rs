//! How a drawn frame looks inside GNU screen and in 256-color mode, and
//! where the multiplexer fix shows (D83).

use super::*;
use crate::tui::app::App;
use crate::tui::mux::{Colors, Hint, Output};
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use unicode_width::UnicodeWidthStr;

fn frame(a: &App, w: u16, h: u16) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| draw(f, a)).unwrap();
    t.backend().buffer().clone()
}

fn rows(buf: &Buffer) -> Vec<String> {
    let a = buf.area;
    (0..a.height)
        .map(|y| (0..a.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

/// The idle title's hammer cell.
fn hammer(buf: &Buffer) -> &ratatui::buffer::Cell {
    buf.content
        .iter()
        .find(|c| c.symbol().starts_with('\u{2692}'))
        .expect("the idle title's hammer")
}

#[test]
fn the_hammer_keeps_its_selector_outside_screen() {
    let a = App::new();
    let buf = frame(&a, 80, 12);
    assert_eq!(hammer(&buf).symbol(), HAMMER);
    assert_eq!(hammer(&buf).symbol().width(), 1);
}

#[test]
fn inside_screen_the_hammer_is_plain_and_still_one_column() {
    for colors in [Colors::Auto, Colors::Truecolor, Colors::Indexed] {
        let mut a = App::new();
        a.output = Output::new(colors, true);
        let buf = frame(&a, 80, 12);
        assert_eq!(hammer(&buf).symbol(), "\u{2692}", "{colors:?}");
        assert_eq!(hammer(&buf).symbol().width(), 1);
        // Regression: no row carries a selector, so none overflows.
        assert!(rows(&buf).iter().all(|r| !r.contains('\u{FE0E}')));
    }
}

/// A transcript with syntax-highlighted code, a tool call, a notice and
/// an error: the theme's, the highlighter's and the hammer's colors.
fn colorful() -> App {
    let mut a = App::new();
    a.entries = vec![
        Entry::User("show me".into()),
        Entry::Assistant(
            "Some **bold** and `code`:\n\n```rust\nfn main() { let x = 1; }\n```\n".into(),
        ),
        Entry::Tool(crate::tui::app::Tool {
            id: "1".into(),
            name: "edit".into(),
            detail: "src/main.rs".into(),
            result: Some(("+1 -1".into(), false)),
            ..Default::default()
        }),
        Entry::Notice("a notice".into()),
        Entry::Error("an error".into()),
    ];
    a
}

fn rgb_cells(buf: &Buffer) -> usize {
    buf.content
        .iter()
        .filter(|c| {
            [c.fg, c.bg, c.underline_color]
                .iter()
                .any(|k| matches!(k, Color::Rgb(..)))
        })
        .count()
}

#[test]
fn a_frame_in_256_mode_has_no_rgb_colors() {
    let mut a = colorful();
    let before = frame(&a, 80, 30);
    assert!(rgb_cells(&before) > 0, "the theme draws 24-bit colors");
    a.output = Output::new(Colors::Indexed, false);
    let after = frame(&a, 80, 30);
    assert_eq!(rgb_cells(&after), 0);
    // Same text, only the colors change.
    assert_eq!(rows(&before), rows(&after));
    // And it's busy too: the forge animation's colors.
    a.busy = true;
    assert_eq!(rgb_cells(&frame(&a, 80, 30)), 0);
}

#[test]
fn screen_with_truecolor_on_keeps_24_bit_colors() {
    let mut a = colorful();
    a.output = Output::new(Colors::Truecolor, true);
    assert!(rgb_cells(&frame(&a, 80, 30)) > 0);
}

fn hinted() -> (App, Hint) {
    let h = Hint {
        note: "screen drops 24-bit color. Run this for screens started later \
               (Ctrl-A :truecolor on for this one):"
            .into(),
        command: "echo 'truecolor on' >> ~/.screenrc".into(),
    };
    let mut a = App::new();
    a.entries = vec![Entry::ColorHint(h.clone()), Entry::Notice("later".into())];
    (a, h)
}

#[test]
fn the_fix_shows_right_under_the_header_in_two_rows() {
    let (a, h) = hinted();
    let r = rows(&frame(&a, 120, 14));
    assert!(r[0].contains("Telchar"), "{r:#?}");
    assert!(r[1].contains(&h.note), "{r:#?}");
    assert!(r[2].contains(&format!("  {}", h.command)), "{r:#?}");
    assert!(r[3].contains("later"), "{r:#?}");
}

#[test]
fn at_narrow_widths_the_fix_is_clipped_not_wrapped() {
    let (a, h) = hinted();
    for w in [20u16, 30, 36, 38, 40, 50, 60, 80] {
        let r = rows(&frame(&a, w, 14));
        // Transcript lines are laid out four columns narrower than the frame.
        let room = w as usize - 4;
        let note = r[1].trim_end();
        assert!(
            note.trim_start().starts_with("screen drops"),
            "at {w}: {r:#?}"
        );
        if h.note.width() > room {
            assert!(note.ends_with('…'), "at {w}: {note:?}");
        }
        let command = r[2].trim();
        if h.command.width() <= room {
            assert_eq!(command, h.command, "whole at {w}");
        } else {
            assert!(
                h.command.starts_with(command),
                "clipped at {w}: {command:?}"
            );
        }
        // Nothing of the hint spills into the row after it.
        assert!(r[3].contains("later"), "at {w}: {r:#?}");
    }
}
