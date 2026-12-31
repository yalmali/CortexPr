//! Cortex in a window: the memory of this computer, and the user's own server.

mod ask;
mod feel;
mod here;
mod look;
mod menu;
mod pick;
mod server;
mod shell;
#[cfg(test)]
mod tests;
mod update;
mod value;
mod when;
mod words;
mod work;

use cortex_core::CorePaths;
use rust_glass::{Options, WindowIcon, run};

use shell::{Page, Shell};

/// 64 by 64 points, red, green, blue and alpha.
const ICON: &[u8; 64 * 64 * 4] = include_bytes!("../icon.rgba");

/// Say what a command did, and end.
fn done(result: std::io::Result<String>) {
    match result {
        Ok(text) => println!("{text}"),
        Err(why) => {
            eprintln!("cortex-app: {why}");
            std::process::exit(1);
        }
    }
}

fn main() {
    let page = match std::env::args().nth(1).as_deref() {
        None => Page::Map,
        // The edition for a server has no other pages of interest.
        Some("--server") => Page::Chat,
        Some("--version") => return println!("cortex-app {}", env!("CARGO_PKG_VERSION")),
        Some("install") => return done(menu::add()),
        Some("uninstall") => return done(menu::remove()),
        Some("menu-entry") => return print!("{}", menu::entry("cortex-app")),
        Some(_) => {
            eprintln!("cortex-app [--server | install | uninstall | menu-entry]");
            std::process::exit(2);
        }
    };
    let paths = CorePaths::from_env();
    // The core knows no way to a model on its own.
    cortex_core::meaning::set_connector(cortex_link::connect);
    cortex_link::keys::keep_in(&paths.root);
    cortex_link::keep_ready(paths.clone(), None);
    let shell = Shell::new(paths, page);
    let shell = match shell {
        Ok(shell) => shell,
        Err(why) => no_window(page, &why.to_string()),
    };
    let options = Options {
        title: "Cortex".into(),
        size: (1240.0, 800.0),
        min_size: Some((720.0, 480.0)),
        icon: Some(WindowIcon {
            width: 64,
            height: 64,
            rgba: ICON.to_vec(),
        }),
        ..Default::default()
    };
    if let Err(why) = run(options, shell) {
        no_window(page, &why.to_string());
    }
}

/// Say why there is none, also to somebody who clicked on the icon.
fn no_window(page: Page, why: &str) -> ! {
    eprintln!("cortex-app: {why}");
    // A server opens its page in the browser instead.
    if page != Page::Chat {
        let text = words::tf("app.noWindow", &[&why]);
        // Not every desktop has it, and then the line above is all.
        let _ = std::process::Command::new("notify-send")
            .args(["--app-name=Cortex", "--icon=cortex", "--", "Cortex", &text])
            .status();
    }
    std::process::exit(1)
}
