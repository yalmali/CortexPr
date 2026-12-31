//! The pages of the server, used against a real server in a temporary folder.

use std::path::Path;
use std::time::Duration;

use cortex_link::client::Client;
use cortex_link::shared;
use serde_json::{Value, json};
use tokio::runtime::Runtime;

use super::hand::Hand;
use super::served::{self, Running};
use crate::server::files::{self, Place};
use crate::shell::Page;

struct Served {
    // Its tasks end with it.
    run: Runtime,
    server: Running,
    secret: String,
    hand: Hand,
}

/// A window at `page`, signed in at a new server. None without graphics.
fn served(page: Page) -> Option<Served> {
    let mut hand = Hand::new(page)?;
    let run = Runtime::new().unwrap();
    let server = run.block_on(served::start());
    let secret = run.block_on(server.sign_in());
    let client = Client::here(server.port, secret.clone());
    hand.shell.use_link(Some(client), "");
    Some(Served {
        run,
        server,
        secret,
        hand,
    })
}

impl Served {
    fn ask(&self, what: &str, body: Value) -> Value {
        let (status, answer) = self.run.block_on(self.server.ask(what, &self.secret, body));
        assert_eq!(status, 200, "{what}: {answer}");
        answer
    }

    fn uses_model(&self, answers: Vec<Value>) {
        let (address, _) = served::model(answers);
        let model = json!({ "address": address, "name": "small", "key": "" });
        self.ask("POST /api/model", model);
    }
}

#[test]
fn a_question_is_sent_and_answered() {
    let Some(mut s) = served(Page::Machine) else {
        return;
    };
    let text = "Like **this**:\n\n```sh\nls -la\n```\nDone.";
    s.uses_model(vec![json!({ "content": text })]);
    s.hand.press("Chat");
    s.hand.types("Write a message", "How do I list files?");
    s.hand.press("Send");
    s.hand.sees("ls -la");
    s.hand.sees("Done.");
    super::save(&mut s.hand.head, "Chat-answered");
    assert!(s.hand.is_seen("How do I list files?"));
    s.hand.press("Delete chat");
    s.hand.sees("Delete for good?");
    s.hand.press("Delete chat");
    s.hand.misses("ls -la");
    assert_eq!(s.ask("GET /api/chats", Value::Null)["chats"], json!([]));
}

#[test]
fn a_command_runs_only_after_a_press() {
    let Some(mut s) = served(Page::Chat) else {
        return;
    };
    let file = s.hand.folder.path().join("made");
    let command = format!("touch {}", file.display());
    let input = json!({ "command": command, "reason": "To see whether it works." });
    s.uses_model(vec![
        served::using("run", input),
        json!({ "content": "Then I leave it." }),
    ]);
    s.hand.types("Write a message", "Make a file");
    s.hand.press("Send");
    s.hand.sees("To see whether it works.");
    assert!(!file.exists());
    s.hand.press("Do not allow");
    s.hand.misses("Do not allow");
    s.hand.sees("Then I leave it.");
    assert!(!file.exists());
}

