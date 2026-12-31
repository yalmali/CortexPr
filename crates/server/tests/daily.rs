//! News, calendar, jobs and notices, with an invented site and model.

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Running, model, start, using};
use cortex_server::acts::AskWhen;
use cortex_server::chat::Purpose;
use cortex_server::clock;
use cortex_server::jobs::Plan;
use cortex_server::reading::Read as Reading;
use cortex_server::sources::{From, NotAdded};
use cortex_server::store::now_ms;
use serde_json::{Value, json};

/// Gives what was put there; keeps the first lines and headers it was sent.
#[derive(Clone)]
struct Site {
    address: String,
    pages: Arc<Mutex<HashMap<String, String>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

fn site() -> Site {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let site = Site {
        address: format!("http://{}", listener.local_addr().unwrap()),
        pages: Arc::default(),
        asked: Arc::default(),
    };
    let (pages, asked) = (site.pages.clone(), site.asked.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = String::new();
            let mut from = BufReader::new(stream.try_clone().unwrap());
            while !head.ends_with("\r\n\r\n") {
                from.read_line(&mut head).unwrap();
            }
            let path = head.split(' ').nth(1).unwrap().to_string();
            asked.lock().unwrap().push(head);
            let none = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string();
            let answer = pages.lock().unwrap().get(&path).cloned();
            let _ = stream.write_all(answer.unwrap_or(none).as_bytes());
        }
    });
    site
}

impl Site {
    fn put(&self, path: &str, head: &str, body: &str) {
        let answer = format!(
            "HTTP/1.1 {head}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        self.pages.lock().unwrap().insert(path.into(), answer);
    }

    fn at(&self, path: &str) -> String {
        format!("{}{path}", self.address)
    }
}

fn feed(entries: &[(&str, &str)]) -> String {
    let entries: String = entries
        .iter()
        .map(|(id, title)| {
            format!(
                "<item><guid>{id}</guid><title>{title}</title><link>https://example.com/{id}</link>\
                 <description>&lt;p&gt;Text of {title}&lt;/p&gt;</description></item>"
            )
        })
        .collect();
    format!("<rss version=\"2.0\"><channel><title>Haberler</title>{entries}</channel></rss>")
}

async fn blocking<T: Send + 'static>(
    r: &Running,
    work: impl FnOnce(&cortex_server::web::App) -> T + Send + 'static,
) -> T {
    let app = r.app.clone();
    tokio::task::spawn_blocking(move || work(&app))
        .await
        .unwrap()
}

#[tokio::test]
async fn a_feed_is_found_read_once_and_says_when_it_fails() {
    let r = start().await;
    let s = site();
    s.put(
        "/",
        "200 OK",
        "<html><link rel='alternate' type='application/rss+xml' href='/f'>",
    );
    s.put(
        "/f",
        "200 OK\r\nETag: \"1\"",
        &feed(&[("a", "One"), ("b", "Two")]),
    );
    let page = s.address.clone();
    blocking(&r, move |app| {
        let store = &app.store;
        let id = store.add_source(&page, false, false).unwrap().unwrap();
        assert_eq!(
            store.add_source(&page, false, false).unwrap(),
            Err(NotAdded::Exists)
        );
        let source = store.source(id).unwrap().unwrap();
        assert_eq!(
            (source.title.as_str(), source.state.as_str()),
            ("Haberler", "works")
        );
        // What was there before is no news.
        assert_eq!(source.unseen, 0);
        assert_eq!(
            store.items(From::Source(id), "", i64::MAX).unwrap().len(),
            2
        );

        s.put("/f", "304 Not Modified", "");
        assert!(!store.check_source(id).unwrap());
        assert!(
            s.asked
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .contains("If-None-Match: \"1\"")
        );

        s.put("/f", "200 OK", &feed(&[("c", "Three"), ("a", "One")]));
        store.check_source(id).unwrap();
        let items = store.items(From::Source(id), "", i64::MAX).unwrap();
        assert_eq!((items.len(), items[0].title.as_str()), (3, "Three"));
        assert_eq!(store.source(id).unwrap().unwrap().unseen, 1);
        assert_eq!(
            store.item(items[0].id).unwrap().unwrap().text,
            "Text of Three"
        );
        assert_eq!(
            store.items(From::Feeds, "of thr", i64::MAX).unwrap().len(),
            1
        );

        s.put("/f", "503 Busy\r\nRetry-After: 7200", "");
        assert!(!store.check_source(id).unwrap());
        let source = store.source(id).unwrap().unwrap();
        assert_eq!(
            (source.state.as_str(), source.problem.as_str()),
            ("shaky", "HTTP 503")
        );
        assert!(source.next_at >= now_ms() + 7_100_000);
        s.put("/f", "200 OK", "<html>moved</html>");
        assert!(!store.check_source(id).unwrap());
        // Told once, when it is the third time.
        assert!(store.check_source(id).unwrap());
        assert!(!store.check_source(id).unwrap());
        let source = store.source(id).unwrap().unwrap();
        assert_eq!(
            (source.state.as_str(), source.problem.as_str()),
            ("broken", "not_a_feed")
        );
        assert!(source.next_at <= now_ms() + 24 * 3_600_000);
        // What it had stays.
        assert_eq!(
            store.items(From::Source(id), "", i64::MAX).unwrap().len(),
            3
        );
    })
    .await;
}

