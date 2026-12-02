use super::*;
use ratatui::crossterm::event::Event;

fn k(code: KeyCode, m: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, m))
}

fn ch(c: char) -> Event {
    k(KeyCode::Char(c), KeyModifiers::NONE)
}

fn alt(c: char) -> Event {
    k(KeyCode::Char(c), KeyModifiers::ALT)
}

fn bel() -> Event {
    k(KeyCode::Char('g'), KeyModifiers::CONTROL)
}

/// `bytes` as crossterm reads them, to events: `ESC x` as Alt+x, BEL as
/// Ctrl+G.
fn events(bytes: &str) -> Vec<Event> {
    let mut out = vec![];
    let mut it = bytes.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => match it.next() {
                Some(n) => out.push(alt(n)),
                None => out.push(k(KeyCode::Esc, KeyModifiers::NONE)),
            },
            '\x07' => out.push(bel()),
            c => out.push(ch(c)),
        }
    }
    out
}

/// What the app gets from `evs`, `gap` apart, then after a quiet spell.
fn run(evs: Vec<Event>, gap: Duration) -> Vec<Event> {
    let mut f = Filter::default();
    let mut now = Instant::now();
    let mut out = vec![];
    for e in evs {
        out.extend(f.push(e, now));
        now += gap;
    }
    out.extend(f.expire(now + GAP * 2));
    out
}

fn text(evs: &[Event]) -> String {
    evs.iter()
        .filter_map(|e| match e {
            Event::Key(k) => match k.code {
                KeyCode::Char(c) => Some(c),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

const FAST: Duration = Duration::from_micros(10);

#[test]
fn a_late_color_reply_is_dropped_bel_or_st_terminated() {
    for reply in [
        "\x1b]11;rgb:0000/0000/0000\x07",
        "\x1b]11;rgb:ffff/ffff/ffff\x1b\\",
        "\x1b]10;rgb:00/00/00\x07\x1b]4;1;rgb:cdcd/0000/0000\x07",
    ] {
        assert!(run(events(reply), FAST).is_empty(), "{reply:?}");
        // Around typing: only the typing comes through.
        let mut evs = events("ab");
        evs.extend(events(reply));
        evs.extend(events("cd"));
        assert_eq!(text(&run(evs, FAST)), "abcd", "{reply:?}");
    }
}

#[test]
fn a_reply_split_across_reads_is_dropped() {
    // ESC alone at the end of one read, the rest in the next.
    let mut f = Filter::default();
    let now = Instant::now();
    let mut out = f.push(k(KeyCode::Esc, KeyModifiers::NONE), now);
    for e in events("]11;rgb:0000/0000/0000\x07") {
        out.extend(f.push(e, now + Duration::from_millis(5)));
    }
    out.extend(f.expire(now + Duration::from_secs(1)));
    assert!(out.is_empty(), "{out:?}");
    // Two reads with a short pause inside the body.
    let evs = events("\x1b]11;rgb:00");
    let mut f = Filter::default();
    let mut out = vec![];
    for e in evs {
        out.extend(f.push(e, now));
    }
    for e in events("00/0000/0000\x07") {
        out.extend(f.push(e, now + Duration::from_millis(20)));
    }
    out.extend(f.expire(now + Duration::from_secs(1)));
    assert!(out.is_empty(), "{out:?}");
}

#[test]
fn typing_with_brackets_and_alt_keys_still_works() {
    // A plain ] is typing.
    assert_eq!(text(&run(events("a]1;b]"), FAST)), "a]1;b]");
    // Alt+] then typing that isn't a reply: everything comes through.
    let out = run(vec![alt(']'), ch('h'), ch('i')], FAST);
    assert_eq!(out.len(), 3);
    // Alt+] then digits a person types, slowly: through, in order.
    let out = run(vec![alt(']'), ch('1'), ch('2')], Duration::from_millis(200));
    assert_eq!(out, vec![alt(']'), ch('1'), ch('2')]);
    // Alt+] with a reply-like start but Enter instead of an end: through.
    let mut evs = vec![alt(']'), ch('1'), ch(';')];
    evs.push(k(KeyCode::Enter, KeyModifiers::NONE));
    let out = run(evs.clone(), FAST);
    assert_eq!(out, evs);
    // Esc alone is still Esc, after the gap.
    let out = run(vec![k(KeyCode::Esc, KeyModifiers::NONE)], FAST);
    assert_eq!(out, vec![k(KeyCode::Esc, KeyModifiers::NONE)]);
    // Esc then a key: both, in order.
    let evs = vec![k(KeyCode::Esc, KeyModifiers::NONE), ch('x')];
    assert_eq!(run(evs.clone(), FAST), evs);
    // A BEL that ends no reply is a Ctrl+G key.
    assert_eq!(run(vec![alt(']'), bel()], FAST), vec![alt(']'), bel()]);
}

#[test]
fn nothing_is_lost_or_reordered_for_many_inputs() {
    // A bounded property check: random keys (no replies) come out as
    // they went in, at any speed.
    let alphabet: Vec<Event> = vec![
        ch('a'),
        ch(']'),
        ch('1'),
        ch(';'),
        alt(']'),
        alt('\\'),
        bel(),
        k(KeyCode::Esc, KeyModifiers::NONE),
        k(KeyCode::Enter, KeyModifiers::NONE),
        Event::Resize(80, 24),
    ];
    let mut seed: u32 = 0x1234_5678;
    for round in 0..3000 {
        let mut evs = vec![];
        for _ in 0..(seed % 12) {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            evs.push(alphabet[seed as usize % alphabet.len()].clone());
        }
        let out = run(evs.clone(), Duration::from_millis(100));
        assert_eq!(out, evs, "round {round}");
        // At full speed, whatever is dropped is a whole reply: what's left
        // is a subsequence, never something new.
        let fast = run(evs.clone(), FAST);
        let mut it = evs.iter();
        for e in &fast {
            assert!(it.any(|x| x == e), "round {round}: {fast:?} from {evs:?}");
        }
    }
}