#[test]
fn files_go_there_and_come_back() {
    let Some(mut s) = served(Page::Files) else {
        return;
    };
    let far = s.server.dir.path().join("far");
    std::fs::create_dir(&far).unwrap();
    // More than one piece.
    let data: Vec<u8> = (0..9_000_000u32).map(|n| (n % 251) as u8).collect();
    let near = s.hand.folder.path().join("sent.bin");
    std::fs::write(&near, &data).unwrap();
    s.hand.sees("Send files");
    files::go(&mut s.hand.shell, Place::at(far.display().to_string()));
    s.hand.sees("This folder is empty.");
    files::send_files(&mut s.hand.shell, vec![near.clone()]);
    s.hand.sees("Actions for sent.bin");
    assert_eq!(std::fs::read(far.join("sent.bin")).unwrap(), data);

    s.hand.press("sent.bin");
    s.hand.press("Download");
    let back = s.hand.folder.path().join("sent (2).bin");
    for _ in 0..2000 {
        s.hand.step(&[]);
        if back.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    assert_eq!(std::fs::read(back).unwrap(), data);
}

#[test]
fn a_server_is_connected_with_its_code() {
    let Some(mut s) = served(Page::Chat) else {
        return;
    };
    let code = s.run.block_on(s.server.code()).to_string();
    s.hand.shell.use_link(None, "");
    s.hand.types("Code", &code);
    s.hand.types("Name for this server", "Attic");
    s.hand.press("Connect");
    s.hand.sees("Attic");
    s.hand.sees("Connect a model first");
}

#[test]
fn an_event_is_written_and_removed() {
    let Some(mut s) = served(Page::Calendar) else {
        return;
    };
    s.hand.press("New event");
    s.hand.types("Title", "Dentist");
    s.hand.press("Save");
    s.hand.misses("Cancel");
    s.hand.sees("Dentist");
    s.hand.press("Remove");
    s.hand.misses("Dentist");
}

fn git(folder: &std::path::Path, args: &[&str]) {
    let who = ["-c", "user.name=Ada", "-c", "user.email=ada@example.com"];
    let done = std::process::Command::new("git")
        .args(who)
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
}

#[test]
fn a_shared_project_is_looked_after() {
    let Some(mut s) = served(Page::Chat) else {
        return;
    };
    let folder = s.hand.folder.path().join("shop");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "one\n").unwrap();
    git(&folder, &["init", "-q"]);
    git(&folder, &["add", "-A"]);
    git(&folder, &["commit", "-qm", "first"]);
    let client = || Client::here(s.server.port, s.secret.clone());
    let begin = shared::Send::default();
    shared::share(client(), "", &folder, "Shop", &begin).unwrap();
    let id = shared::project_id(&client(), "Shop").unwrap();

    // Nobody accepts what their own computer sent, so a second one sends.
    let other = s.run.block_on(s.server.sign_in());
    let copy = shared::Copy {
        folder: folder.clone(),
        client: Client::here(s.server.port, other),
        id,
    };
    std::fs::write(folder.join("a.txt"), "two\n").unwrap();
    git(&folder, &["commit", "-qam", "second"]);
    let send = shared::Send {
        title: "Count to two".into(),
        patience: Some(Duration::ZERO),
        ..Default::default()
    };
    copy.send(&send).unwrap();
    s.hand.shell.show(Page::Projects);
    s.hand.sees("Waits for you");
    super::save(&mut s.hand.head, "Project-waits");
    s.hand.press("Accept");
    s.hand.misses("Waits for you");
    let change = copy.follow(2, None).unwrap();
    assert_eq!(change["state"], "landed", "{change}");

    s.hand.sees("Nothing is planned.");
    s.hand.types("What has to be done?", "Count the stock");
    s.hand.press("Add");
    s.hand.sees("Count the stock");
    s.hand.press("I do this");
    s.hand.press("Done");
    s.hand.sees("Nothing is planned.");
    s.hand.types("Your message", "The stock is counted.");
    s.hand.press("Send");
    s.hand.sees("The stock is counted.");
    s.hand.types("Name of the person", "Grace");
    s.hand.press("Invite");
    s.hand.sees("cortex server connect");
    super::save(&mut s.hand.head, "Project");
}

/// The forms that a page opens; their pictures too with `CORTEX_APP_SHOTS`.
#[test]
fn every_form_opens_and_closes() {
    let Some(mut s) = served(Page::Calendar) else {
        return;
    };
    for (button, name) in [("New event", "Event"), ("New job", "Job")] {
        s.hand.press(button);
        s.hand.sees("Cancel");
        super::save(&mut s.hand.head, &format!("Form-{name}"));
        s.hand.press("Cancel");
        s.hand.misses("Cancel");
    }
    s.hand.shell.show(Page::Files);
    s.hand.press("Send files");
    s.hand.sees("Cancel");
    for _ in 0..60 {
        s.hand.step(&[]);
    }
    super::save(&mut s.hand.head, "Form-Picker");
    s.hand.press("Cancel");
    s.hand.misses("Cancel");
    s.hand.press("Trash");
    super::save(&mut s.hand.head, "Form-Trash");
    s.hand.shell.use_link(None, "");
    s.hand.sees("Connect your server");
    super::save(&mut s.hand.head, "Form-Connect");
}

