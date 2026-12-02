//! Terminal replies that arrive as keys. Telchar asks the terminal for
//! its colors at start (OSC 10, 11 and 4, see `theme::system`), and a
//! reply that comes after it stopped waiting is read by the input thread:
//! crossterm takes `ESC ]` for Alt+`]` and the rest for typed keys, so
//! `11;rgb:0000/0000/0000` would land in the prompt. This filter holds an
//! Alt+`]` and what follows it while it looks like such a reply
//! (`digits;text`, arriving all at once), drops it when its end (BEL, or
//! `ESC \`) comes, and lets it through unchanged when it turns out to be
//! typing. Device attribute and cursor position replies never get here:
//! crossterm keeps those to itself.

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::time::{Duration, Instant};

/// A reply arrives in one write; keys a person types are further apart.
pub const GAP: Duration = Duration::from_millis(50);

/// The longest reply body held (an OSC color reply is about 30 bytes).
const MAX_BODY: usize = 512;

#[derive(Debug, Default)]
pub struct Filter {
    held: Vec<Event>,
    body: String,
    last: Option<Instant>,
    /// An Esc is held to see whether `]` follows (a reply read in two
    /// parts, `ESC` then `]…`).
    esc: bool,
}

fn key(ev: &Event) -> Option<&KeyEvent> {
    match ev {
        Event::Key(k) if k.kind != KeyEventKind::Release => Some(k),
        _ => None,
    }
}

fn is_alt(k: &KeyEvent, c: char) -> bool {
    k.code == KeyCode::Char(c) && k.modifiers == KeyModifiers::ALT
}

/// The end of a reply: BEL (read as Ctrl+G) or ST (`ESC \`, Alt+`\`).
fn is_end(k: &KeyEvent) -> bool {
    (k.code == KeyCode::Char('g') && k.modifiers == KeyModifiers::CONTROL) || is_alt(k, '\\')
}

/// Whether `body` can still become `digits;text` (1 to 4 digits).
fn could_be_reply(body: &str) -> bool {
    match body.split_once(';') {
        None => body.len() <= 4 && body.bytes().all(|b| b.is_ascii_digit()),
        Some((n, rest)) => {
            (1..=4).contains(&n.len())
                && n.bytes().all(|b| b.is_ascii_digit())
                && rest.chars().all(|c| !c.is_control())
        }
    }
}

impl Filter {
    /// What to deliver after `ev`, read at `now`.
    pub fn push(&mut self, ev: Event, now: Instant) -> Vec<Event> {
        let mut out = self.expire(now);
        let Some(k) = key(&ev).copied() else {
            // Not a key (a resize, the wheel): through, around what's held.
            out.push(ev);
            return out;
        };
        if self.last.is_none() {
            if is_alt(&k, ']') || (k.code == KeyCode::Esc && k.modifiers.is_empty()) {
                self.esc = k.code == KeyCode::Esc;
                self.held.push(ev);
                self.last = Some(now);
                self.body.clear();
            } else {
                out.push(ev);
            }
            return out;
        }
        self.last = Some(now);
        if self.esc {
            if k.code == KeyCode::Char(']') && k.modifiers.is_empty() {
                self.esc = false;
                self.held.push(ev);
            } else {
                out.extend(self.flush());
                out.extend(self.push(ev, now));
            }
            return out;
        }
        if is_end(&k) {
            if self.body.contains(';') && could_be_reply(&self.body) {
                // A terminal reply: dropped whole.
                self.held.clear();
                self.body.clear();
                self.last = None;
            } else {
                out.extend(self.flush());
                out.push(ev);
            }
            return out;
        }
        let typed = match k.code {
            KeyCode::Char(c)
                if !k
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                Some(c)
            }
            _ => None,
        };
        if let Some(c) = typed {
            let mut next = self.body.clone();
            next.push(c);
            if next.len() <= MAX_BODY && could_be_reply(&next) {
                self.body = next;
                self.held.push(ev);
                return out;
            }
        }
        // Not a reply after all: what was held goes through as typed, and
        // this key is looked at afresh.
        out.extend(self.flush());
        out.extend(self.push(ev, now));
        out
    }

    /// What was held, once nothing more of it came in time: it was typing.
    pub fn expire(&mut self, now: Instant) -> Vec<Event> {
        match self.last {
            Some(t) if now.duration_since(t) >= GAP => self.flush(),
            _ => Vec::new(),
        }
    }

    fn flush(&mut self) -> Vec<Event> {
        self.last = None;
        self.esc = false;
        self.body.clear();
        std::mem::take(&mut self.held)
    }
}

#[cfg(test)]
#[path = "replies_tests.rs"]
mod tests;
