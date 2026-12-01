//! REMOVE-IN-1.1 (D76): this whole file goes in 1.1.0.
//!
//! How the TUI draws the rename's summary.

use super::*;
use crate::tui::app::App;
use ratatui::backend::TestBackend;
use ratatui::Terminal;

fn text(lines: &[Line]) -> Vec<String> {
    lines
        .iter()
        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect()
}

fn screen(a: &App, w: u16, h: u16) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| draw(f, a)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect()
}

/// The rename's summary is drawn in sections: the heading bold in the
/// notice colour, titles in the notice colour, details dim, bullets
/// wrapped under their text. REMOVE-IN-1.1 (D76)
#[test]
fn the_rename_summary_is_drawn_in_sections() {
    use std::path::PathBuf;
    let r = telchar_core::legacy::Report {
        moved: vec![(PathBuf::from("/h/codesmith"), PathBuf::from("/h/telchar"))],
        failed: vec!["couldn't rename /h/a to /h/b: denied; rename it yourself".into()],
        ..Default::default()
    };
    let s = telchar_core::legacy::summary(&r).unwrap();
    let p = theme::current();
    let lines = rename_lines(&s, 40);
    let shown = text(&lines);
    assert_eq!(shown[0], "CodeSmith is now Telchar");
    assert_eq!(
        lines[0].spans[0].style,
        fg(p.warning).add_modifier(Modifier::BOLD)
    );
    let at = |t: &str| {
        shown
            .iter()
            .position(|l| l == t)
            .unwrap_or_else(|| panic!("{t}: {shown:#?}"))
    };
    for title in ["Moved", "Not moved", "Change by hand", "Safe to delete"] {
        assert_eq!(lines[at(title)].spans[0].style, fg(p.warning), "{title}");
        assert_eq!(shown[at(title) - 1], "", "a blank line before {title}");
    }
    let bullet = at("  - /h/codesmith → /h/telchar");
    assert_eq!(lines[bullet].spans[0].style, dim());
    assert!(shown.iter().all(|l| l.chars().count() <= 40), "{shown:#?}");
    assert!(shown
        .iter()
        .any(|l| l.starts_with("    ") && !l.starts_with("     ")));
    // In the transcript, through the entry.
    let mut a = App::new();
    a.entries.push(Entry::Rename(s));
    let screen = screen(&a, 60, 50);
    assert!(
        screen
            .iter()
            .any(|r| r.trim() == "CodeSmith is now Telchar"),
        "{screen:#?}"
    );
    assert!(
        screen.iter().any(|r| r.trim() == "Change by hand"),
        "{screen:#?}"
    );
}
