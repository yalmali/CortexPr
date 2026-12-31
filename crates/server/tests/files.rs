//! The file manager over a real connection, in temporary folders only.

mod common;

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

use common::{Running, start};
use cortex_link::client::Client;
use cortex_server::files::encode;
use serde_json::{Value, json};

struct Owner {
    server: Running,
    secret: String,
    folder: PathBuf,
}

async fn owner() -> Owner {
    let server = start().await;
    let secret = server.sign_in().await;
    let folder = server.dir.path().join("files");
    std::fs::create_dir(&folder).unwrap();
    Owner {
        server,
        secret,
        folder,
    }
}

impl Owner {
    async fn ask(&self, what: &str, body: Value) -> (u16, Value) {
        self.server.ask(what, &self.secret, body).await
    }

    async fn list(&self, folder: &Path) -> (u16, Value) {
        let what = format!("GET /api/files?path={}", encode(folder));
        self.ask(&what, json!({})).await
    }

    async fn ticket(&self, path: &Path) -> (u16, Value) {
        let body = json!({ "path": encode(path) });
        self.ask("POST /api/files/download", body).await
    }

    /// Head and content of a download with these additional lines.
    async fn fetch(&self, ticket: &Value, lines: &str) -> (String, Vec<u8>) {
        let request = format!(
            "GET /download/{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{lines}\r\n",
            ticket["ticket"].as_str().unwrap(),
            self.server.port
        );
        let answer = self.server.bytes(request.as_bytes()).await;
        let at = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(answer[..at].to_vec()).unwrap();
        (head, answer[at + 4..].to_vec())
    }

    async fn piece(&self, id: &str, from: usize, data: &[u8]) -> (u16, Value) {
        let mut request = format!(
            "PUT /api/files/upload/{id}?from={from} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
             Authorization: Bearer {}\r\nContent-Length: {}\r\n\r\n",
            self.server.port,
            self.secret,
            data.len()
        )
        .into_bytes();
        request.extend_from_slice(data);
        let answer = String::from_utf8(self.server.bytes(&request).await).unwrap();
        let body = answer.split_once("\r\n\r\n").unwrap().1;
        let status = answer[9..12].parse().unwrap();
        (status, serde_json::from_str(body).unwrap())
    }

    async fn begin(&self, name: &str, size: usize, replace: bool) -> (u16, Value) {
        let body = json!({
            "folder": encode(&self.folder), "name": name, "size": size, "replace": replace,
        });
        self.ask("POST /api/files/upload", body).await
    }
}

