//! `/web-search` (D86): which search the model uses. With no argument it
//! opens a picker; with one it sets the choice. The choice applies from
//! the next request, in every session of this process, and is saved as
//! `websearch.mode` in the global telchar.json, as `/model`'s login
//! default is saved there.

use super::app::PickItem;
use telchar_core::tool::websearch::{self, Mode};

/// The picker's rows: every choice, the current one marked. SearXNG says
/// when `websearch.url` is missing.
pub fn items(current: Mode, searxng: bool) -> Vec<PickItem> {
    Mode::ALL
        .into_iter()
        .map(|m| PickItem {
            id: m.key().to_string(),
            label: m.key().to_string(),
            detail: if m == Mode::Searxng && !searxng {
                "needs websearch.url in telchar.json".to_string()
            } else {
                m.describe().to_string()
            },
            current: m == current,
        })
        .collect()
}

/// The mode `/web-search ARG` sets, or what to say instead.
pub fn choose(arg: &str, searxng: bool) -> Result<Mode, String> {
    let m = Mode::parse(arg).ok_or_else(|| {
        format!(
            "/web-search takes {}, not {}",
            Mode::ALL.map(Mode::key).join(", "),
            arg.trim()
        )
    })?;
    if m == Mode::Searxng && !searxng {
        return Err(
            "SearXNG needs websearch.url set to your instance in telchar.json first".to_string(),
        );
    }
    Ok(m)
}

/// The line shown once a choice is made: what it means and where it was
/// saved (or why not).
pub fn notice(m: Mode, saved: &Result<std::path::PathBuf, String>) -> String {
    let what = match m {
        Mode::Provider => "the provider's own search where the model has it, else Telchar's",
        Mode::Off => "off: the model gets no web search",
        _ => m.describe(),
    };
    let saved = match saved {
        Ok(p) => format!("saved in {}", p.display()),
        Err(e) => format!("not saved: {e}"),
    };
    format!("web search: {} ({what}; {saved})", m.key())
}

/// Make `m` the choice now, and save it in the global config in `dir`.
pub fn apply(m: Mode, dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    websearch::choose(m);
    if telchar_core::config::global_disabled() {
        return Err("the global config is turned off (TELCHAR_DISABLE_GLOBAL_CONFIG)".into());
    }
    websearch::save_global_mode(dir, m).map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_lists_every_choice_and_marks_the_current_one() {
        let rows = items(Mode::Exa, false);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "provider",
                "auto",
                "exa",
                "parallel",
                "duckduckgo",
                "wikipedia",
                "searxng",
                "off"
            ]
        );
        let current: Vec<&str> = rows
            .iter()
            .filter(|r| r.current)
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(current, ["exa"]);
        let searx = rows.iter().find(|r| r.id == "searxng").unwrap();
        assert!(searx.detail.contains("needs websearch.url"), "{searx:?}");
        let with_url = items(Mode::Provider, true);
        let searx = with_url.iter().find(|r| r.id == "searxng").unwrap();
        assert!(!searx.detail.contains("needs"), "{searx:?}");
        assert!(with_url.iter().all(|r| !r.detail.is_empty()));
    }

    #[test]
    fn choices_parse_case_and_space_insensitively() {
        for m in Mode::ALL {
            assert_eq!(choose(m.key(), true), Ok(m));
            assert_eq!(
                choose(&format!("  {}  ", m.key().to_uppercase()), true),
                Ok(m)
            );
        }
        let err = choose("bing", true).unwrap_err();
        assert!(
            err.contains("provider, auto, exa") && err.contains("bing"),
            "{err}"
        );
        assert!(choose("", true).is_err());
    }

    #[test]
    fn searxng_is_refused_without_a_url() {
        let err = choose("searxng", false).unwrap_err();
        assert!(err.contains("websearch.url"), "{err}");
        assert_eq!(choose("searxng", true), Ok(Mode::Searxng));
        // Every other choice needs no setup.
        for m in Mode::ALL.into_iter().filter(|m| *m != Mode::Searxng) {
            assert_eq!(choose(m.key(), false), Ok(m));
        }
    }

    #[test]
    fn the_notice_says_what_was_chosen_and_where_it_was_saved() {
        let ok = notice(Mode::Off, &Ok("/tmp/x/telchar.json".into()));
        assert!(
            ok.contains("web search: off") && ok.contains("saved in /tmp/x/telchar.json"),
            "{ok}"
        );
        let no = notice(Mode::Exa, &Err("read-only".into()));
        assert!(
            no.contains("web search: exa") && no.contains("not saved: read-only"),
            "{no}"
        );
    }

    #[test]
    fn help_and_autocomplete_list_the_command() {
        assert_eq!(super::super::builtin("web-search", ""), Some("web-search"));
        assert_eq!(
            super::super::builtin("Web-Search", "exa"),
            Some("web-search")
        );
        let (_, desc) = super::super::app::BUILTIN_COMMANDS
            .iter()
            .find(|(n, _)| *n == "web-search")
            .expect("autocomplete lists /web-search");
        assert!(desc.contains("web search"), "{desc}");
        let help = super::super::app::help_text(&super::super::keymap::Keymap::default());
        assert!(help.contains("/web-search [s]"), "{help}");
    }

    /// The choice is written to the config folder given (a temporary one
    /// here), keeping what was there.
    #[test]
    fn the_choice_is_saved_in_the_config_folder() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("telchar.json"),
            "{\n  // mine\n  \"model\": \"a/b\"\n}\n",
        )
        .unwrap();
        let p = websearch::save_global_mode(d.path(), Mode::Wikipedia).unwrap();
        let text = std::fs::read_to_string(p).unwrap();
        assert!(
            text.contains("// mine") && text.contains("\"model\": \"a/b\""),
            "{text}"
        );
        let v: serde_json::Value =
            serde_json::from_str(&telchar_core::config::strip_jsonc(&text)).unwrap();
        assert_eq!(v["websearch"]["mode"], "wikipedia");
    }
}
