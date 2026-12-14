//! The Lucca sign-in window, run as `redmine-time --lucca-login <url> <title>`: GPUI owns the app's main thread and has
//! no web view, so the window lives in its own process and reports to the app on its standard output.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Window, WindowBuilder};
use wry::{NewWindowResponse, PageLoadEvent, WebView, WebViewBuilder};

use super::login::{BrowserCookie, HelperMessage, cookie_applies_to, host_of, is_signed_in_page};

/// The landing page may load before the web view has stored the session cookie, and Lucca may fail transiently: a
/// single-page app does not reload, so the cookies are reported again a few times.
const SESSION_CHECK_ATTEMPTS: u32 = 5;
const SESSION_CHECK_RETRY_DELAY: Duration = Duration::from_secs(1);

enum UserEvent {
    PageLoaded(String),
    OpenInPlace(String),
    AppGone,
}

/// Runs the window until it is closed, or until the app closes its standard input.
pub fn run(base_url: &str, title: &str) -> ! {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let _menu = edit_menu();
    let window = match WindowBuilder::new()
        .with_title(title)
        .with_inner_size(LogicalSize::new(960.0, 760.0))
        .build(&event_loop)
    {
        Ok(window) => window,
        Err(error) => fail(&error.to_string()),
    };
    center(&window);
    let proxy = event_loop.create_proxy();
    let webview = match build_webview(&window, base_url, &proxy) {
        Ok(webview) => webview,
        Err(error) => fail(&error.to_string()),
    };
    window.set_focus();
    watch_app(proxy);

    let base_url = base_url.to_owned();
    let lucca_host = host_of(&base_url).unwrap_or_default().to_owned();
    let mut checks = SessionChecks::default();
    event_loop.run(move |event, _, control_flow| {
        match event {
            Event::UserEvent(UserEvent::PageLoaded(url)) if is_signed_in_page(&base_url, &url) => {
                checks.restart();
                checks.report(&webview, &lucca_host);
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                checks.report(&webview, &lucca_host)
            }
            // Identity providers sometimes open a popup; the whole flow stays in this window.
            Event::UserEvent(UserEvent::OpenInPlace(url)) => {
                let _ = webview.load_url(&url);
            }
            Event::UserEvent(UserEvent::AppGone)
            | Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
                return;
            }
            _ => {}
        }
        *control_flow = checks
            .next
            .map_or(ControlFlow::Wait, ControlFlow::WaitUntil);
    })
}

fn build_webview(
    window: &Window,
    base_url: &str,
    proxy: &EventLoopProxy<UserEvent>,
) -> wry::Result<WebView> {
    let loaded = proxy.clone();
    let popup = proxy.clone();
    // Incognito: the browser profile stays in memory, as the Kotlin window's; the session outlives it in the keychain.
    let builder = WebViewBuilder::new()
        .with_url(base_url)
        .with_incognito(true)
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, PageLoadEvent::Finished) {
                let _ = loaded.send_event(UserEvent::PageLoaded(url));
            }
        })
        .with_new_window_req_handler(move |url, _| {
            let _ = popup.send_event(UserEvent::OpenInPlace(url));
            NewWindowResponse::Deny
        });
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or(wry::Error::UnsupportedWindowHandle)?;
        builder.build_gtk(vbox)
    }
    #[cfg(not(target_os = "linux"))]
    builder.build(window)
}

#[derive(Default)]
struct SessionChecks {
    left: u32,
    next: Option<Instant>,
}

impl SessionChecks {
    fn restart(&mut self) {
        self.left = SESSION_CHECK_ATTEMPTS;
    }

    fn report(&mut self, webview: &WebView, lucca_host: &str) {
        if self.left == 0 {
            self.next = None;
            return;
        }
        self.left -= 1;
        self.next = (self.left > 0).then(|| Instant::now() + SESSION_CHECK_RETRY_DELAY);
        let cookies: Vec<BrowserCookie> = webview
            .cookies()
            .unwrap_or_default()
            .into_iter()
            .filter(|cookie| cookie_applies_to(cookie.domain(), lucca_host))
            .map(|cookie| BrowserCookie {
                name: cookie.name().to_owned(),
                value: cookie.value().to_owned(),
                http_only: cookie.http_only().unwrap_or(false),
            })
            .collect();
        if !cookies.is_empty() {
            send(&HelperMessage::Cookies { cookies });
        }
    }
}

fn send(message: &HelperMessage) {
    let mut stdout = std::io::stdout().lock();
    let written = serde_json::to_writer(&mut stdout, message)
        .map_err(std::io::Error::from)
        .and_then(|()| writeln!(stdout))
        .and_then(|()| stdout.flush());
    if written.is_err() {
        std::process::exit(0);
    }
}

fn fail(message: &str) -> ! {
    send(&HelperMessage::Failed {
        message: message.to_owned(),
    });
    std::process::exit(2)
}

/// The app holds the window's standard input open; its end means the app is gone or wants the window closed.
fn watch_app(proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        let _ = proxy.send_event(UserEvent::AppGone);
    });
}

fn center(window: &Window) {
    let Some(monitor) = window.current_monitor() else {
        return;
    };
    let (screen, size, origin) = (monitor.size(), window.outer_size(), monitor.position());
    let x = origin.x + (screen.width.saturating_sub(size.width) / 2) as i32;
    let y = origin.y + (screen.height.saturating_sub(size.height) / 2) as i32;
    window.set_outer_position(PhysicalPosition::new(x, y));
}

/// A web view on macOS receives ⌘C, ⌘V and the like through the Edit menu's key equivalents only.
#[cfg(target_os = "macos")]
fn edit_menu() -> Option<muda::Menu> {
    use muda::{Menu, PredefinedMenuItem, Submenu};
    let app = Submenu::with_items("RedmineTime", true, &[&PredefinedMenuItem::quit(None)]).ok()?;
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    )
    .ok()?;
    let menu = Menu::with_items(&[&app, &edit]).ok()?;
    menu.init_for_nsapp();
    Some(menu)
}
