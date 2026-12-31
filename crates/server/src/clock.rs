//! What the server does by itself: jobs and reminders in one thread, feeds and
//! their reading in another, so that a slow site delays nothing.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::reading::Read;
use crate::store::now_ms;
use crate::web::App;

const TICK: Duration = Duration::from_secs(10);
/// After a model could not be asked.
const LATER: Duration = Duration::from_secs(5 * 60);

pub fn start(app: &Arc<App>) {
    let (one, other) = (app.clone(), app.clone());
    std::thread::spawn(move || again_and_again(&one, || by_time(&one)));
    let mut rest_until = Instant::now();
    std::thread::spawn(move || again_and_again(&other, || news(&other, &mut rest_until)));
}

/// Until the server stops. The text of a stranger may find a fault in what
/// reads it; that must not end everything else.
fn again_and_again(app: &App, mut work: impl FnMut() -> Result<()>) {
    let stop = app.stop.subscribe();
    while !*stop.borrow() {
        match catch_unwind(AssertUnwindSafe(&mut work)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!("cortex-server: {e:#}"),
            Err(_) => eprintln!("cortex-server: a task in the background failed"),
        }
        let since = Instant::now();
        while since.elapsed() < TICK && !*stop.borrow() {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

pub fn by_time(app: &App) -> Result<()> {
    for event in app.store.due_reminders(now_ms())? {
        app.store
            .notice("event_soon", &event.title, Some(event.start))?;
    }
    if app.store.has_queued_changes()? {
        app.landing.go_on();
    }
    crate::remote::tend(app)?;
    app.chats.do_jobs()?;
    app.store.send_sign()
}

pub fn news(app: &App, rest_until: &mut Instant) -> Result<()> {
    let stop = app.stop.subscribe();
    while !*stop.borrow() {
        let Some(id) = app.store.due_source()? else {
            break;
        };
        if app.store.check_source(id)?
            && let Some(source) = app.store.source(id)?
        {
            let kind = if source.kind == "mail" {
                "mail_broken"
            } else {
                "source_broken"
            };
            app.store.notice(kind, &source.title, Some(id))?;
        }
    }
    let updates = crate::upgrade::updates(app.store.dir())?;
    if updates.is_due()
        && let Err(e) = updates.ask()
    {
        eprintln!("cortex-server: {e}");
    }
    app.chats.acts.tend_connections()?;
    app.chats.acts.tend_health()?;
    while !*stop.borrow() && Instant::now() >= *rest_until {
        match app.store.read_one()? {
            Read::One => {}
            Read::Nothing => break,
            Read::Later(_) => *rest_until = Instant::now() + LATER,
        }
    }
    Ok(())
}