#[tokio::test]
async fn a_list_of_another_reader_is_taken_and_given() {
    let r = start().await;
    let secret = r.sign_in().await;
    let list = r#"<opml><body><outline text="A &amp; B"><outline type="rss" text="A &amp; B"
        xmlUrl="https://example.com/a?x=1&amp;y=2"/></outline><outline xmlUrl="::"/></body></opml>"#;
    let (_, taken) = r
        .ask("POST /api/sources/opml", &secret, json!({ "text": list }))
        .await;
    assert_eq!(taken, json!({ "added": 1, "known": 0 }));
    let (_, given) = r.ask("GET /api/sources/opml", &secret, json!({})).await;
    let given = given["text"].as_str().unwrap();
    assert!(given.contains(r#"text="A &amp; B""#), "{given}");
    let (_, again) = r
        .ask("POST /api/sources/opml", &secret, json!({ "text": given }))
        .await;
    assert_eq!(again, json!({ "added": 0, "known": 1 }));
    let (status, _) = r
        .ask("POST /api/sources/opml", &secret, json!({ "text": "no" }))
        .await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn the_model_reads_what_is_new_without_tools_and_up_to_a_limit() {
    let r = start().await;
    let s = site();
    s.put(
        "/f",
        "200 OK",
        &feed(&[("a", "One"), ("b", "Two"), ("c", "C"), ("d", "D")]),
    );
    let note = json!({ "summary": "Kısa", "why": "x", "doubt": "", "importance": 4 });
    let (address, asked) = model(vec![
        json!({ "content": note.to_string() }),
        json!({ "content": "I will not." }),
    ]);
    blocking(&r, move |app| {
        let store = &app.store;
        let id = store.add_source(&s.at("/f"), true, false).unwrap().unwrap();
        assert_eq!(
            store.read_one(None).unwrap(),
            Reading::Later(Purpose::News, "no_model".into())
        );
        store.set_model(&address, "m").unwrap().unwrap();
        store.set_reading("Rust", 2).unwrap();
        store.set_language("tr").unwrap();
        assert_eq!(store.read_one(None).unwrap(), Reading::One);
        assert_eq!(store.read_one(None).unwrap(), Reading::One);
        assert_eq!(
            store.read_one(None).unwrap(),
            Reading::Nothing,
            "two on a day"
        );
        let items = store.items(From::Source(id), "", i64::MAX).unwrap();
        let states: Vec<&str> = items.iter().map(|i| i.note_state.as_str()).collect();
        // Of a new feed only three are read; the last one is old.
        assert_eq!(states, ["done", "failed", "waiting", ""]);
        assert_eq!(items[0].note["summary"], "Kısa");
        assert!(
            !items[0].seen,
            "that the model read it is not that the owner did"
        );
        let source = store.source(id).unwrap().unwrap();
        assert_eq!(source.last_read.unwrap().id, items[0].id);
        let notices = store.notices().unwrap();
        assert_eq!(
            (notices.len(), notices[0].kind.as_str()),
            (1, "news_important")
        );
        let asked = asked.lock().unwrap();
        assert!(asked[0].get("tools").is_none());
        let system = asked[0]["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("in Turkish") && system.contains("Rust"));
        assert!(!system.contains("Text of"));
    })
    .await;
}

/// Jobs, news and mail can have a model of their own; what has none is done by
/// the one of the chat, and one that does not work holds up only its own work.
#[tokio::test]
async fn each_kind_of_work_can_have_its_own_model() {
    let r = start().await;
    let s = site();
    s.put("/f", "200 OK", &feed(&[("a", "One")]));
    s.put("/m", "200 OK", &feed(&[("b", "Two")]));
    let note = json!({ "summary": "s", "why": "", "doubt": "", "importance": 0 });
    let note = json!({ "content": note.to_string() });
    let (chats, by_chat) = model(vec![json!({ "content": "chat" }), note.clone()]);
    let (jobs, by_jobs) = model(vec![
        json!({ "content": "job" }),
        json!({ "content": "more of the job" }),
    ]);
    let (mails, by_mail) = model(vec![note]);
    blocking(&r, move |app| {
        let store = &app.store;
        let choose = |purpose, address: &str| {
            let done = store.set_model_for(purpose, address, "m");
            done.unwrap().unwrap();
        };
        choose(Purpose::Chat, &chats);
        choose(Purpose::Jobs, &jobs);
        choose(Purpose::Mail, &mails);
        choose(Purpose::News, "http://127.0.0.1:1");
        let plan = Plan::Days {
            days: vec![1, 2, 3, 4, 5, 6, 7],
            time: "09:00".into(),
        };
        store
            .put_job(None, "J", "do", &plan, false)
            .unwrap()
            .unwrap();
        let db = rusqlite::Connection::open(app_db(app)).unwrap();
        db.execute("UPDATE jobs SET next_at = ?1", [now_ms() - 1_000])
            .unwrap();
        app.chats.do_jobs().unwrap();
        let chat = store.jobs().unwrap()[0].runs[0].chat.unwrap();
        let said = |chat: i64, what: &str| {
            until(|| {
                let shown = app.chats.chat(chat).unwrap().unwrap();
                let last = shown.messages.last().unwrap();
                assert_ne!(last.state, "failed", "{}", last.error);
                last.state == "done" && last.text == what
            });
        };
        said(chat, "job");
        // The owner goes on with it: still work of that model.
        until(|| {
            app.chats
                .send(Some(chat), "", true, "and?")
                .unwrap()
                .is_ok()
        });
        said(chat, "more of the job");
        let own = app.chats.send(None, "", false, "hello").unwrap().unwrap();
        said(own, "chat");

        store.add_source(&s.at("/f"), true, false).unwrap().unwrap();
        let mail = store.add_source(&s.at("/m"), true, false).unwrap().unwrap();
        db.execute("UPDATE sources SET kind = 'mail' WHERE id = ?1", [mail])
            .unwrap();
        let states = || {
            let sql = "SELECT s.kind = 'mail', i.note_state FROM items i
                       JOIN sources s ON s.id = i.source_id ORDER BY 1";
            let mut stmt = db.prepare(sql).unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(1)).unwrap();
            rows.map(Result::unwrap).collect::<Vec<_>>()
        };
        assert!(!store.read_waiting(|| true).unwrap(), "something is left");
        assert_eq!(states(), ["waiting", "done"]);
        // Without one of its own the news go to the model of the chat.
        store.set_model_for(Purpose::News, "", "").unwrap().unwrap();
        assert!(store.read_waiting(|| true).unwrap());
        assert_eq!(states(), ["done", "done"]);
        let count = |asked: &Mutex<Vec<Value>>| asked.lock().unwrap().len();
        assert_eq!(
            (count(&by_chat), count(&by_jobs), count(&by_mail)),
            (2, 2, 1)
        );
    })
    .await;
}

fn until(what: impl Fn() -> bool) {
    let started = Instant::now();
    while !what() {
        assert!(started.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test]
async fn after_news_each_change_is_asked_for_and_proposals_stay_off() {
    let r = start().await;
    let event = json!({ "title": "Diş", "starts": "2027-02-01T10:00" });
    let (address, asked) = model(vec![
        using("plan_event", event.clone()),
        using("add_feed", json!({ "address": "https://example.com/feed" })),
        using(
            "plan_job",
            json!({ "title": "J", "text": "do", "every": 60 }),
        ),
        using("news", json!({})),
        using("plan_event", event),
        json!({ "content": "done" }),
    ]);
    blocking(&r, move |app| {
        let store = &app.store;
        store.set_model(&address, "m").unwrap().unwrap();
        store.set_ask_when(AskWhen::Never).unwrap();
        let chat = app.chats.send(None, "", true, "go").unwrap().unwrap();
        let actions = || {
            let mut chat = app.chats.chat(chat).unwrap().unwrap();
            chat.messages.pop().unwrap().actions
        };
        until(|| actions().iter().any(|a| a.state == "waiting"));
        let all = actions();
        let states: Vec<&str> = all.iter().map(|a| a.state.as_str()).collect();
        assert_eq!(states, ["done", "done", "done", "done", "waiting"]);
        assert!(all[4].outside);
        assert_eq!(store.events().unwrap().len(), 1);
        let source = &store.sources().unwrap()[0];
        assert_eq!(
            (source.state.as_str(), source.checked_at),
            ("proposed", None)
        );
        assert_eq!(store.due_source().unwrap(), None);
        let job = &store.jobs().unwrap()[0];
        assert!(job.proposed && !job.on && job.next_at.is_none());
        let waiting = |n: &cortex_server::notices::Notice| n.kind == "approval" && !n.seen;
        assert!(store.notices().unwrap().iter().any(waiting));
        // Even "everything in this chat" does not open it again.
        assert!(store.decide(all[4].id, true, true, "x").unwrap());
        until(|| app.chats.chat(chat).unwrap().unwrap().messages[1].state == "done");
        assert_eq!(store.events().unwrap().len(), 2);
        assert!(!store.notices().unwrap().iter().any(waiting));
        assert!(
            asked.lock().unwrap()[4]
                .to_string()
                .contains("text of strangers")
        );
        assert!(store.switch_job(job.id, true).unwrap());
        assert!(!store.jobs().unwrap()[0].proposed);
    })
    .await;
}

#[tokio::test]
async fn a_job_runs_once_when_it_is_due() {
    let r = start().await;
    let (address, asked) = model(vec![json!({ "content": "All is well." })]);
    blocking(&r, move |app| {
        let store = &app.store;
        let due = || app.chats.do_jobs().unwrap();
        let plan = Plan::Days {
            days: vec![1, 2, 3, 4, 5, 6, 7],
            time: "09:00".into(),
        };
        let id = store
            .put_job(None, "Sabah", "look around", &plan, false)
            .unwrap()
            .unwrap();
        let job = || store.jobs().unwrap().remove(0);
        let set = |at: i64| {
            let db = rusqlite::Connection::open(app_db(app)).unwrap();
            db.execute("UPDATE jobs SET next_at = ?1", [at]).unwrap();
        };
        due();
        assert!(job().runs.is_empty(), "not due yet");
        // Without a model it cannot start, and says so.
        set(now_ms() - 1_000);
        due();
        assert_eq!(job().runs[0].state, "no_model");
        assert!(job().next_at.unwrap() > now_ms());
        store.set_model(&address, "m").unwrap().unwrap();
        // The server was off for some hours: once is enough.
        set(now_ms() - 5 * 3_600_000);
        due();
        due();
        assert_eq!(job().runs.len(), 2);
        let chat = job().runs[0].chat.unwrap();
        until(|| {
            due();
            job().runs[0].state == "done"
        });
        assert!(
            store.chats().unwrap().is_empty(),
            "runs are listed at the job"
        );
        let shown = app.chats.chat(chat).unwrap().unwrap();
        assert_eq!(
            (shown.title.as_str(), shown.messages[1].text.as_str()),
            ("Sabah", "All is well.")
        );
        assert!(
            asked.lock().unwrap()[0]
                .to_string()
                .contains("runs by a schedule")
        );
        // Off for days: told, not done.
        set(now_ms() - 3 * 24 * 3_600_000);
        due();
        assert_eq!(job().runs[0].state, "missed");
        let kinds: Vec<String> = store
            .notices()
            .unwrap()
            .into_iter()
            .map(|n| n.kind)
            .collect();
        assert_eq!(kinds, ["job_missed", "job_done", "job_failed"]);
        // After an emergency stop nothing starts.
        app.chats.halt().unwrap();
        set(now_ms() - 1_000);
        due();
        assert_eq!(job().runs.len(), 3);
        assert!(store.remove_job(id).unwrap());
    })
    .await;
}

fn app_db(app: &cortex_server::web::App) -> std::path::PathBuf {
    // The secret of the server lies in its folder.
    let mut folders = app.files.secret().iter().map(|f| f.join("server.db"));
    folders.find(|f| f.is_file()).unwrap()
}

#[tokio::test]
async fn the_calendar_shows_own_and_foreign_events_and_reminds() {
    let r = start().await;
    let secret = r.sign_in().await;
    let s = site();
    s.put(
        "/c.ics",
        "200 OK",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Tatiller\r\nBEGIN:VEVENT\r\nUID:1\r\n\
         DTSTART;VALUE=DATE:20270101\r\nRRULE:FREQ=YEARLY\r\nSUMMARY:Yılbaşı\r\nEND:VEVENT\r\n\
         END:VCALENDAR\r\n",
    );
    let body = json!({ "address": s.at("/c.ics") });
    let (status, _) = r.ask("POST /api/sources", &secret, body).await;
    assert_eq!(status, 200);
    let event = json!({ "title": "Ders", "starts": "2028-01-03T09:00", "ends": "2028-01-03T10:00",
                        "repeats": "daily", "until": "2028-01-05", "remind": 30 });
    let (status, made) = r.ask("POST /api/events", &secret, event).await;
    assert_eq!(status, 200);
    let day = |text: &str| cortex_server::calendar::moment(text).unwrap();
    let between = json!({ "from": day("2027-12-31"), "to": day("2028-01-10") });
    let (_, shown) = r
        .ask("POST /api/events/between", &secret, between.clone())
        .await;
    let titles = |shown: &Value| -> Vec<String> {
        let all = shown["events"].as_array().unwrap().iter();
        all.map(|e| e["title"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(titles(&shown), ["Yılbaşı", "Ders", "Ders", "Ders"]);
    assert_eq!(shown["events"][0]["day"], "2028-01-01");
    let (id, time) = (made["id"].as_i64().unwrap(), &shown["events"][2]["time"]);
    let skip = format!("POST /api/events/{id}/skip");
    assert_eq!(r.ask(&skip, &secret, json!({ "time": time })).await.0, 200);
    let (_, shown) = r.ask("POST /api/events/between", &secret, between).await;
    assert_eq!(titles(&shown), ["Yılbaşı", "Ders", "Ders"]);
    let (status, _) = r
        .ask("POST /api/events", &secret, json!({ "title": "x" }))
        .await;
    assert_eq!(status, 400);

    let nine = day("2028-01-03T09:00");
    blocking(&r, move |app| {
        let remind = |at: i64| app.store.due_reminders(at).unwrap().len();
        assert_eq!(remind(nine - 40 * 60_000), 0);
        assert_eq!(remind(nine - 29 * 60_000), 1);
        assert_eq!(remind(nine - 28 * 60_000), 0, "only once");
        // The server was off over the next one, which is long past.
        assert_eq!(remind(nine + 2 * 24 * 3_600_000 + 5 * 3_600_000), 0);
    })
    .await;
}

#[tokio::test]
async fn a_sign_goes_out_without_what_it_is_about() {
    let r = start().await;
    let s = site();
    s.put("/topic", "200 OK", "");
    blocking(&r, move |app| {
        let store = &app.store;
        store.set_notice_address(&s.at("/topic")).unwrap().unwrap();
        assert!(store.set_notice_address(&s.at("/none")).unwrap().is_err());
        store.notice("job_done", "Secret title", None).unwrap();
        store.send_sign().unwrap();
        let sent = || {
            s.asked
                .lock()
                .unwrap()
                .iter()
                .filter(|a| a.contains("/topic"))
                .count()
        };
        assert_eq!(sent(), 1, "the owner may be at the page");
        let db = rusqlite::Connection::open(app_db(app)).unwrap();
        db.execute("UPDATE notices SET at = at - 60000", [])
            .unwrap();
        clock::by_time(app).unwrap();
        clock::by_time(app).unwrap();
        assert_eq!(sent(), 2);
        assert!(!s.asked.lock().unwrap().iter().any(|a| a.contains("Secret")));
    })
    .await;
}

#[tokio::test]
async fn words_are_found_inside_of_files() {
    let r = start().await;
    let secret = r.sign_in().await;
    let folder = r.dir.path().join("docs");
    std::fs::create_dir_all(folder.join("deep")).unwrap();
    std::fs::write(folder.join("deep/a.txt"), "one\nBugün GÜNLÜK toplantı\n").unwrap();
    std::fs::write(folder.join("b.bin"), b"gunluk\0").unwrap();
    std::fs::write(r.dir.path().join("data/note"), "gunluk").unwrap();
    let ask = |path: std::path::PathBuf| {
        format!(
            "GET /api/files/search?path={}&text=g%C3%BCnl%C3%BCk",
            path.display()
        )
    };
    let (_, found) = r.ask(&ask(folder), &secret, json!({})).await;
    let hits = found["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1, "{found}");
    assert_eq!(hits[0]["line"], 2);
    assert_eq!(hits[0]["text"], "Bugün GÜNLÜK toplantı");
    // The folder of the server itself stays closed.
    let (_, all) = r.ask(&ask(r.dir.path().into()), &secret, json!({})).await;
    assert_eq!(all["hits"].as_array().unwrap().len(), 1);
}
