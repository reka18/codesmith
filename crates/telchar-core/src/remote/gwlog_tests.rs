//! Tests for the gateway's connection log (D94).

use super::*;

#[test]
fn values_are_bare_words_or_quoted() {
    assert_eq!(value("remote"), "remote");
    assert_eq!(value("direct:192.0.2.1:5000"), "direct:192.0.2.1:5000");
    assert_eq!(value("not paired (code 1)"), "\"not paired (code 1)\"");
    assert_eq!(value(""), "\"\"");
    assert_eq!(value("a\"b\\c"), "\"a\\\"b\\\\c\"");
    // A line break can't start a forged line.
    assert_eq!(
        value("x\n2026-01-01T00:00:00Z started"),
        "\"x\\n2026-01-01T00:00:00Z started\""
    );
    assert_eq!(value("x\ty"), "\"x y\"");
}

#[test]
fn a_node_id_is_shortened() {
    assert_eq!(short("226b503d1d3c2401198d"), "226b503d1d");
    assert_eq!(short("abc"), "abc");
}

#[test]
fn lines_are_timed_and_appended() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("remote").join("gateway.log");
    let log = Log::new(Some(path.clone()));
    log.line(
        "connect",
        &[("id", "abc".into()), ("why", "two words".into())],
    );
    log.line("stopped", &[]);
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].ends_with(" connect id=abc why=\"two words\""),
        "{}",
        lines[0]
    );
    assert!(lines[1].ends_with(" stopped"), "{}", lines[1]);
    assert!(
        chrono::DateTime::parse_from_rfc3339(&lines[0][..24]).is_ok(),
        "{}",
        lines[0]
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dmode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dmode, 0o700);
    }
    // No path: nothing happens.
    Log::new(None).line("connect", &[]);
}

#[test]
fn the_log_rotates_and_tail_reads_across_it() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("gateway.log");
    let log = Log::new(Some(path.clone()));
    let big = "x".repeat(1000);
    let n = (MAX as usize / 1000) + 50;
    for i in 0..n {
        log.line("line", &[("i", i.to_string()), ("pad", big.clone())]);
    }
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size <= MAX, "{size}");
    let old = d.path().join("gateway.log.1");
    assert!(old.exists());
    assert!(std::fs::metadata(&old).unwrap().len() <= MAX);
    // The latest lines, in order, even across the rotation.
    let t = tail(&path, 3);
    assert_eq!(t.len(), 3);
    assert!(t[2].contains(&format!(" i={} ", n - 1)), "{t:?}");
    assert!(t[0].contains(&format!(" i={} ", n - 3)), "{t:?}");
    let current = std::fs::read_to_string(&path).unwrap().lines().count();
    let t = tail(&path, current + 5);
    assert_eq!(t.len(), current + 5, "five from the rotated part");
    // Missing: nothing.
    assert!(tail(&d.path().join("none.log"), 10).is_empty());
}

#[test]
fn concurrent_lines_never_interleave() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("gateway.log");
    let log = std::sync::Arc::new(Log::new(Some(path.clone())));
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let log = log.clone();
            std::thread::spawn(move || {
                for i in 0..200 {
                    log.line("line", &[("t", t.to_string()), ("i", i.to_string())]);
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 1600);
    assert!(
        text.lines().all(|l| l.split(' ').count() == 4),
        "every line whole"
    );
}