fn names(list: &Value) -> Vec<&str> {
    let entries = list["entries"].as_array().unwrap();
    entries
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_is_shown_with_every_kind_of_name() {
    let o = owner().await;
    let odd = o.folder.join(OsStr::from_bytes(b"caf\xe9 %41.txt"));
    std::fs::write(&odd, "x").unwrap();
    std::fs::write(o.folder.join("İzmir.txt"), "12345").unwrap();
    std::fs::create_dir(o.folder.join("zzz")).unwrap();
    symlink("zzz", o.folder.join("to-zzz")).unwrap();
    let (status, list) = o.list(&o.folder).await;
    assert_eq!(status, 200);
    let shown = names(&list);
    assert_eq!(shown[0], "zzz", "folders first");
    assert_eq!((shown.len(), &list["total"]), (4, &json!(4)));
    let entries = list["entries"].as_array().unwrap();
    let link = entries.iter().find(|e| e["kind"] == "link").unwrap();
    assert_eq!(link["leadsToFolder"], true);

    // The name that is no text leads back to the same file.
    let entry = entries.iter().find(|e| e["size"] == 1).unwrap();
    assert_eq!(entry["path"], encode(&odd));
    let (_, ticket) = o.ticket(&odd).await;
    let (head, data) = o.fetch(&ticket, "").await;
    assert!(
        head.contains("filename*=UTF-8''caf%E9%20%2541.txt"),
        "{head}"
    );
    assert_eq!(data, b"x");

    // Turkish letters are found with and without their marks.
    std::fs::write(o.folder.join(".Günlük Şöyle"), "").unwrap();
    for (name, there) in [
        ("izmir", "İzmir.txt"),
        ("GUNLUK", ".Günlük Şöyle"),
        ("%C5%9Eoyle", ".Günlük Şöyle"),
    ] {
        let find = format!("GET /api/files/find?path={}&name={name}", encode(&o.folder));
        let (_, found) = o.ask(&find, json!({})).await;
        assert_eq!(names(&found), [there]);
    }
    let (_, list) = o.list(&o.folder).await;
    assert_eq!((&list["total"], &list["hidden"]), (&json!(4), &json!(1)));
    let all = format!("GET /api/files?path={}&dots=true", encode(&o.folder));
    let (_, list) = o.ask(&all, json!({})).await;
    assert_eq!((&list["total"], &list["hidden"]), (&json!(5), &json!(0)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_goes_on_where_it_stopped_but_not_into_another_version() {
    let o = owner().await;
    let file = o.folder.join("big.bin");
    let content: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&file, &content).unwrap();
    let (_, ticket) = o.ticket(&file).await;
    let (head, data) = o.fetch(&ticket, "").await;
    assert!(head.starts_with("HTTP/1.1 200") && data == content);
    let tag = head.lines().find_map(|l| l.strip_prefix("etag: ")).unwrap();
    let rest = format!("Range: bytes=150000-\r\nIf-Range: {tag}\r\n");
    let (head, data) = o.fetch(&ticket, &rest).await;
    assert!(head.starts_with("HTTP/1.1 206"), "{head}");
    assert!(head.contains("content-range: bytes 150000-199999/200000"));
    assert_eq!(data, content[150_000..]);
    let (head, _) = o.fetch(&ticket, "Range: bytes=200000-\r\n").await;
    assert!(head.starts_with("HTTP/1.1 416"), "{head}");

    std::fs::write(&file, "new").unwrap();
    let (head, data) = o.fetch(&ticket, &rest).await;
    assert!(head.starts_with("HTTP/1.1 200") && data == b"new", "{head}");

    // Who was signed out does not go on with old tickets either.
    let devices = o.server.app.store.devices().unwrap();
    assert!(o.server.app.store.remove_device(devices[0].id).unwrap());
    let (head, data) = o.fetch(&ticket, "").await;
    assert!(head.starts_with("HTTP/1.1 404") && !data.starts_with(b"new"));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_server_keeps_secret_cannot_be_fetched() {
    let o = owner().await;
    let home = o.server.dir.path();
    std::fs::create_dir_all(home.join("cortex")).unwrap();
    let key = home.join("cortex/model-keys.json");
    std::fs::write(&key, "not-a-real-key").unwrap();
    symlink(&key, o.folder.join("way-in")).unwrap();
    symlink(home.join("data"), o.folder.join("data")).unwrap();
    for path in [
        key.clone(),
        o.folder.join("way-in"),
        home.join("data/server.db"),
        o.folder.join("data/network-key"),
        PathBuf::from("/proc/self/environ"),
        PathBuf::from("/dev/zero"),
    ] {
        let (status, answer) = o.ticket(&path).await;
        assert_eq!((status, &answer["error"]), (403, &json!("not_allowed")));
        let text = format!("GET /api/files/text?path={}", encode(&path));
        assert_eq!(o.ask(&text, json!({})).await.0, 403, "{path:?}");
    }
    let (_, list) = o.list(&home.join("cortex")).await;
    assert!(names(&list).is_empty(), "{list}");
    assert_eq!(o.list(&home.join("data")).await.0, 403);
    // Under another name the secrets would not be recognised any more.
    for around in [home.to_path_buf(), home.join("cortex"), key.clone()] {
        let path = encode(&around);
        for (what, body) in [
            ("rename", json!({ "path": path, "name": "other" })),
            ("trash", json!({ "path": path })),
            ("delete", json!({ "path": path })),
        ] {
            let (status, _) = o.ask(&format!("POST /api/files/{what}"), body).await;
            assert_eq!(status, 403, "{what} {around:?}");
        }
    }
    assert!(key.exists());
    // In a folder that is sent whole they are missing, too.
    let (_, ticket) = o.ticket(&home.join("cortex")).await;
    let (_, data) = o.fetch(&ticket, "").await;
    assert!(!data.windows(14).any(|w| w == b"not-a-real-key"));
    for path in ["files/../data", "relative", "/a/../etc", ""] {
        let (status, _) = o
            .ask("POST /api/files/download", json!({ "path": path }))
            .await;
        assert_eq!(status, 403, "{path}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pipe_does_not_hold_up_the_server() {
    let o = owner().await;
    let pipe = o.folder.join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let answer = tokio::time::timeout(std::time::Duration::from_secs(5), o.ticket(&pipe));
    let (status, answer) = answer.await.expect("it waits for the pipe");
    assert_eq!((status, &answer["error"]), (400, &json!("wrong_kind")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_comes_as_a_zip_without_what_its_links_lead_to() {
    let o = owner().await;
    let folder = o.folder.join("Şirket");
    std::fs::create_dir_all(folder.join("boş")).unwrap();
    std::fs::write(folder.join("çay.txt"), "demli").unwrap();
    std::fs::write(o.folder.join("outside"), "stays here").unwrap();
    symlink(o.folder.join("outside"), folder.join("link")).unwrap();
    let (_, ticket) = o.ticket(&folder).await;
    let (head, data) = o.fetch(&ticket, "").await;
    assert!(head.contains("transfer-encoding: chunked"), "{head}");
    assert!(data.ends_with(b"0\r\n\r\n"), "no end");
    assert!(!data.windows(10).any(|w| w == b"stays here"));

    // Another program reads it.
    let file = o.folder.join("out.zip");
    let mut whole = Vec::new();
    let mut rest = &data[..];
    loop {
        let end = rest.windows(2).position(|w| w == b"\r\n").unwrap();
        let size = std::str::from_utf8(&rest[..end]).unwrap();
        let size = usize::from_str_radix(size, 16).unwrap();
        if size == 0 {
            break;
        }
        whole.extend_from_slice(&rest[end + 2..end + 2 + size]);
        rest = &rest[end + 4 + size..];
    }
    std::fs::write(&file, whole).unwrap();
    let script = "import sys, zipfile\nz = zipfile.ZipFile(sys.argv[1])\nassert z.testzip() is None\n\
                  print(sorted(z.namelist()))\nprint(z.read('Şirket/çay.txt').decode())";
    let mut python = std::process::Command::new("python3");
    let out = python
        .args(["-I", "-c", script])
        .arg(&file)
        .output()
        .unwrap();
    let out = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    let expected = "['NOT-INCLUDED.txt', 'Şirket/', 'Şirket/boş/', 'Şirket/çay.txt']\ndemli\n";
    assert_eq!(out, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_goes_on_after_a_break_and_shows_only_whole_files() {
    let o = owner().await;
    let content = vec![7u8; 300_000];
    let (status, up) = o.begin("film.mkv", content.len(), false).await;
    assert_eq!((status, &up["have"]), (200, &json!(0)));
    let id = up["id"].as_str().unwrap();
    let (_, up) = o.piece(id, 0, &content[..100_000]).await;
    assert_eq!(up["have"], 100_000);
    let target = o.folder.join("film.mkv");
    assert!(!target.exists(), "half a file");
    // Sent twice, or with a gap: nothing is added, and the answer says where.
    for from in [0, 200_000] {
        let (_, up) = o.piece(id, from, &content[..50_000]).await;
        assert_eq!((&up["have"], &up["done"]), (&json!(100_000), &json!(false)));
    }
    let (_, up) = o
        .ask(&format!("GET /api/files/upload/{id}"), json!({}))
        .await;
    assert_eq!(up["have"], 100_000);
    let (_, up) = o.piece(id, 100_000, &content[100_000..]).await;
    assert_eq!(up["done"], true);
    assert_eq!(std::fs::read(&target).unwrap(), content);
    let mode = std::fs::metadata(&o.folder).unwrap().mode() & 0o666;
    assert_eq!(std::fs::metadata(&target).unwrap().mode() & 0o777, mode);
    let left = std::fs::read_dir(&o.folder).unwrap().count();
    assert_eq!(left, 1, "nothing else stays");

    // Only on wish in place of another one.
    let (status, answer) = o.begin("film.mkv", 3, false).await;
    assert_eq!((status, &answer["error"]), (409, &json!("exists")));
    let (_, up) = o.begin("film.mkv", 3, true).await;
    o.piece(up["id"].as_str().unwrap(), 0, b"new").await;
    assert_eq!(std::fs::read(&target).unwrap(), b"new");

    let (_, up) = o.begin("empty", 0, false).await;
    assert_eq!(up["done"], true);
    for name in ["../up", "a/b", "..", "", "a\nb"] {
        assert_eq!(o.begin(name, 1, false).await.0, 403, "{name:?}");
    }
    let (status, answer) = o.begin("huge", 1 << 60, false).await;
    assert_eq!((status, &answer["error"]), (507, &json!("disk_full")));
    let (_, up) = o.begin("given up", 5, false).await;
    let end = format!("DELETE /api/files/upload/{}", up["id"].as_str().unwrap());
    assert_eq!(o.ask(&end, json!({})).await.0, 200);
    assert_eq!(std::fs::read_dir(&o.folder).unwrap().count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_somebody_took_meanwhile_is_not_overwritten() {
    let o = owner().await;
    let (_, up) = o.begin("note", 4, false).await;
    std::fs::write(o.folder.join("note"), "other").unwrap();
    let (status, answer) = o.piece(up["id"].as_str().unwrap(), 0, b"mine").await;
    assert_eq!((status, &answer["error"]), (409, &json!("exists")));
    assert_eq!(std::fs::read(o.folder.join("note")).unwrap(), b"other");
}

#[tokio::test(flavor = "multi_thread")]
async fn things_are_renamed_thrown_away_and_brought_back() {
    let o = owner().await;
    let folder = encode(&o.folder);
    let (_, made) = o
        .ask(
            "POST /api/files/folder",
            json!({ "folder": folder, "name": "yeni" }),
        )
        .await;
    assert_eq!(made["path"], format!("{folder}/yeni"));
    std::fs::write(o.folder.join("a b"), "one").unwrap();
    std::fs::write(o.folder.join("c"), "two").unwrap();
    let a = encode(&o.folder.join("a b"));
    let onto = json!({ "path": a, "name": "c" });
    assert_eq!(o.ask("POST /api/files/rename", onto).await.0, 409);
    let into = json!({ "path": a, "name": "d", "folder": made["path"] });
    let (_, moved) = o.ask("POST /api/files/rename", into).await;
    let new = o.folder.join("yeni/d");
    assert_eq!(moved["path"], encode(&new));
    let itself = json!({ "path": made["path"], "name": "x", "folder": made["path"] });
    assert_eq!(o.ask("POST /api/files/rename", itself).await.0, 403);

    let body = json!({ "path": made["path"] });
    assert_eq!(o.ask("POST /api/files/trash", body.clone()).await.0, 200);
    assert!(!o.folder.join("yeni").exists());
    std::fs::create_dir(o.folder.join("yeni")).unwrap();
    assert_eq!(
        o.ask("POST /api/files/trash", body).await.0,
        200,
        "same name"
    );
    let (_, trash) = o.ask("GET /api/files/trash", json!({})).await;
    // The trashes of other disks of this computer may hold more.
    let inside = encode(&o.server.dir.path().join("share/Trash/files"));
    let things = trash["things"].as_array().unwrap().iter();
    let mut ours: Vec<&Value> = things
        .filter(|t| t["path"].as_str().unwrap().starts_with(&inside))
        .collect();
    ours.sort_by_key(|t| t["path"].as_str().unwrap().len());
    assert_eq!(ours.len(), 2);
    assert_eq!(ours[0]["from"], o.folder.join("yeni").to_str().unwrap());
    assert!(ours[0]["deleted"].as_str().unwrap().starts_with("20"));
    let first = json!({ "path": ours[0]["path"] });
    assert_eq!(o.ask("POST /api/files/trash/restore", first).await.0, 200);
    assert_eq!(std::fs::read(&new).unwrap(), b"one");
    let second = json!({ "path": ours[1]["path"] });
    let (status, _) = o.ask("POST /api/files/trash/restore", second.clone()).await;
    assert_eq!(status, 409, "the place is taken again");
    assert_eq!(o.ask("POST /api/files/trash/delete", second).await.0, 200);
    let notes = o.server.dir.path().join("share/Trash/info");
    assert_eq!(std::fs::read_dir(notes).unwrap().count(), 0);
    // Only what lies in a trash can be deleted that way.
    let outside = json!({ "path": encode(&o.folder.join("c")) });
    let (status, _) = o.ask("POST /api/files/trash/delete", outside).await;
    assert_eq!(status, 404);
    assert!(o.folder.join("c").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_state_of_the_machine_is_plausible() {
    let o = owner().await;
    let (status, m) = o.ask("GET /api/machine", json!({})).await;
    assert_eq!(status, 200);
    let number = |name: &str| m[name].as_f64().unwrap();
    assert!(number("memoryUsed") > 0.0 && number("memoryUsed") < number("memory"));
    assert!((0.0..=100.0).contains(&number("busy")), "{m}");
    assert!(!m["processes"].as_array().unwrap().is_empty());
    for disk in m["disks"].as_array().unwrap() {
        assert!(disk["free"].as_u64() <= disk["size"].as_u64(), "{disk}");
    }
    let (_, ports) = o.ask("GET /api/machine/ports", json!({})).await;
    let own = json!(o.server.port);
    let ports = ports["ports"].as_array().unwrap();
    let own = ports.iter().find(|p| p["port"] == own).unwrap();
    assert_eq!(own["outside"], false);
    let wrong = "GET /api/machine/log?service=--vacuum-size%3D1";
    assert_eq!(o.ask(wrong, json!({})).await.0, 404);
}

/// Passes connections on to `port`, but cuts the first `cuts` of those that
/// carry much after about 200 KB.
fn bad_line(port: u16, cuts: usize) -> u16 {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let here = listener.local_addr().unwrap().port();
    let left = Arc::new(Mutex::new(cuts));
    let pass = move |mut from: TcpStream, mut to: TcpStream, left: Arc<Mutex<usize>>| {
        let (mut data, mut all) = (vec![0; 16 * 1024], 0);
        while let Ok(n) = from.read(&mut data) {
            all += n;
            let mut cuts = left.lock().unwrap();
            let cut = all > 200_000 && *cuts > 0;
            *cuts -= usize::from(cut);
            drop(cuts);
            if cut {
                let _ = (from.shutdown(Shutdown::Both), to.shutdown(Shutdown::Both));
            }
            if cut || n == 0 || to.write_all(&data[..n]).is_err() {
                break;
            }
        }
        let _ = to.shutdown(Shutdown::Write);
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let there = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let (a, b) = (stream.try_clone().unwrap(), there.try_clone().unwrap());
            let (one, two) = (left.clone(), left.clone());
            std::thread::spawn(move || pass(a, there, one));
            std::thread::spawn(move || pass(b, stream, two));
        }
    });
    here
}

#[tokio::test(flavor = "multi_thread")]
async fn the_commands_carry_files_over_a_bad_line() {
    let o = owner().await;
    let here = o.server.dir.path().join("here");
    std::fs::create_dir(&here).unwrap();
    let content: Vec<u8> = (0..2_000_000u32).map(|i| (i * 7 % 253) as u8).collect();
    std::fs::write(here.join("a b.bin"), &content).unwrap();
    let folder = o.folder.to_str().unwrap().to_string();
    let (port, secret) = (o.server.port, o.secret.clone());
    let work = move || {
        let client = |cuts| Client::here(bad_line(port, cuts), secret.clone());
        client(3)
            .send(&here.join("a b.bin"), &folder, false)
            .unwrap();
        std::fs::remove_file(here.join("a b.bin")).unwrap();
        let there = format!("{folder}/a b.bin");
        assert_eq!(std::fs::read(&there).unwrap(), content);
        let got = client(3).fetch(&there, &here).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), content);

        // What is there already stays, and nothing half is left behind.
        std::fs::write(&got, "mine").unwrap();
        assert!(client(0).fetch(&there, &here).is_err());
        assert_eq!(std::fs::read(&got).unwrap(), b"mine");
        // A folder cannot go on; half of it must not look like a whole one.
        assert!(client(1).fetch(&folder, &here).is_err());
        assert_eq!(std::fs::read_dir(&here).unwrap().count(), 1);
        assert!(
            client(0)
                .fetch(&folder, &here)
                .unwrap()
                .ends_with("files.zip")
        );
    };
    tokio::task::spawn_blocking(work).await.unwrap();
}

impl Owner {
    /// Copy or move, and wait for the end; gives the last state.
    async fn copy(&self, from: &Path, folder: &Path, name: &str, moves: bool) -> String {
        let body = json!({ "path": encode(from), "folder": encode(folder), "name": name,
            "move": moves });
        let (status, begun) = self.ask("POST /api/files/copy", body).await;
        if status != 200 {
            return begun["error"].as_str().unwrap().to_string();
        }
        loop {
            let (_, list) = self.ask("GET /api/files/copies", json!({})).await;
            let rows = list["copies"].as_array().unwrap();
            let row = rows.iter().find(|r| r["id"] == begun["id"]).unwrap();
            if row["state"] != "running" {
                return row["state"].as_str().unwrap().to_string();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_is_copied_whole_and_a_move_leaves_nothing_behind() {
    let o = owner().await;
    let from = o.folder.join("photos");
    std::fs::create_dir_all(from.join("may")).unwrap();
    std::fs::write(from.join("may/a.txt"), "x".repeat(3_000_000)).unwrap();
    symlink("may/a.txt", from.join("newest")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o640);
    std::fs::set_permissions(from.join("may/a.txt"), mode).unwrap();
    let to = o.folder.join("other");
    std::fs::create_dir(&to).unwrap();

    assert_eq!(o.copy(&from, &to, "photos", false).await, "done");
    let (old, new) = (from.join("may/a.txt"), to.join("photos/may/a.txt"));
    assert_eq!(std::fs::read(&old).unwrap(), std::fs::read(&new).unwrap());
    let about = |p: &Path| {
        let meta = std::fs::metadata(p).unwrap();
        (meta.mode(), meta.mtime())
    };
    assert_eq!(about(&old), about(&new));
    let link = std::fs::read_link(to.join("photos/newest")).unwrap();
    assert_eq!(link, Path::new("may/a.txt"));

    assert_eq!(o.copy(&from, &to, "photos", false).await, "exists");
    assert_eq!(
        o.copy(&from, &from.join("may"), "x", false).await,
        "not_allowed"
    );
    assert_eq!(o.copy(&from, &to, "moved", true).await, "done");
    assert!(!from.exists() && to.join("moved/may/a.txt").exists());
    // No half copy stays anywhere.
    let names = std::fs::read_dir(&to).unwrap().flatten();
    assert_eq!(names.count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_with_the_secrets_is_not_copied() {
    let o = owner().await;
    let all = o.server.dir.path();
    let to = tempfile::tempdir().unwrap();
    assert_eq!(o.copy(all, to.path(), "all", false).await, "not_allowed");
    assert_eq!(std::fs::read_dir(to.path()).unwrap().count(), 0);
    assert_eq!(o.copy(all, to.path(), "all", true).await, "not_allowed");
    assert!(all.join("data/server.db").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_goes_there_and_comes_back_with_all_below_it() {
    let o = owner().await;
    let (port, secret) = (o.server.port, o.secret.clone());
    let (far, near) = (o.folder.clone(), tempfile::tempdir().unwrap());
    let work = move || {
        let client = Client::here(port, secret);
        let made = near.path().join("Fotoğraflar 2026");
        std::fs::create_dir_all(made.join("yaz/ağustos")).unwrap();
        std::fs::create_dir(made.join("empty")).unwrap();
        std::fs::write(made.join("bir.txt"), "one").unwrap();
        std::fs::write(made.join(".gizli"), "dot").unwrap();
        std::fs::write(made.join("yaz/ağustos/iki 100%.txt"), "two").unwrap();
        std::fs::write(made.join("nothing"), "").unwrap();
        std::fs::write(near.path().join("secret"), "outside").unwrap();
        symlink(near.path().join("secret"), made.join("link")).unwrap();
        symlink(near.path(), made.join("round")).unwrap();

        let into = encode(&far);
        let mut last = 0;
        let mut seen = |n| {
            last = n;
            true
        };
        let (place, sum) = client.send_folder(&made, &into, false, &mut seen).unwrap();
        assert_eq!(last, cortex_link::folders::measure(&made));
        let there = far.join("Fotoğraflar 2026");
        assert_eq!(place, encode(&there));
        assert_eq!((sum.files, sum.bytes, sum.skipped), (4, 9, 2));
        assert!(sum.failed.is_empty() && sum.other.is_empty());
        assert!(there.join("empty").is_dir());
        assert!(!there.join("link").exists() && !there.join("round").exists());
        let two = there.join("yaz/ağustos/iki 100%.txt");
        assert_eq!(std::fs::read(&two).unwrap(), b"two");

        // Again: only what is missing, and a different one is left alone.
        std::fs::remove_file(&two).unwrap();
        std::fs::write(there.join("bir.txt"), "changed there").unwrap();
        let again = |replace| {
            let sent = client.send_folder(&made, &into, replace, &mut |_| true);
            sent.unwrap().1
        };
        let sum = again(false);
        assert_eq!((sum.files, sum.same), (1, 2));
        assert_eq!(sum.other, ["bir.txt"]);
        let one = || std::fs::read_to_string(there.join("bir.txt")).unwrap();
        assert_eq!(one(), "changed there");
        assert_eq!(again(true).files, 4);
        assert_eq!(one(), "one");

        // Back, where a link on the server is not followed either.
        symlink("/etc/hostname", there.join("away")).unwrap();
        std::fs::write(there.join(".cortex-upload-1"), "half").unwrap();
        let back = near.path().join("back");
        let fetch = || client.receive_folder(&place, &back, &mut |_| true).unwrap();
        let sum = fetch();
        assert_eq!((sum.files, sum.bytes, sum.skipped), (4, 9, 1));
        assert!(back.join("empty").is_dir() && !back.join(".cortex-upload-1").exists());
        let two = back.join("yaz/ağustos/iki 100%.txt");
        assert_eq!(std::fs::read(&two).unwrap(), b"two");
        std::fs::remove_file(&two).unwrap();
        std::fs::write(back.join("bir.txt"), "mine now").unwrap();
        let sum = fetch();
        assert_eq!((sum.files, sum.same), (1, 2));
        assert_eq!(sum.other, ["bir.txt"]);

        // A link in the place of a folder leads nowhere.
        std::fs::remove_dir_all(back.join("yaz")).unwrap();
        let outside = near.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        symlink(&outside, back.join("yaz")).unwrap();
        assert_eq!(fetch().failed.len(), 1);
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

        // The user can stop it.
        std::fs::remove_dir_all(&there).unwrap();
        let why = client.send_folder(&made, &into, false, &mut |_| false);
        assert!(cortex_link::folders::is_stopped(&why.unwrap_err()));
    };
    tokio::task::spawn_blocking(work).await.unwrap();
}