#[test]
fn a_mail_is_answered_with_a_press() {
    let Some(mut s) = served(Page::Mail) else {
        return;
    };
    served::post::keep_keys();
    let mail = served::post::mail_server();
    let first = served::post::message("1", "Lunch", "Tomorrow at one?");
    mail.post.lock().unwrap().messages.push(first);
    s.hand.types("Mail address", "ada@example.org");
    s.hand.types("App password", served::post::PASSWORD);
    s.hand.press("Servers, if they are not found");
    s.hand.types("For reading", &mail.imap);
    s.hand.types("For sending (empty: only read)", &mail.smtp);
    s.hand.press("Connect the mailbox");
    s.hand.sees("Lunch");
    s.hand.press("Open");
    s.hand.sees("Tomorrow at one?");
    s.hand.press("Answer");
    s.hand.sees("Answer to “Lunch”");
    s.hand.press("Send");
    s.hand.sees("Send this mail to ben@example.org?");
    assert!(mail.post.lock().unwrap().sent.is_empty());
    s.hand.press("Send");
    s.hand.sees("ben@example.org · sent");
    let sent = mail.post.lock().unwrap().sent.clone();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("Subject: Re: Lunch"));
}

#[test]
fn a_program_and_a_skill_are_connected_with_a_press() {
    let Some(mut s) = served(Page::Programs) else {
        return;
    };
    let folder = tempfile::TempDir::new().unwrap();
    let skill = folder.path().join("tea");
    std::fs::create_dir(&skill).unwrap();
    let text = "---\nname: tea\ndescription: Brews tea\n---\nFirst boil water.";
    std::fs::write(skill.join("SKILL.md"), text).unwrap();
    let place = "Folder or ZIP file on this server, or a git address with https://";
    s.hand.types(place, folder.path().to_str().unwrap());
    s.hand.press("Add");
    s.hand.sees("Brews tea");
    s.hand.types("Name", "Notes");
    s.hand.types(
        "Command, or address with https://",
        "http://127.0.0.1:9/mcp",
    );
    s.hand.press("Connect");
    s.hand.sees("Notes");
    s.hand.press("Try it now");
    s.hand.sees("Notes");
}

#[test]
fn a_pack_is_looked_at_added_and_its_screen_opened() {
    let Some(mut s) = served(Page::Programs) else {
        return;
    };
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../link/pack-example");
    let place = "Folder or ZIP file of a pack on this server, or its git address";
    s.hand
        .types(place, folder.canonicalize().unwrap().to_str().unwrap());
    s.hand.press("Look what is in it");
    s.hand.sees("Runs a program without the internet:");
    s.hand.press("Add this pack");
    s.hand.sees("Countdown 1.0");
    s.hand.press("Days until a date");
    s.hand.sees("Date, as 2027-04-23");
}

#[test]
fn health_data_is_read_and_drawn() {
    let Some(mut s) = served(Page::Health) else {
        return;
    };
    let folder = tempfile::TempDir::new().unwrap();
    let file = folder.path().join("lab.json");
    let row = |id: &str, day: &str, value: i64| {
        json!({ "resource": { "resourceType": "Observation", "id": id,
            "code": { "text": "Ferritin" }, "effectiveDateTime": day,
            "valueQuantity": { "value": value, "unit": "ng/mL" },
            "referenceRange": [{ "low": { "value": 15 }, "high": { "value": 150 } }] } })
    };
    let entries = [row("1", "2026-01-10", 30), row("2", "2026-06-10", 9)];
    let bundle = json!({ "resourceType": "Bundle", "entry": entries });
    std::fs::write(&file, bundle.to_string()).unwrap();
    s.hand.types("File on this server", file.to_str().unwrap());
    s.hand.press("Read the file");
    s.hand.sees("Ferritin: 9 ng/mL");
    s.hand.sees("outside of the usual");
    s.hand.press("Open");
    s.hand.sees("Close");
}

