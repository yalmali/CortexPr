use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Isolated {
    _dir: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    repo: PathBuf,
    cli: PathBuf,
}

fn isolated() -> Isolated {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let home = root.join("home");
    let data = root.join("data");
    let repo = root.join("repo");
    for p in [&home, &data, &repo] {
        fs::create_dir_all(p).unwrap();
    }
    Isolated {
        _dir: dir,
        home,
        data,
        repo,
        cli: PathBuf::from(env!("CARGO_BIN_EXE_cortex")),
    }
}

fn install(iso: &Isolated) -> String {
    let out = Command::new(&iso.cli)
        .args(["hook", "install", "--scope", "user", "--yes"])
        .current_dir(&iso.repo)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &iso.home)
        .env("XDG_CONFIG_HOME", iso.home.join(".config"))
        .env("XDG_DATA_HOME", iso.home.join(".local/share"))
        .env("CORTEX_HOME", &iso.data)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    fs::read_to_string(iso.home.join(".claude/settings.json")).unwrap()
}

#[test]
fn read_hook_is_installed_only_after_hooks_file_notes_is_on() {
    let iso = isolated();
    let plain = install(&iso);
    assert!(!plain.contains("Read|Edit"), "{plain}");

    let store = cortex_core::Store::open(&cortex_core::CorePaths::new(iso.data.clone())).unwrap();
    store.set_setting_str("hooks.file_notes", "true").unwrap();
    let with_read = install(&iso);
    assert!(
        with_read.contains("Bash|Read|Edit|MultiEdit|Write"),
        "{with_read}"
    );
}
