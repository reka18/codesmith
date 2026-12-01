//! The dialog that asks which port a local server listens on, when
//! choosing it in `/provider` finds nothing of its kind at its default
//! address (oMLX's 8000, which vLLM uses too). One field: a port, or
//! `host:port` for a server on another machine. Enter checks it (the
//! runner asks the server and reports back with [`PortView::failed`]),
//! Esc cancels. The keyboard drives it all.

use super::theme;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// What a key asks the runner to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Nothing,
    Close,
    /// Ask the server at this base URL (`http://host:port/v1`).
    Check {
        base: String,
        port: String,
    },
}

/// Longest answer kept: a host name and a port.
const MAX_TYPED: usize = 255;

#[derive(Debug, Clone, PartialEq)]
pub struct PortView {
    /// The provider asked about, and its name.
    pub provider: String,
    pub name: String,
    /// Why it's asked: "oMLX isn't answering on port 8000."
    pub reason: String,
    pub typed: String,
    /// Why the last answer didn't do.
    pub error: Option<String>,
    /// An answer is being checked.
    pub checking: Option<String>,
}

impl PortView {
    pub fn new(provider: &str, name: &str, reason: &str) -> PortView {
        PortView {
            provider: provider.into(),
            name: name.into(),
            reason: reason.into(),
            typed: String::new(),
            error: None,
            checking: None,
        }
    }

    pub fn title(&self) -> String {
        format!("Connect {}", self.name)
    }

    /// What was typed: added to the field (one line, printable).
    pub fn paste(&mut self, s: &str) {
        if self.checking.is_some() {
            return;
        }
        let line = s.lines().next().unwrap_or("");
        for c in line.chars().filter(|c| !c.is_control()) {
            if self.typed.chars().count() < MAX_TYPED {
                self.typed.push(c);
            }
        }
    }

    /// The check of `port` found nothing usable there: ask again.
    pub fn failed(&mut self, error: String) {
        self.checking = None;
        self.error = Some(error);
    }

    pub fn key(&mut self, k: &KeyEvent) -> Outcome {
        if k.code == KeyCode::Esc
            || (k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL))
        {
            return Outcome::Close;
        }
        if self.checking.is_some() {
            return Outcome::Nothing;
        }
        match k.code {
            KeyCode::Enter => match telchar_core::providers::local::base_from_port(&self.typed) {
                Ok(base) => {
                    let port = self.typed.trim().to_string();
                    self.error = None;
                    self.checking = Some(port.clone());
                    return Outcome::Check { base, port };
                }
                Err(e) => self.error = Some(e),
            },
            KeyCode::Backspace => {
                self.typed.pop();
            }
            KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.typed.clear();
            }
            KeyCode::Char(c)
                if !k.modifiers.contains(KeyModifiers::CONTROL)
                    && !k.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.paste(&c.to_string());
            }
            _ => {}
        }
        Outcome::Nothing
    }

    pub fn lines(&self) -> Vec<Line<'static>> {
        let p = theme::current();
        let fg = |c| Style::default().fg(c);
        let safe = |s: &str| super::view::display_safe(s);
        let mut out = vec![
            Line::from(Span::styled(safe(&self.reason), fg(p.dialog_text))),
            Line::from(Span::styled(
                "Which port is it on? A port (8001), or host:port for another machine.",
                fg(p.dialog_muted),
            )),
            Line::default(),
            Line::from(vec![
                Span::styled("Port ", fg(p.dialog_muted)),
                Span::styled(
                    format!("{}▏", safe(&self.typed)),
                    fg(p.accent).add_modifier(Modifier::BOLD),
                ),
            ]),
        ];
        if let Some(port) = &self.checking {
            out.push(Line::default());
            out.push(Line::from(Span::styled(
                format!("Checking {}…", safe(port)),
                fg(p.dialog_muted),
            )));
        } else if let Some(e) = &self.error {
            out.push(Line::default());
            out.push(Line::from(Span::styled(safe(e), fg(p.error))));
        }
        out.push(Line::default());
        out.push(Line::from(vec![
            Span::styled("check", fg(p.dialog_text)),
            Span::styled(" enter   ", fg(p.dialog_muted)),
            Span::styled("cancel", fg(p.dialog_text)),
            Span::styled(" esc", fg(p.dialog_muted)),
        ]));
        out
    }
}

#[cfg(test)]
#[path = "port_view_tests.rs"]
mod tests;