#[test]
fn the_desktop_is_fetched_started_and_ended() {
    use std::os::unix::fs::PermissionsExt;
    let Some(mut s) = served(Page::Chat) else {
        return;
    };
    // What stands beside the server does as `cortex-desk` would.
    let folder = s.server.dir.path().to_path_buf();
    let program = folder.join("cortex-desk");
    let text = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\ncase $1 in\n\
                status) ready=null; [ -e got ] && ready='\"1\"'; on=false; [ -e on ] && on=true\n\
                echo \"{\\\"ready\\\":$ready,\\\"on\\\":$on}\";;\n\
                get) touch got;;\non) touch on;;\noff) rm on;;\nesac\n";
    std::fs::write(&program, text).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    s.hand.press("Machine");
    s.hand.press("Fetch Selkies");
    s.hand.press("Start the desktop");
    s.hand.sees("It takes the size");
    s.hand.press("Open and control");
    s.hand.press("End the desktop");
    s.hand.sees("Unsaved work is lost.");
    assert!(folder.join("on").exists());
    s.hand.press("End the desktop");
    s.hand.sees("Start the desktop");
    assert!(!folder.join("on").exists());
    assert!(s.hand.shell.opens.is_empty(), "nothing answers there");
}

#[test]
fn every_page_of_the_server_has_names_and_room() {
    let Some(mut s) = served(Page::Chat) else {
        return;
    };
    let mut faults = Vec::new();
    for page in super::PAGES {
        s.hand.shell.show(page);
        super::pump(
            &mut s.hand.head,
            &mut s.hand.shell,
            Duration::from_millis(700),
        );
        faults.extend(s.hand.faults(&format!("{page:?}")));
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn chosen_files_and_folders_go_there_and_a_folder_comes_back() {
    let Some(mut s) = served(Page::Files) else {
        return;
    };
    // Not the home folder of the server: here that is the one of the developer.
    let far = s.server.dir.path().join("far");
    std::fs::create_dir(&far).unwrap();
    files::go(&mut s.hand.shell, Place::at(far.display().to_string()));
    s.hand.sees("This folder is empty.");
    let near = s.hand.folder.path().join("things");
    std::fs::create_dir_all(near.join("photos/summer")).unwrap();
    std::fs::write(near.join("photos/summer/a.txt"), "a").unwrap();
    std::fs::write(near.join("photos/b.txt"), "b").unwrap();
    std::fs::write(near.join("one.txt"), "1").unwrap();
    std::fs::write(near.join("stays.txt"), "2").unwrap();

    s.hand.press("Send files");
    s.hand.types("Folder", near.to_str().unwrap());
    s.hand.press("Go");
    s.hand.press("Choose photos");
    s.hand.press("Choose one.txt");
    super::save(&mut s.hand.head, "Form-Chosen");
    s.hand.press("Send 2 chosen");
    s.hand.sees("Actions for one.txt");
    s.hand.sees("Actions for photos");
    let there = |name: &str| std::fs::read_to_string(far.join(name)).unwrap_or_default();
    assert_eq!(there("photos/summer/a.txt"), "a");
    assert_eq!(there("photos/b.txt") + &there("one.txt"), "b1");
    assert!(!far.join("stays.txt").exists());

    s.hand.press("Actions for photos");
    s.hand.press("Download");
    let back = s.hand.folder.path().join("photos/summer/a.txt");
    let is_there = |s: &mut Served, done: &dyn Fn(&Served) -> bool| {
        (0..2000).any(|_| {
            s.hand.step(&[]);
            std::thread::sleep(std::time::Duration::from_millis(3));
            done(s)
        })
    };
    assert!(is_there(&mut s, &|_| back.exists()));

    // From the chat, the message says where it is.
    let two = near.join("stays.txt");
    let place = cortex_link::files::encode(far.to_str().unwrap());
    files::send_into(&mut s.hand.shell, vec![two], place, true);
    let line = format!("{}\n", far.join("stays.txt").display());
    assert!(is_there(&mut s, &|s| s.hand.shell.there.chat.draft == line));
}
