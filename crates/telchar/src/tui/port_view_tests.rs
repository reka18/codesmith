use super::*;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn key(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn typed(v: &mut PortView, s: &str) {
    for c in s.chars() {
        assert_eq!(v.key(&key(KeyCode::Char(c))), Outcome::Nothing);
    }
}

fn view() -> PortView {
    PortView::new(
        "omlx",
        "oMLX (local)",
        "oMLX (local) isn't answering on port 8000.",
    )
}

fn text(v: &PortView) -> String {
    v.lines()
        .iter()
        .map(|l| {
            l.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_port_is_checked_on_enter() {
    let mut v = view();
    assert!(text(&v).contains("isn't answering on port 8000"));
    assert!(text(&v).contains("Which port is it on?"));
    typed(&mut v, "8001");
    assert_eq!(
        v.key(&key(KeyCode::Enter)),
        Outcome::Check {
            base: "http://127.0.0.1:8001/v1".into(),
            port: "8001".into()
        }
    );
    assert!(text(&v).contains("Checking 8001"), "{}", text(&v));
    // While it's checked, keys wait; Esc still cancels.
    assert_eq!(v.key(&key(KeyCode::Char('9'))), Outcome::Nothing);
    assert_eq!(v.typed, "8001");
    // Nothing there: asked again, with why.
    v.failed("Nothing is answering on 8001.".into());
    assert!(text(&v).contains("Nothing is answering on 8001."));
    for _ in 0..4 {
        v.key(&key(KeyCode::Backspace));
    }
    typed(&mut v, "studio.local:8000");
    assert_eq!(
        v.key(&key(KeyCode::Enter)),
        Outcome::Check {
            base: "http://studio.local:8000/v1".into(),
            port: "studio.local:8000".into()
        }
    );
}

#[test]
fn a_bad_port_is_refused_without_asking_anything() {
    for bad in ["", "0", "65536", "abc", "80 80", "host:"] {
        let mut v = view();
        v.paste(bad);
        assert_eq!(v.key(&key(KeyCode::Enter)), Outcome::Nothing, "{bad:?}");
        let e = v.error.clone().unwrap_or_else(|| panic!("{bad:?}"));
        assert!(text(&v).contains(&e));
        assert!(v.checking.is_none());
    }
}

#[test]
fn esc_and_ctrl_c_cancel() {
    let mut v = view();
    typed(&mut v, "80");
    assert_eq!(v.key(&key(KeyCode::Esc)), Outcome::Close);
    let mut v = view();
    assert_eq!(
        v.key(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Outcome::Close
    );
}

#[test]
fn pastes_and_typing_stay_one_bounded_printable_line() {
    let mut v = view();
    v.paste("80\u{1b}[2J01\nrest");
    assert_eq!(v.typed, "80[2J01");
    let mut v = view();
    v.paste(&"9".repeat(10_000));
    assert_eq!(v.typed.chars().count(), 255);
    let mut v = view();
    typed(&mut v, "8001");
    v.key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(v.typed, "");
    // Control and Alt chords type nothing.
    v.key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
    assert_eq!(v.typed, "");
}
