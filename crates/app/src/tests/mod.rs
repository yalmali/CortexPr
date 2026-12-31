//! Every page is drawn without a window. Where there is no graphics card
//! these tests do nothing, and say so.

mod hand;
mod here;
#[path = "../../../server/tests/common/mod.rs"]
mod served;
mod there;

use std::ops::{Deref, DerefMut};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use cortex_core::CorePaths;
use rust_glass::headless::Headless;

use crate::shell::{Page, Shell};
use crate::words;

/// The size of the window; `CORTEX_APP_SIZE=720x480` draws a small one.
static SIZE: LazyLock<(u32, u32)> = LazyLock::new(|| {
    let wanted = std::env::var("CORTEX_APP_SIZE").unwrap_or_default();
    let sides = wanted.split_once('x');
    let sides = sides.and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
    sides.unwrap_or((1240, 800))
});

/// `CORTEX_APP_TEXT=4` draws with the largest text.
fn choose_text(shell: &mut Shell) {
    let wanted = std::env::var("CORTEX_APP_TEXT").ok();
    if let Some(at) = wanted.and_then(|w| w.parse::<u8>().ok()) {
        shell.keep("textSize", at.into());
    }
}

/// All tests share one language: only one that runs alone may change it.
fn speak() {
    words::use_turkish(std::env::var_os("CORTEX_APP_TURKISH").is_some());
}

const PAGES: [Page; 11] = [
    Page::Chat,
    Page::Projects,
    Page::Calendar,
    Page::News,
    Page::Mail,
    Page::Health,
    Page::Programs,
    Page::Files,
    Page::Machine,
    Page::Notices,
    Page::Server,
];

/// A screen without a window. One at a time is opened or closed: the Vulkan
/// loader crashes when one thread lists its drivers while another closes
/// them. The program itself opens only one.
struct Screen(Option<Headless>);

static DRIVERS: Mutex<()> = Mutex::new(());

impl Screen {
    /// None, and a line that says so, where there is no graphics card.
    fn new() -> Option<Self> {
        let _alone = DRIVERS.lock().unwrap_or_else(PoisonError::into_inner);
        match Headless::new(SIZE.0, SIZE.1, 1.0) {
            Ok(head) => Some(Self(Some(head))),
            Err(why) => {
                println!("not tested, no graphics: {why}");
                None
            }
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _alone = DRIVERS.lock().unwrap_or_else(PoisonError::into_inner);
        self.0 = None;
    }
}

impl Deref for Screen {
    type Target = Headless;

    fn deref(&self) -> &Headless {
        self.0.as_ref().expect("open until it is dropped")
    }
}

impl DerefMut for Screen {
    fn deref_mut(&mut self) -> &mut Headless {
        self.0.as_mut().expect("open until it is dropped")
    }
}

fn pump(head: &mut Headless, shell: &mut Shell, time: Duration) {
    let end = Instant::now() + time;
    while Instant::now() < end {
        head.step(shell, 1.0 / 60.0, &[]);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn save(head: &mut Headless, name: &str) {
    let Some(folder) = std::env::var_os("CORTEX_APP_SHOTS") else {
        return;
    };
    let (width, height) = *SIZE;
    let pixels = head.pixels();
    let mut out = format!("P6 {width} {height} 255\n").into_bytes();
    out.extend(pixels.chunks(4).flat_map(|p| [p[0], p[1], p[2]]));
    let path = std::path::Path::new(&folder).join(format!("{name}.ppm"));
    std::fs::write(path, out).unwrap();
}

/// With `CORTEX_APP_SHOTS` as a folder, pictures of the pages are left there.
/// `CORTEX_APP_TURKISH` turns them Turkish, for a test that runs alone.
/// The server is the one of `CORTEX_SERVER_DATA` and `CORTEX_SERVER_PORT`.
#[test]
fn every_page_is_drawn() {
    let folder = tempfile::tempdir().unwrap();
    let paths = CorePaths::new(folder.path());
    let mut shell = Shell::new(paths, Page::Chat).unwrap();
    choose_text(&mut shell);
    let Some(mut head) = Screen::new() else {
        return;
    };
    speak();
    rust_glass::App::setup(&mut shell, &mut head.ctx);
    pump(&mut head, &mut shell, Duration::from_millis(700));
    for page in PAGES {
        shell.show(page);
        pump(&mut head, &mut shell, Duration::from_millis(900));
        save(&mut head, &format!("{page:?}"));
        if page == Page::Chat {
            for chat in [1, 2] {
                crate::server::chat::open(&mut shell, Some(chat));
                pump(&mut head, &mut shell, Duration::from_millis(900));
                save(&mut head, &format!("Chat{chat}"));
            }
        }
    }
}
