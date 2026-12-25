//! A link of a message on its way through the running shell to the browser,
//! which here is a list: no browser opens in a test.

mod support;

use parties_desktop::services::fake::Fakes;
use parties_ui::Command;
use support::{setup, shows, soon, start, until};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_goes_to_the_browser_and_a_browser_that_fails_is_told() {
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();

    model.dispatch(Command::OpenLink("file:///etc/passwd".to_owned()));
    model.dispatch(Command::OpenLink("https://example.org/a".to_owned()));
    until("the browser", || !fakes.browser.opened().is_empty()).await;
    assert_eq!(fakes.browser.opened(), ["https://example.org/a"]);
    assert!(model.snapshot().toasts.is_empty());

    fakes.browser.breaks();
    model.dispatch(Command::OpenLink("https://example.org/b".to_owned()));
    shows(&model, "the notice", |state| {
        state
            .toasts
            .iter()
            .any(|toast| toast.text.starts_with("The link could not be opened"))
    })
    .await;
    assert_eq!(fakes.browser.opened(), ["https://example.org/a"]);
    soon(shell.stop()).await;
}
