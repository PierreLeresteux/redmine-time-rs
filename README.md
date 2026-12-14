# RedmineTime — Rust / GPUI port

A port of the Kotlin app ([Redmine-time-tracking](https://github.com/rcapraro/Redmine-time-tracking)) to Rust with GPUI and GPUI Kit 0.13. It reads and writes the same settings as the Kotlin app (Java
Preferences node `/com/ps/redmine`), and the same Lucca session in the keychain, so both can be used on the same machine.

## Run

```bash
cargo run                      # uses the Kotlin app's settings and Lucca session
cargo fmt --check && cargo clippy --all-targets && cargo test
```

`cargo build --release` gives `target/release/redmine-time`, optimized for size and speed (about 3 minutes from clean).

To try the app without a Redmine server, without Lucca and without touching the real settings or keychain:

```bash
cargo run --example fake_redmine -- 8089     # in-memory Redmine, logs every request
cargo run --example fake_lucca -- 8090       # signs in without a form, serves a few leaves and a public holiday
REDMINE_TIME_PREFERENCES_NODE=com/ps/redmine-trial \
REDMINE_URL=http://127.0.0.1:8089 REDMINE_API_KEY=any \
REDMINE_TIME_LUCCA_URL=http://127.0.0.1:8090 cargo run
```

With `REDMINE_TIME_LUCCA_URL` set, the Lucca session stays in memory. `cargo run --example lucca_sign_in -- URL` opens
only the sign-in window and prints what it accepted. `cargo run --example show_config` prints the loaded settings with
the API key masked; `probe_redmine` makes read-only calls to the configured server.

macOS builds use `runtime_shaders`, so full Xcode is not needed.

## Layout

- `domain/` — business rules with no UI: hours, working days, month progress, entry form rules, day copy.
- `redmine/`, `http.rs` — the Redmine REST client behind a `Transport` trait (tests use a fake transport).
- `lucca/` — Lucca client, people matching, the absence import plan, the keychain session and the sign-in window.
- `config/` — settings in the Java Preferences format (macOS plist, Linux XML, Windows registry).
- `i18n/` — the French and English texts of the Kotlin app.
- `ui/` — GPUI views. `ui/main_view/journey_tests.rs` drives the main window with keystrokes against a fake Redmine and
  a fake Lucca.

## GPUI Kit

GPUI Kit 0.13 pins its own GPUI, published as `gpui-pre` 0.3.16; `Cargo.toml` names it `gpui`, so both must be
upgraded together. `ui/kit.rs` gives the kit the app's palette and makes a kit `Select` behave like the Kotlin
dropdowns: Tab opens it with its first item highlighted, and typing on a closed list opens it and searches.

The window's root is the kit's `Root`, which the kit's tooltips need. Lists, fields, buttons, menus, checkboxes,
switches, tags, progress bars, alerts, skeletons and empty states are the kit's; Tab reaches the buttons too. Icons are
the kit's Lucide set: `ui/assets.rs` adds the few the kit does not bundle by default, so an icon missing there renders
blank. The date field keeps the app's own picker: the kit's calendar has no French texts (it ships English, Japanese,
Portuguese, Russian, Chinese and Italian).

`ui/theme.rs` holds the semantic colours, derived from the kit theme in use and darkened or lightened where a theme
falls short of the WCAG AA contrast (4.5:1 for text, 3:1 for the accent). In a light theme the list's cards are lighter
than the window; in a dark one the window is no darker than #121212 and panels, cards, then menus and dialogs step up
in lightness, as Material Design elevation does. The file also holds the radii and a five-step type scale
(`caption`, `body`, `heading`, `title`, `display`). A searchable list in the settings offers the kit's default light or dark
theme and the 36 themes of `ui/themes/`, the 21 files of the
[gpui-kit repository](https://github.com/longbridge/gpui-kit/tree/main/themes) copied unchanged and listed in
`THEME_FILES` in `ui/kit.rs`. The files name their authors but carry no licence of their own. The choice is saved under
`redmine.theme`, which the Kotlin app ignores; a named theme also saves its mode in `redmine.darkTheme`, so the Kotlin
app opens light or dark to match. The window follows its width: from 1100 px
the form sits beside the list and the header shows the date; from 820 px the form is narrower; below that, a switch
shows the list or the form, the header buttons lose their labels (tooltips keep them) and the week bars are hidden while
the form is shown. The settings and absences dialogs fit the window height: their content scrolls, their buttons stay
visible.

## Lucca sign-in

The Kotlin app signs in through JCEF. GPUI has no web view, so the port runs the same executable with `--lucca-login` as
a helper process: a wry window on the system web engine (WKWebView, WebView2, WebKitGTK) that reports the session
cookies on stdout. On macOS the helper shows its own Dock icon while the window is open.

The session is stored where java-keyring stores it: service `RedmineTime`, account `lucca-session`, chunked the same way.
On Linux the Secret Service attributes differ from java-keyring's, so a session is not shared with the Kotlin app there;
the Kotlin app has no working Lucca sign-in on Linux anyway.

## Not ported yet

Self-update, bulk edit dialog, user search in the impersonation menu, the confetti animation (replaced by a
banner). Windows and Linux builds have not been compiled.
