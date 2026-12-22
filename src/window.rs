//! The window of its own. It shows the same page as the browser would, from a
//! server that only this computer and only with the key can reach.
use crate::{gui, startup};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{fs, time::Duration};
use tao::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopWindowTarget},
    window::{Icon, Window, WindowBuilder},
};
#[cfg(not(target_os = "linux"))]
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    TrayIcon, TrayIconBuilder,
};
use wry::{WebContext, WebView, WebViewBuilder};

const PLACE: &str = "logs/window.json";
const ICON: &[u8] = include_bytes!("../assets/icon-64.rgba");

pub use gui::Wish;

/// Size and position from the last time.
#[derive(Serialize, Deserialize)]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

fn load_place() -> Option<Place> {
    serde_json::from_str(&fs::read_to_string(PLACE).ok()?).ok()
}

fn save_place(w: &Window) {
    if w.is_minimized() || w.is_maximized() || !w.is_visible() {
        return;
    }
    let (Ok(at), size) = (w.outer_position(), w.inner_size()) else {
        return;
    };
    let place = Place {
        x: at.x,
        y: at.y,
        width: size.width,
        height: size.height,
    };
    if let Ok(text) = serde_json::to_string(&place) {
        let _ = fs::write(PLACE, text);
    }
}

pub fn error(text: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("SF-Bot")
        .set_description(text)
        .show();
}

fn build_window(events: &EventLoopWindowTarget<Wish>, visible: bool) -> Result<Window> {
    let title = format!("SF-Bot {}", env!("CARGO_PKG_VERSION"));
    let w = WindowBuilder::new()
        .with_title(title)
        .with_visible(visible)
        .with_inner_size(LogicalSize::new(1180.0, 800.0))
        .with_min_inner_size(LogicalSize::new(420.0, 400.0))
        .with_window_icon(Icon::from_rgba(ICON.to_vec(), 64, 64).ok())
        .build(events)?;
    if let Some(p) = load_place() {
        // The screen may be gone by now.
        let seen = w.available_monitors().any(|m| {
            let (at, size) = (m.position(), m.size());
            p.x + 100 > at.x
                && p.y >= at.y
                && p.x + 100 < at.x + size.width as i32
                && p.y + 50 < at.y + size.height as i32
        });
        if seen && p.width >= 300 && p.height >= 300 {
            w.set_inner_size(PhysicalSize::new(p.width, p.height));
            w.set_outer_position(PhysicalPosition::new(p.x, p.y));
        }
    }
    Ok(w)
}

fn build_view(w: &Window, context: &mut WebContext, url: &str) -> wry::Result<WebView> {
    let local = url.split("/?").next().unwrap_or(url).to_string();
    let builder = WebViewBuilder::new_with_web_context(context)
        .with_url(url)
        // Nothing but the own page. Links go to the browser.
        .with_navigation_handler(move |to| {
            let own = to == local || to.starts_with(&format!("{local}/")) || to == "about:blank";
            if !own && to.starts_with("https://") {
                let _ = open::that(to);
            }
            own
        });
    #[cfg(not(target_os = "linux"))]
    return builder.build(w);
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        match w.default_vbox() {
            Some(b) => builder.build_gtk(b),
            None => builder.build(w),
        }
    }
}

/// Copy and paste only work on a Mac if the menu has them.
#[cfg(target_os = "macos")]
fn mac_menu() -> Result<Menu> {
    use tray_icon::menu::{accelerator::Accelerator, Submenu};
    let quit: Accelerator = "Cmd+Q".parse()?;
    let menu = Menu::with_items(&[
        &Submenu::with_items(
            "SF-Bot",
            true,
            &[&MenuItem::with_id(
                "close",
                "SF-Bot beenden / Quit",
                true,
                Some(quit),
            )],
        )?,
        &Submenu::with_items(
            "Bearbeiten / Edit",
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
        )?,
    ])?;
    menu.init_for_nsapp();
    Ok(menu)
}

