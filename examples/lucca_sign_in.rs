//! Opens the Lucca sign-in window and prints what the app would store, without touching the keychain:
//! `cargo run --example lucca_sign_in -- http://127.0.0.1:8090` (see the `fake_lucca` example).

use std::sync::Arc;

use redmine_time::http::UreqTransport;
use redmine_time::lucca::LuccaClient;
use redmine_time::lucca::login::{HELPER_FLAG, LoginWindow, SignInOutcome, accept_session};
use redmine_time::lucca::login_window;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let [_, flag, url, title] = args.as_slice()
        && flag == HELPER_FLAG
    {
        login_window::run(url, title);
    }
    let base_url = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "http://127.0.0.1:8090".to_owned());
    let client = LuccaClient::with_transport(&base_url, Arc::new(UreqTransport::new(false)));
    let (window, messages) =
        LoginWindow::open(&base_url, "Connexion à Lucca").expect("sign-in window");
    let outcome = accept_session(&client, messages);
    drop(window);
    match outcome {
        SignInOutcome::SignedIn(session) => {
            let names: Vec<&str> = session
                .cookies
                .iter()
                .map(|cookie| cookie.name.as_str())
                .collect();
            println!(
                "signed in as Lucca user {} with cookies {names:?}",
                session.user_id
            );
        }
        other => println!("{other:?}"),
    }
}
