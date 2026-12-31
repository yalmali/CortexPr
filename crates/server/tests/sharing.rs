//! Shared projects: people, changes that come in one after the other, checks.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Running, start};
use cortex_server::repo::{Repo, problem};
use serde_json::{Value, json};

/// Git of a person's computer.
fn git(folder: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "init.defaultBranch=main"])
        .args(args)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {error}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn put(folder: &Path, name: &str, text: &str) -> String {
    let path = folder.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    git(folder, &["add", "-A"]);
    git(folder, &["commit", "-qm", name]);
    git(folder, &["rev-parse", "HEAD"])
}

struct Shared {
    r: Running,
    owner: String,
    id: i64,
    /// The first copy, of the owner.
    first: PathBuf,
}

impl Shared {
    async fn ask(&self, what: &str, secret: &str, body: Value) -> (u16, Value) {
        let (method, path) = what.split_once(' ').unwrap();
        let path = format!("{method} /api/projects/{}{path}", self.id);
        self.r.ask(&path, secret, body).await
    }

    /// A person with one computer.
    async fn person(&self, name: &str, role: &str) -> (i64, String) {
        let body = json!({ "name": name, "project": self.id, "role": role });
        let (status, made) = self.r.ask("POST /api/people", &self.owner, body).await;
        assert_eq!(status, 200, "{made}");
        let code = made["code"].as_str().unwrap();
        let link = code.rsplit('/').next().unwrap();
        let body = json!({ "link": link, "name": "Laptop" });
        let (_, signed) = self.r.ask("POST /api/sign-in", "", body).await;
        (
            made["id"].as_i64().unwrap(),
            signed["secret"].as_str().unwrap().to_string(),
        )
    }

    fn copy(&self, name: &str) -> PathBuf {
        let to = self.r.dir.path().join(name);
        let from = self.first.to_str().unwrap();
        git(self.r.dir.path(), &["clone", "-q", from, name]);
        to
    }

    async fn send(&self, secret: &str, folder: &Path, title: &str) -> (u16, Value) {
        let bundle = self.r.dir.path().join(format!("{title}.bundle"));
        let path = bundle.to_str().unwrap();
        git(folder, &["bundle", "create", "-q", path, "HEAD"]);
        self.send_file(secret, &bundle, title).await
    }

    async fn send_file(&self, secret: &str, bundle: &Path, title: &str) -> (u16, Value) {
        let data = std::fs::read(bundle).unwrap();
        let (status, up) = self
            .ask("POST /upload", secret, json!({ "size": data.len() }))
            .await;
        if status != 200 {
            return (status, up);
        }
        let mut request = format!(
            "PUT /api/files/upload/{}?from=0 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
             Authorization: Bearer {secret}\r\nContent-Length: {}\r\n\r\n",
            up["id"].as_str().unwrap(),
            self.r.port,
            data.len()
        )
        .into_bytes();
        request.extend(data);
        let answer = String::from_utf8_lossy(&self.r.bytes(&request).await).into_owned();
        assert!(answer.contains("\"done\":true"), "{answer}");
        let body = json!({ "bundle": up["name"], "title": title });
        self.ask("POST /changes", secret, body).await
    }

    async fn change(&self, id: &Value) -> Value {
        self.ask(&format!("GET /changes/{id}"), &self.owner, json!({}))
            .await
            .1
    }

