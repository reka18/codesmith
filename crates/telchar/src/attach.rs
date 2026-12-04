//! `telchar attach [SESSION]` (D92): go into a background session's UI,
//! in this terminal. With no session, it lists them to pick from. Ctrl-]
//! detaches and leaves it running; how to detach is said before attaching,
//! in the UI's footer while attached, and after.

use anyhow::{anyhow, Result};
use std::io::{BufRead, IsTerminal, Write};
use telchar_core::host::Tmux;

/// A background session as `telchar attach` shows it.
#[derive(Debug)]
struct Shown {
    id: String,
    title: String,
    directory: String,
    attached: u32,
}

fn shown(list: Vec<(String, u32)>) -> Vec<Shown> {
    let store = crate::cli::open_store().ok();
    list.into_iter()
        .map(|(id, attached)| {
            let info = store.as_ref().and_then(|s| s.get(&id).ok().flatten());
            Shown {
                title: info
                    .as_ref()
                    .and_then(|i| i.title.clone())
                    .unwrap_or_else(|| "new session".into()),
                directory: info.map(|i| i.directory).unwrap_or_default(),
                id,
                attached,
            }
        })
        .collect()
}

/// What's said before attaching to `title`.
pub(crate) fn before(title: &str) -> String {
    format!("Attaching to \"{title}\". Ctrl-] detaches; the session keeps running.")
}

/// What's said after leaving `title` (session `id`): it still runs, or it
/// was stopped from inside (`/exit`).
pub(crate) fn after(title: &str, id: &str, still_running: bool) -> String {
    if still_running {
        format!("Detached. \"{title}\" keeps running: telchar attach {id} to go back.")
    } else {
        format!("\"{title}\" stopped.")
    }
}

/// The session `want` names among `list`: its id, or a unique prefix of
/// it (after `ses_` too).
fn pick<'a>(list: &'a [Shown], want: &str) -> Result<&'a Shown> {
    if let Some(s) = list.iter().find(|s| s.id == want) {
        return Ok(s);
    }
    let matches: Vec<&Shown> = list
        .iter()
        .filter(|s| {
            s.id.starts_with(want)
                || s.id
                    .strip_prefix("ses_")
                    .is_some_and(|r| r.starts_with(want))
        })
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(anyhow!(
            "no background session {want}; `telchar attach` lists them"
        )),
        _ => Err(anyhow!(
            "{want} names more than one background session; give more of the id"
        )),
    }
}

/// `telchar attach`.
pub(crate) fn run(session: Option<String>) -> Result<()> {
    let t = Tmux::open().map_err(|e| anyhow!(e))?;
    let list = shown(t.list());
    if list.is_empty() {
        println!("No background sessions are running. `telchar configure` sets up the host, and your phone can start them.");
        return Ok(());
    }
    let chosen = match session {
        Some(want) => pick(&list, &want)?,
        None => {
            print_list(&list);
            if !std::io::stdin().is_terminal() {
                return Ok(());
            }
            print!("Attach to which (1-{}, Enter to cancel)? ", list.len());
            std::io::stdout().flush()?;
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line)?;
            match line.trim().parse::<usize>() {
                Ok(n) if (1..=list.len()).contains(&n) => &list[n - 1],
                _ => return Ok(()),
            }
        }
    };
    println!("{}", before(&chosen.title));
    let status = t
        .attach_command(&chosen.id)
        .status()
        .map_err(|e| anyhow!("running tmux: {e}"))?;
    let still = t.running(&chosen.id);
    println!("{}", after(&chosen.title, &chosen.id, still));
    if !status.success() && still {
        return Err(anyhow!("couldn't attach to {}", chosen.id));
    }
    Ok(())
}

fn print_list(list: &[Shown]) {
    println!("Background sessions:");
    for (i, s) in list.iter().enumerate() {
        let att = if s.attached > 0 {
            "  (attached elsewhere)"
        } else {
            ""
        };
        println!("  {}. {}  {}  {}{att}", i + 1, s.title, s.directory, s.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(id: &str) -> Shown {
        Shown {
            id: id.into(),
            title: "t".into(),
            directory: "/d".into(),
            attached: 0,
        }
    }

    #[test]
    fn how_to_detach_is_said_before_and_after() {
        assert_eq!(
            before("fix it"),
            "Attaching to \"fix it\". Ctrl-] detaches; the session keeps running."
        );
        assert_eq!(
            after("fix it", "ses_a1", true),
            "Detached. \"fix it\" keeps running: telchar attach ses_a1 to go back."
        );
        assert_eq!(after("fix it", "ses_a1", false), "\"fix it\" stopped.");
        assert!(telchar_core::host::DETACH_HINT.contains("ctrl+]"));
    }

    #[test]
    fn a_session_is_picked_by_id_or_a_unique_prefix() {
        let list = vec![s("ses_abc1"), s("ses_abd2"), s("ses_x9")];
        assert_eq!(pick(&list, "ses_x9").unwrap().id, "ses_x9");
        assert_eq!(pick(&list, "x").unwrap().id, "ses_x9");
        assert_eq!(pick(&list, "abc").unwrap().id, "ses_abc1");
        assert!(pick(&list, "ab")
            .unwrap_err()
            .to_string()
            .contains("more than one"));
        assert!(pick(&list, "zz")
            .unwrap_err()
            .to_string()
            .contains("no background session"));
    }
}
