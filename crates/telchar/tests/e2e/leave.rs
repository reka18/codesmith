//! Leaving the UI (D93): `exit` and `upgrade` alone at the prompt are the
//! UI's commands; leaving asks only when a turn or background commands
//! would be cut off.

use crate::harness::Env;
use crate::model::{Model, Reply, Script, M};
use crate::tui::Ui;
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
async fn exit_alone_quits_at_once_when_nothing_runs() {
    let e = Env::new();
    let m = Model::start(Script::new().titled("T")).await;
    e.config(&m.url, json!({}));
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("Build").await;
    ui.send(b"exit\r").await;
    ui.read_to_end().await;
    assert!(ui.status().await.success());
    assert!(m.seen().is_empty(), "nothing went to the model");
}

#[tokio::test(flavor = "multi_thread")]
async fn exit_with_more_words_is_a_message() {
    let e = Env::new();
    let m = Model::start(Script::new().titled("T").always(
        "msg",
        M::tools().and(M::prompt("exit the loop early")),
        Reply::text("Loop advice given."),
    ))
    .await;
    e.config(&m.url, json!({}));
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("Build").await;
    ui.send(b"exit the loop early\r").await;
    ui.wait_for("Loop advice given.").await;
    ui.quit_reading().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn exit_during_a_turn_asks_and_stay_keeps_it() {
    let e = Env::new();
    let m = Model::start(Script::new().titled("T").always(
        "slow",
        M::tools().and(M::prompt("start working")),
        Reply::text("Working on it").then_stall(),
    ))
    .await;
    e.config(&m.url, json!({}));
    let Some(mut ui) = Ui::start(&e, "--prompt 'start working'") else {
        return;
    };
    ui.wait_for("Working on it").await;
    ui.send(b"exit\r").await;
    ui.wait_for("A turn is running. Quit anyway?").await;
    // Stay (the second choice): the UI keeps running.
    ui.send(b"\x1b[B\r").await;
    ui.wait_gone("Quit anyway?").await;
    // The same again, choosing Quit this time (waiting for the new
    // dialog on screen, not the old one's text).
    ui.send(b"exit\r").await;
    ui.wait_on_screen("Quit anyway?").await;
    ui.send(b"\r").await;
    ui.read_to_end().await;
    assert!(ui.status().await.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn upgrade_in_a_copy_built_from_source_says_how_and_stays() {
    let e = Env::new();
    let m = Model::start(Script::new().titled("T")).await;
    e.config(&m.url, json!({}));
    let Some(mut ui) = Ui::start(&e, "") else {
        return;
    };
    ui.wait_for("Build").await;
    ui.send(b"upgrade\r").await;
    ui.wait_for("built from a source checkout").await;
    // Still here: the prompt takes a message.
    ui.send(b"/exit\r").await;
    ui.read_to_end().await;
    assert!(ui.status().await.success());
    assert!(m.seen().is_empty(), "nothing went to the model");
}