#[cfg(not(target_os = "linux"))]
fn tray() -> Result<TrayIcon> {
    let menu = Menu::with_items(&[
        &MenuItem::with_id("show", "Öffnen / Open", true, None),
        &MenuItem::with_id("stop", "Bot stoppen / Stop bot", true, None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(
            "quit",
            "Bot stoppen und beenden / Stop and quit",
            true,
            None,
        ),
    ])?;
    Ok(TrayIconBuilder::new()
        .with_tooltip("SF-Bot")
        .with_icon(tray_icon::Icon::from_rgba(ICON.to_vec(), 64, 64)?)
        .with_menu(Box::new(menu))
        .build()?)
}

/// Never returns if the window opened, the process ends with it.
pub fn run() -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    // Only the icon next to the clock. After an update someone is there.
    let quiet = crate::autostart::is_active() && !crate::update::is_restart();
    let server = match rt.block_on(gui::open(None))? {
        gui::Opened::New(server) => server,
        gui::Opened::Old(url) => {
            if !quiet && !rt.block_on(gui::show_other(&url)) {
                open::that(url)?;
            }
            return Ok(());
        }
    };
    let url = server.url.clone();
    rt.spawn(server.serve());
    rt.spawn(crate::update::watch());

    let events = EventLoopBuilder::<Wish>::with_user_event().build();
    let proxy = events.create_proxy();
    gui::on_wish(move |w| {
        let _ = proxy.send_event(w);
    });
    #[cfg(not(target_os = "linux"))]
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| {
        let wish = match e.id.0.as_str() {
            "show" => Wish::Show,
            "stop" => {
                gui::ask_to_stop();
                return;
            }
            "quit" => Wish::Quit,
            _ => Wish::Close,
        };
        gui::wish(wish);
    })));
    #[cfg(target_os = "macos")]
    let _menu = mac_menu()?;
    let window = build_window(&events, !quiet).context("could not open a window")?;
    // Passwords never get here, only the choice of language and colors.
    let mut context = WebContext::new(Some(std::env::current_dir()?.join("webview")));
    let view = match build_view(&window, &mut context, &url) {
        Ok(v) => Some(v),
        Err(e) => {
            startup::note(&format!("no web view: {e}"));
            window.set_visible(false);
            if !quiet {
                error(&format!("{NO_VIEW}\n\n({e})"));
                open::that(&url)?;
            }
            None
        }
    };
    startup::note(if quiet {
        "started with the computer"
    } else {
        "window is open"
    });
    #[cfg(not(target_os = "linux"))]
    let mut tray_icon = None;

    events.run(move |event, _, flow| {
        // Everything in here lives as long as the window.
        let _keep = (&rt, &context);
        *flow = ControlFlow::Wait;
        let show = || match &view {
            Some(_) => {
                window.set_visible(true);
                window.set_minimized(false);
                window.set_focus();
            }
            None => drop(open::that(&url)),
        };
        let close = || match &view {
            // The page asks what to do with the bot and answers with a wish.
            Some(v) if gui::is_running() && window.is_visible() => {
                show();
                if v.evaluate_script("closing()").is_err() {
                    gui::wish(Wish::Hide);
                }
            }
            _ => {
                gui::wish(Wish::Quit);
            }
        };
        match event {
            Event::NewEvents(tao::event::StartCause::Init) => {
                #[cfg(not(target_os = "linux"))]
                match tray() {
                    Ok(t) => tray_icon = Some(t),
                    Err(e) => startup::note(&format!("no tray icon: {e:#}")),
                }
                #[cfg(not(target_os = "linux"))]
                let hidden = tray_icon.is_some();
                #[cfg(target_os = "linux")]
                let hidden = false;
                // Without the icon nobody could get it back.
                if quiet && !hidden && view.is_some() {
                    window.set_visible(true);
                    window.set_minimized(true);
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                save_place(&window);
                close();
            }
            Event::Reopen { .. } | Event::UserEvent(Wish::Show) => show(),
            Event::UserEvent(Wish::Close) => {
                save_place(&window);
                close();
            }
            Event::UserEvent(Wish::Hide) => {
                save_place(&window);
                // Without a tray icon nobody could get it back.
                #[cfg(not(target_os = "linux"))]
                let back = tray_icon.is_some();
                #[cfg(target_os = "linux")]
                let back = false;
                if back {
                    window.set_visible(false);
                } else {
                    window.set_minimized(true);
                }
            }
            Event::UserEvent(Wish::Quit) => {
                save_place(&window);
                window.set_visible(false);
                // Not here, the loop must go on while the bot finishes.
                std::thread::spawn(|| {
                    gui::stop_and_wait(Duration::from_secs(60));
                    gui::wish(Wish::Exit);
                });
            }
            Event::UserEvent(Wish::Exit) => {
                startup::note("closed");
                *flow = ControlFlow::Exit;
            }
            _ => {}
        }
    })
}

const NO_VIEW: &str = if cfg!(windows) {
    "Für das eigene Fenster fehlt die „Microsoft Edge WebView2 Runtime“. Du bekommst sie kostenlos bei Microsoft unter \
     https://developer.microsoft.com/microsoft-edge/webview2\n\
     Bis dahin öffnet sich der Bot im Browser. Beenden kannst du ihn über das Symbol neben der Uhr.\n\n\
     The window needs the Microsoft Edge WebView2 Runtime. Until then the bot opens in your browser. \
     Quit it with the icon next to the clock."
} else {
    "Das eigene Fenster ließ sich nicht öffnen. Der Bot öffnet sich im Browser.\n\n\
     The window could not be opened. The bot opens in your browser."
};