    /// As soon as nobody works on it any more.
    async fn end(&self, id: &Value) -> Value {
        let since = Instant::now();
        loop {
            let change = self.change(id).await;
            if !matches!(change["state"].as_str(), Some("queued" | "running")) {
                return change;
            }
            assert!(since.elapsed() < Duration::from_secs(60), "{change}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn landed(&self, secret: &str, folder: &Path, title: &str) -> Value {
        let (status, sent) = self.send(secret, folder, title).await;
        assert_eq!(status, 200, "{sent}");
        let end = self.end(&sent["id"]).await;
        assert_eq!(end["state"], "landed", "{end}");
        end
    }

    fn repo(&self) -> Repo {
        Repo::at(self.bare())
    }

    fn bare(&self) -> PathBuf {
        let name = format!("data/projects/{}.git", self.id);
        self.r.dir.path().join(name).canonicalize().unwrap()
    }

    fn file(&self, name: &str) -> String {
        git(&self.bare(), &["show", &format!("main:{name}")])
    }

    async fn rules(&self, rule: &str, script: &str) -> Value {
        let body = json!({ "rule": rule, "check": { "script": script, "minutes": 1 } });
        let (status, answer) = self.ask("POST /rules", &self.owner, body).await;
        assert_eq!(status, 200, "{answer}");
        answer
    }
}

/// A project with a file of nine lines that others can change.
async fn shared() -> Shared {
    assert_eq!(problem(), None);
    let r = start().await;
    let owner = r.sign_in().await;
    let (status, made) = r
        .ask("POST /api/projects", &owner, json!({ "name": "Site" }))
        .await;
    assert_eq!(status, 200, "{made}");
    let first = r.dir.path().join("first");
    std::fs::create_dir(&first).unwrap();
    git(&first, &["init", "-q"]);
    put(&first, "a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n9\n");
    let s = Shared {
        r,
        owner,
        id: made["id"].as_i64().unwrap(),
        first,
    };
    s.landed(&s.owner, &s.first, "Begin").await;
    s
}

#[tokio::test]
async fn another_person_reaches_the_shared_projects_and_nothing_else() {
    let s = shared().await;
    let (_, secret) = s.person("Ayşe", "member").await;
    let (status, state) = s.r.ask("GET /api/state", &secret, json!({})).await;
    assert_eq!((status, &state["person"]), (200, &json!("Ayşe")));
    assert_eq!(state["devices"], Value::Null);
    // Every other request there is, also those that come later.
    for what in [
        "GET /api/files",
        "GET /api/files/text?path=/etc/hostname",
        "POST /api/files/download",
        "POST /api/files/upload",
        "POST /api/files/delete",
        "GET /api/machine",
        "GET /api/agent",
        "POST /api/agent",
        "POST /api/agent/halt",
        "GET /api/actions",
        "POST /api/actions/1/allow",
        "GET /api/tasks",
        "POST /api/tasks",
        "GET /api/chats",
        "POST /api/chats",
        "GET /api/model",
        "POST /api/model",
        "POST /api/pair",
        "POST /api/network",
        "POST /api/backup",
        "POST /api/stop",
        "POST /api/boot",
        "DELETE /api/devices/1",
        "GET /api/update",
        "POST /api/update",
        "GET /api/packs",
        "POST /api/packs",
        "POST /api/packs/1/screens/0",
        "GET /api/notices",
        "GET /api/sources",
        "GET /api/events",
        "GET /api/jobs",
        "POST /api/language",
        "GET /api/people",
        "POST /api/people",
        "POST /api/projects",
        "GET /api/anything",
    ] {
        let (status, answer) = s.r.ask(what, &secret, json!({ "name": "x" })).await;
        assert_eq!(
            (status, &answer["error"]),
            (403, &json!("not_for_you")),
            "{what}"
        );
    }
    for what in ["POST /rules", "POST /seats", "DELETE "] {
        let (status, _) = s.ask(what, &secret, json!({ "name": "Site" })).await;
        assert_eq!(status, 403, "{what}");
    }
    // A project without a place for this person is not even there.
    let (_, other) =
        s.r.ask("POST /api/projects", &s.owner, json!({ "name": "Other" }))
            .await;
    let path = format!("GET /api/projects/{}", other["id"]);
    assert_eq!(s.r.ask(&path, &secret, json!({})).await.0, 404);
    let (_, list) = s.r.ask("GET /api/projects", &secret, json!({})).await;
    assert_eq!(list["projects"].as_array().unwrap().len(), 1);
    // A browser that this person signs in is this person, too.
    let (_, link) = s.r.ask("POST /api/link", &secret, json!({})).await;
    let body = json!({ "link": link["link"], "name": "Firefox" });
    let (_, browser) = s.r.ask("POST /api/sign-in", "", body).await;
    let browser = browser["secret"].as_str().unwrap();
    assert_eq!(s.r.ask("GET /api/files", browser, json!({})).await.0, 403);
}

#[tokio::test]
async fn an_invitation_works_once_and_ends_with_the_person() {
    let s = shared().await;
    let body = json!({ "name": "Ali", "project": s.id });
    let (_, made) = s.r.ask("POST /api/people", &s.owner, body.clone()).await;
    assert_eq!(s.r.ask("POST /api/people", &s.owner, body).await.0, 409);
    let code = made["code"].as_str().unwrap().to_string();
    let link = json!({ "link": code.rsplit('/').next().unwrap(), "name": "PC" });
    let (status, signed) = s.r.ask("POST /api/sign-in", "", link.clone()).await;
    assert_eq!(status, 200);
    assert_eq!(s.r.ask("POST /api/sign-in", "", link).await.0, 401);
    let secret = signed["secret"].as_str().unwrap().to_string();
    let copy = s.copy("ali");
    put(&copy, "b.txt", "b\n");
    let (_, sent) = s.send(&secret, &copy, "B").await;
    assert_eq!(s.end(&sent["id"]).await["state"], "waiting");
    let again = format!("POST /api/people/{}/code", made["id"]);
    let (_, unused) = s.r.ask(&again, &s.owner, json!({})).await;

    let path = format!("DELETE /api/people/{}", made["id"]);
    assert_eq!(s.r.ask(&path, &s.owner, json!({})).await.0, 200);
    assert_eq!(
        s.r.ask("GET /api/projects", &secret, json!({})).await.0,
        401
    );
    let code = unused["code"].as_str().unwrap();
    let link = json!({ "link": code.rsplit('/').next().unwrap(), "name": "PC" });
    assert_eq!(s.r.ask("POST /api/sign-in", "", link).await.0, 401);
    assert_eq!(s.change(&sent["id"]).await["state"], "withdrawn");
}

#[tokio::test]
async fn a_change_waits_for_somebody_else_than_its_sender() {
    let s = shared().await;
    let (_, ayse) = s.person("Ayşe", "member").await;
    let (_, ali) = s.person("Ali", "member").await;
    let (_, eye) = s.person("Eye", "viewer").await;
    let copy = s.copy("ayse");
    put(&copy, "a.txt", "one\n2\n3\n4\n5\n6\n7\n8\n9\n");
    let (_, sent) = s.send(&ayse, &copy, "First line").await;
    let id = sent["id"].clone();
    let waiting = s.end(&id).await;
    assert_eq!(waiting["state"], "waiting", "{waiting}");
    assert_eq!(waiting["checked"], false);
    assert_eq!(waiting["files"][0]["path"], "a.txt");
    assert!(waiting["diff"].as_str().unwrap().contains("+one"));
    assert!(s.file("a.txt").starts_with('1'));

    let answer = format!("POST /changes/{id}/answer");
    let yes = json!({ "accept": true });
    // The owner looks, unless the project says otherwise.
    for secret in [&ayse, &ali, &eye] {
        assert_eq!(s.ask(&answer, secret, yes.clone()).await.0, 403);
    }
    s.rules("other", "").await;
    s.end(&id).await;
    for secret in [&ayse, &eye] {
        assert_eq!(s.ask(&answer, secret, yes.clone()).await.0, 403);
    }
    assert_eq!(s.ask(&answer, &ali, yes.clone()).await.0, 200);
    let landed = s.end(&id).await;
    assert_eq!(landed["state"], "landed");
    assert_eq!(landed["acceptedBy"], "Ali");
    assert!(s.file("a.txt").starts_with("one"));
    let who = git(&s.bare(), &["log", "-1", "--format=%an|%s", "main"]);
    assert_eq!(who, "Ayşe|First line");
    assert_eq!(s.ask(&answer, &ali, yes.clone()).await.0, 409);

    // What the owner's computer sent, another device of the owner accepts.
    git(&copy, &["pull", "-q", s.bare().to_str().unwrap(), "main"]);
    put(&copy, "c.txt", "c\n");
    s.rules("owner", "").await;
    let (_, sent) = s.send(&s.owner, &copy, "C").await;
    assert_eq!(s.end(&sent["id"]).await["mayAccept"], false);
    let answer = format!("POST /changes/{}/answer", sent["id"]);
    assert_eq!(s.ask(&answer, &s.owner, yes.clone()).await.0, 403);
    let page = s.r.sign_in().await;
    assert_eq!(s.ask(&answer, &page, yes).await.0, 200);
    assert_eq!(s.end(&sent["id"]).await["state"], "landed");
}

#[tokio::test]
async fn ten_changes_at_once_all_arrive_and_one_that_collides_changes_nothing() {
    let s = shared().await;
    let (_, secret) = s.person("Ali", "member").await;
    s.rules("check", "test -f a.txt").await;
    let copies: Vec<PathBuf> = (0..10).map(|n| s.copy(&format!("c{n}"))).collect();
    let mut sent = Vec::new();
    for (n, copy) in copies.iter().enumerate() {
        put(copy, &format!("file{n}.txt"), "x\n");
        sent.push(s.send(&secret, copy, &format!("File {n}")).await.1["id"].clone());
    }
    for id in &sent {
        assert_eq!(s.end(id).await["state"], "landed");
    }
    for n in 0..10 {
        assert_eq!(s.file(&format!("file{n}.txt")), "x");
    }

    let (one, two) = (s.copy("one"), s.copy("two"));
    put(&one, "a.txt", "ONE\n2\n3\n4\n5\n6\n7\n8\n9\n");
    put(&two, "a.txt", "TWO\n2\n3\n4\n5\n6\n7\n8\n9\n");
    s.landed(&secret, &one, "One").await;
    let before = s.repo().tip();
    let (_, sent) = s.send(&secret, &two, "Two").await;
    let end = s.end(&sent["id"]).await;
    assert_eq!(end["state"], "conflict");
    assert_eq!(end["files"][0]["path"], "a.txt");
    assert_eq!(s.repo().tip(), before);
    // The same thing again brings nothing.
    let (status, again) = s.send(&secret, &one, "One again").await;
    assert_eq!((status, &again["error"]), (409, &json!("nothing_new")));
}

#[tokio::test]
async fn what_is_checked_is_the_joined_result() {
    let s = shared().await;
    let (_, secret) = s.person("Ali", "member").await;
    // Each side alone is good; together there are too many.
    s.rules(
        "check",
        "test $(ls | wc -l) -le 2 || { echo too many files; exit 3; }",
    )
    .await;
    let (one, two) = (s.copy("one"), s.copy("two"));
    put(&one, "one.txt", "1\n");
    put(&two, "two.txt", "2\n");
    assert_eq!(s.landed(&secret, &one, "One").await["checked"], true);
    let (_, sent) = s.send(&secret, &two, "Two").await;
    let end = s.end(&sent["id"]).await;
    assert_eq!(
        (&end["state"], &end["why"]),
        (&json!("failed"), &json!("check_failed"))
    );
    assert!(end["output"].as_str().unwrap().contains("too many files"));
    assert!(!git(&s.bare(), &["ls-tree", "--name-only", "main"]).contains("two.txt"));
}

#[tokio::test]
async fn a_check_reaches_nothing_of_the_owner() {
    let s = shared().await;
    let (_, secret) = s.person("Ali", "member").await;
    let secret_file = s.r.dir.path().join("private.txt");
    std::fs::write(&secret_file, "mine").unwrap();
    let mut other = Command::new("sleep").arg("300").spawn().unwrap();
    let real_home = std::env::var("HOME").unwrap();
    let data = s.r.dir.path().join("data").canonicalize().unwrap();
    let script = format!(
        "cat {0} && echo OPEN-FILE; echo x > {0}; \
         ls -A {real_home} | grep -v '^$' && echo OPEN-HOME; \
         cat {1}/server.db {1}/terminal-key && echo OPEN-DATA; \
         kill -9 {2} && echo OPEN-KILL; \
         (exec 3<>/dev/tcp/127.0.0.1/{3}) && echo OPEN-NET; \
         systemctl --user list-units && echo OPEN-BUS; \
         sleep 100 & kill $! && echo own; touch $HOME/kept; echo x > new && echo end",
        secret_file.display(),
        data.display(),
        other.id(),
        s.r.port
    );
    s.rules("check", &script).await;
    let copy = s.copy("ali");
    put(&copy, "b.txt", "b\n");
    let (_, sent) = s.send(&secret, &copy, "B").await;
    let end = s.end(&sent["id"]).await;
    let output = end["output"].as_str().unwrap();
    assert!(!output.contains("OPEN"), "{output}");
    assert!(output.ends_with("\nend"), "{end}");
    assert_eq!(std::fs::read_to_string(&secret_file).unwrap(), "mine");
    assert_eq!(other.try_wait().unwrap(), None);
    other.kill().unwrap();
    other.wait().unwrap();
    // The home of checks stays for the next one, the laid-out files do not.
    let left: Vec<String> = std::fs::read_dir(data.join("checks"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(left, [format!("home-{}", s.id)]);
}

#[tokio::test]
async fn a_landed_change_can_be_undone_and_what_came_later_stays() {
    let s = shared().await;
    let (_, secret) = s.person("Ali", "member").await;
    s.rules("check", "true").await;
    let one = s.copy("one");
    put(&one, "a.txt", "ONE\n2\n3\n4\n5\n6\n7\n8\n9\n");
    let landed = s.landed(&secret, &one, "One").await;
    let two = s.copy("two");
    put(&two, "a.txt", "1\n2\n3\n4\n5\n6\n7\n8\nNINE\n");
    s.landed(&secret, &two, "Two").await;
    let undo = format!("POST /changes/{}/undo", landed["id"]);
    let (status, undone) = s.ask(&undo, &secret, json!({})).await;
    assert_eq!(status, 200, "{undone}");
    assert_eq!(s.end(&undone["id"]).await["state"], "landed");
    assert_eq!(s.file("a.txt"), "1\n2\n3\n4\n5\n6\n7\n8\nNINE");
    assert_eq!(s.ask(&undo, &secret, json!({})).await.0, 409);
    // Not the beginning.
    let first = format!("POST /changes/{}/undo", 1);
    assert_eq!(s.ask(&first, &s.owner, json!({})).await.0, 409);
}

#[tokio::test]
async fn nonsense_and_cut_off_history_are_not_taken() {
    let s = shared().await;
    let (_, secret) = s.person("Ali", "member").await;
    let dir = s.r.dir.path();
    let file = dir.join("bad.bundle");
    let copy = s.copy("ali");
    let base = git(&copy, &["rev-parse", "HEAD"]);
    put(&copy, "b.txt", "b\n");
    let path = file.to_str().unwrap();
    git(&copy, &["bundle", "create", "-q", path, "HEAD"]);
    let good = std::fs::read(&file).unwrap();
    let packs = || {
        std::fs::read_dir(s.bare().join("objects/pack"))
            .unwrap()
            .count()
    };
    let before = packs();
    let mut broken = good.clone();
    let middle = broken.len() / 2;
    broken[middle] ^= 0xff;
    for (data, code) in [
        (b"hello".to_vec(), "not_a_change"),
        (broken, "not_a_change"),
        (good[..good.len() - 30].to_vec(), "not_a_change"),
    ] {
        std::fs::write(&file, data).unwrap();
        let (status, answer) = s.send_file(&secret, &file, "Bad").await;
        assert_eq!((status, &answer["error"]), (400, &json!(code)));
    }
    // Builds on a commit that only this copy has.
    let hidden = git(&copy, &["rev-parse", "HEAD"]);
    put(&copy, "c.txt", "c\n");
    let without = format!("^{hidden}");
    git(&copy, &["bundle", "create", "-q", path, "HEAD", &without]);
    let (_, answer) = s.send_file(&secret, &file, "Cut").await;
    assert_eq!(answer["error"], "incomplete");
    assert_eq!(packs(), before);
    assert_eq!(s.repo().tip().unwrap(), base);
}

#[tokio::test]
async fn an_interrupted_change_arrives_once() {
    let s = shared().await;
    let (_, secret) = s.person("Ali", "member").await;
    s.rules("check", "sleep 30").await;
    let copy = s.copy("ali");
    put(&copy, "b.txt", "b\n");
    let (_, sent) = s.send(&secret, &copy, "B").await;
    while s.change(&sent["id"]).await["state"] != "running" {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let app = s.r.app.clone();
    let began = Instant::now();
    tokio::task::spawn_blocking(move || app.landing.end())
        .await
        .unwrap();
    assert!(began.elapsed() < Duration::from_secs(15));
    let stopped = s.change(&sent["id"]).await;
    assert_eq!(stopped["state"], "queued", "{stopped}");
    // The next start, with a check that does not take so long.
    s.rules("check", "true").await;
    let acts = s.r.app.chats.acts.clone();
    let dir = s.r.dir.path().join("data");
    let next = cortex_server::landing::Landing::new(s.r.app.store.clone(), acts, &dir);
    tokio::task::spawn_blocking(move || {
        next.recover().unwrap();
        next.work().unwrap();
        next.recover().unwrap();
        next.work().unwrap();
    })
    .await
    .unwrap();
    assert_eq!(s.change(&sent["id"]).await["state"], "landed");
    let log = git(&s.bare(), &["log", "--format=%s", "main"]);
    assert_eq!(log.lines().filter(|l| *l == "B").count(), 1);
}

#[tokio::test]
async fn work_is_taken_by_one_and_overlaps_are_told() {
    let s = shared().await;
    let (_, ayse) = s.person("Ayşe", "member").await;
    let (_, ali) = s.person("Ali", "member").await;
    let body = json!({ "title": "Login", "doneWhen": "It works", "paths": ["src/login"] });
    let (_, one) = s.ask("POST /works", &ayse, body).await;
    let body = json!({ "title": "Colours", "paths": ["./src/"] });
    let (_, two) = s.ask("POST /works", &ayse, body).await;
    let take = |id: &Value| format!("POST /works/{id}");
    let doing = json!({ "state": "doing" });
    let (_, taken) = s.ask(&take(&one["id"]), &ayse, doing.clone()).await;
    assert_eq!(taken["overlaps"], json!([]));
    let (status, _) = s.ask(&take(&one["id"]), &ali, doing.clone()).await;
    assert_eq!(status, 409);
    let (status, taken) = s.ask(&take(&two["id"]), &ali, doing).await;
    assert_eq!(status, 200);
    assert_eq!(taken["overlaps"][0]["who"], "Ayşe");

    // A decision holds only when somebody else accepted it.
    let body = json!({ "title": "Tabs", "text": "Because" });
    let (_, made) = s.ask("POST /decisions", &ali, body).await;
    let decide = format!("POST /decisions/{}", made["id"]);
    let yes = json!({ "state": "accepted" });
    assert_eq!(s.ask(&decide, &ali, yes.clone()).await.0, 403);
    assert_eq!(s.ask(&decide, &s.owner, yes).await.0, 200);
    let said = json!({ "about": "work:1", "text": "hello" });
    assert_eq!(s.ask("POST /talk", &ali, said).await.0, 200);
    let (_, whole) = s.ask("GET ", &ayse, json!({})).await;
    assert_eq!(whole["decisions"][0]["state"], "accepted");
    assert_eq!(whole["talk"][0]["who"], "Ali");
    assert_eq!(whole["works"][0]["who"], "Ayşe");
}

struct Port(u16, String);

impl cortex_link::shared::Reach for Port {
    fn client(&self, _: &str) -> cortex_core::Result<cortex_link::client::Client> {
        Ok(cortex_link::client::Client::here(self.0, self.1.clone()))
    }
}

/// The whole way with the program of a computer: share, get, send, update.
#[tokio::test(flavor = "multi_thread")]
async fn two_computers_work_on_one_project() {
    use cortex_link::shared::{Copy, Reach, Send, get, share, step, tell_state};
    let s = shared().await;
    let (_, ayse) = s.person("Ayşe", "member").await;
    let id = s.id;
    s.ask("POST /rules", &s.owner, json!({ "rule": "other" }))
        .await;
    let dir = s.r.dir.path().to_path_buf();
    let (port, owner) = (s.r.port, s.owner.clone());
    let sent = |title: &str| Send {
        title: title.into(),
        ..Send::default()
    };
    tokio::task::spawn_blocking(move || {
        let (hers, his) = (Port(port, ayse), Port(port, owner));
        let list = |c: &Port| c.client("").unwrap();
        let name = list(&his).ask("GET", "/api/projects", &json!({})).unwrap();
        let name = name["projects"][0]["name"].as_str().unwrap().to_string();

        // A folder with something in it is left alone.
        let full = dir.join("full");
        std::fs::create_dir(&full).unwrap();
        std::fs::write(full.join("mine"), "x").unwrap();
        assert!(get(list(&hers), "", &name, &full).is_err());
        assert_eq!(std::fs::read_dir(&full).unwrap().count(), 1);
        assert!(get(list(&hers), "", "other", &dir.join("none")).is_err());
        assert!(!dir.join("none").exists());

        let a = get(list(&hers), "", &name, &dir.join("a")).unwrap();
        let b = get(list(&his), "", &name, &dir.join("b")).unwrap();
        let (ca, cb) = (
            Copy::find(&a, &hers).unwrap(),
            Copy::find(&b, &his).unwrap(),
        );
        assert!(ca.update().unwrap().contains("up to date"));
        assert!(ca.send(&sent("nothing")).is_err());

        // What is not committed is named, not sent.
        std::fs::write(a.join("new.txt"), "one\n").unwrap();
        let told = ca.send(&sent("New file")).unwrap_err().to_string();
        assert!(told.contains("new.txt"), "{told}");
        put(&a, "new.txt", "one\n");
        let told = ca.send(&sent("New file")).unwrap();
        assert!(told.contains("waits until somebody else"), "{told}");
        let number = told.split([' ', ':']).nth(1).unwrap().to_string();
        let answer = json!({ "accept": true });
        cb.ask("POST", &format!("/changes/{number}/answer"), &answer)
            .unwrap();
        let change = cb.follow(number.parse().unwrap(), None).unwrap();
        assert_eq!(change["state"], "landed", "{change}");
        let told = cb.update().unwrap();
        assert!(told.contains("Ayşe: New file"), "{told}");
        assert_eq!(std::fs::read_to_string(b.join("new.txt")).unwrap(), "one\n");

        // Both change one line: the second is told what to do, and can do it.
        ca.update().unwrap();
        put(&a, "new.txt", "hers\n");
        put(&b, "new.txt", "his\n");
        let told = ca.send(&sent("Hers")).unwrap();
        let number = told.split([' ', ':']).nth(1).unwrap().to_string();
        cb.ask("POST", &format!("/changes/{number}/answer"), &answer)
            .unwrap();
        cb.follow(number.parse().unwrap(), None).unwrap();
        let told = cb.send(&sent("His")).unwrap();
        assert!(
            told.contains("project update") && told.contains("new.txt"),
            "{told}"
        );
        let told = cb.update().unwrap();
        assert!(told.contains("Both versions"), "{told}");
        assert!(cb.send(&sent("His")).is_err());
        put(&b, "new.txt", "both\n");
        let told = cb.send(&sent("His")).unwrap();
        assert!(told.contains("waits"), "{told}");

        // A key stays here, even if a later commit removes it from the file.
        let key = format!("sk-ant-api03-{}", "a1B2".repeat(24));
        ca.update().unwrap();
        put(&a, "conf/x.env", &format!("a\nKEY={key}\n"));
        let told = ca.send(&sent("Settings")).unwrap_err().to_string();
        assert!(
            told.contains("conf/x.env:2") && !told.contains(&key),
            "{told}"
        );
        put(&a, "conf/x.env", "a\n");
        assert!(ca.send(&sent("Settings")).is_err());

        let made = step(
            &ca,
            "add",
            None,
            "Write the page",
            &json!({ "paths": ["web"] }),
        )
        .unwrap();
        let work = made.split([' ', ':']).nth(1).unwrap().parse().ok();
        step(&ca, "take", work, "", &json!({})).unwrap();
        assert!(step(&cb, "take", work, "", &json!({})).is_err());
        step(&cb, "propose", None, "Use tabs\nLess to type", &json!({})).unwrap();
        step(&ca, "say", None, "hello\nthere", &json!({})).unwrap();
        let state = tell_state(&ca.state().unwrap());
        for part in [
            "Write the page (Ayşe) [web]",
            "1 proposed",
            "Ayşe: hello there",
        ] {
            assert!(state.contains(part), "{part}: {state}");
        }
        assert!(
            ca.ask("POST", "/rules", &json!({ "rule": "check" }))
                .is_err()
        );

        // A failed beginning leaves nothing, a good one is a project.
        let own = dir.join("own");
        std::fs::create_dir(&own).unwrap();
        git(&own, &["init", "-q"]);
        put(&own, "k", &key);
        assert!(share(list(&his), "", &own, "Own", &Send::default()).is_err());
        let own2 = dir.join("own2");
        std::fs::create_dir(&own2).unwrap();
        git(&own2, &["init", "-q"]);
        put(&own2, "k", "v");
        let told = share(list(&his), "", &own2, "Own", &Send::default()).unwrap();
        assert!(told.contains("is in the project"), "{told}");
        assert!(share(list(&his), "", &own2, "Again", &Send::default()).is_err());
        assert!(id > 0);
    })
    .await
    .unwrap();
}

/// The agent of the server takes part like a person, but accepts nothing, and
/// what somebody wrote into its copy runs nowhere.
#[tokio::test(flavor = "multi_thread")]
async fn the_agent_of_the_server_sends_changes_from_its_own_copy() {
    let s = shared().await;
    let (_, ayse) = s.person("Ayşe", "member").await;
    let project = s.r.app.store.project(s.id).unwrap().unwrap().name;
    let landing = s.r.app.landing.clone();
    let step = move |what: &str, text: &str, id: Option<i64>| {
        let input = json!({ "name": project, "do": what, "text": text, "id": id });
        let landing = landing.clone();
        async move {
            let done = tokio::task::spawn_blocking(move || landing.at_bench(1, &input));
            done.await.unwrap().map_err(|e| format!("{e:#}"))
        }
    };
    let told = step("update", "", None).await.unwrap();
    let copy = PathBuf::from(told.split(": ").nth(1).unwrap().trim());
    assert!(
        copy.starts_with(
            s.r.dir
                .path()
                .canonicalize()
                .unwrap()
                .join("Cortex/projects")
        )
    );
    assert!(step("send", "Nothing", None).await.is_err());

    // Settings of the copy name a program; it can reach only the copy.
    let seen = s.r.dir.path().join("seen");
    let hook = copy.join(".git/hooks/pre-commit");
    let script = format!("#!/bin/sh\ntouch hook-ran\necho x > '{}'\n", seen.display());
    std::fs::write(&hook, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let made = step("add", "Agent's page", None).await.unwrap();
    let work: i64 = made.split([' ', ':']).nth(1).unwrap().parse().unwrap();
    assert!(
        step("take", "", Some(work))
            .await
            .unwrap()
            .contains("yours")
    );
    let (status, _) = s
        .ask(
            &format!("POST /works/{work}"),
            &ayse,
            json!({ "state": "doing" }),
        )
        .await;
    assert_eq!(status, 409);
    std::fs::write(copy.join("page.txt"), "one\n").unwrap();
    let told = step("send", "A page", Some(work)).await.unwrap();
    assert!(told.contains("waits until somebody"), "{told}");
    assert!(copy.join("hook-ran").exists() && !seen.exists());
    let id: i64 = told.split([' ', ':']).nth(1).unwrap().parse().unwrap();
    let shown = s.change(&json!(id)).await;
    assert_eq!(shown["who"], "Server agent");
    assert_eq!(shown["mayAccept"], true);
    s.ask(
        &format!("POST /changes/{id}/answer"),
        &s.owner,
        json!({ "accept": true }),
    )
    .await;
    assert_eq!(s.end(&json!(id)).await["state"], "landed");
    let state = step("state", "", None).await.unwrap();
    assert!(state.contains("A page (Server agent)"), "{state}");

    // Somebody else changes the same line meanwhile.
    let theirs = s.copy("theirs");
    let bare = s.bare();
    git(&theirs, &["pull", "-q", bare.to_str().unwrap(), "main"]);
    put(&theirs, "page.txt", "theirs\n");
    let (_, sent) = s.send(&ayse, &theirs, "Theirs").await;
    s.end(&sent["id"]).await;
    let answer = format!("POST /changes/{}/answer", sent["id"]);
    s.ask(&answer, &s.owner, json!({ "accept": true })).await;
    assert_eq!(s.end(&sent["id"]).await["state"], "landed");
    std::fs::write(copy.join("page.txt"), "agent\n").unwrap();
    let told = step("send", "Again", None).await.unwrap();
    assert!(told.contains("page.txt"), "{told}");
    let told = step("update", "", None).await.unwrap();
    assert!(
        told.contains("two versions") && told.contains("page.txt"),
        "{told}"
    );
    let told = step("send", "Again", None).await.unwrap_err();
    assert!(told.contains("two versions"), "{told}");
    std::fs::write(copy.join("page.txt"), "both\n").unwrap();
    let told = step("send", "Again", None).await.unwrap();
    assert!(told.contains("waits"), "{told}");

    let key = format!("sk-ant-api03-{}", "a1B2".repeat(24));
    std::fs::write(copy.join("k"), &key).unwrap();
    let told = step("send", "Key", None).await.unwrap_err();
    assert!(told.contains("k:1") && !told.contains(&key), "{told}");

    // Nobody else can use the name of the agent.
    let body = json!({ "name": "server AGENT", "project": s.id, "role": "member" });
    assert_eq!(s.r.ask("POST /api/people", &s.owner, body).await.0, 400);

    // A link in the place of the copy leads nowhere.
    std::fs::remove_dir_all(&copy).unwrap();
    std::os::unix::fs::symlink(s.r.dir.path().join("data"), &copy).unwrap();
    assert!(
        step("update", "", None)
            .await
            .unwrap_err()
            .contains("not a folder")
    );
}
