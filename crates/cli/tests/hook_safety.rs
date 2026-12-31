use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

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

fn run(iso: &Isolated, args: &[&str]) -> Output {
    Command::new(&iso.cli)
        .args(args)
        .current_dir(&iso.repo)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &iso.home)
        .env("XDG_CONFIG_HOME", iso.home.join(".config"))
        .env("XDG_DATA_HOME", iso.home.join(".local/share"))
        .env("CORTEX_HOME", &iso.data)
        .output()
        .expect("run cortex cli")
}

fn backup_path(stdout: &str) -> PathBuf {
    stdout
        .lines()
        .find_map(|line| line.strip_prefix("backup: "))
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("no backup line in stdout: {stdout}"))
}

#[cfg(unix)]
#[test]
fn hook_install_refuses_symlinked_settings_and_leaves_target_untouched() {
    let iso = isolated();
    let claude = iso.home.join(".claude");
    fs::create_dir_all(&claude).unwrap();
    let victim = iso.home.join("victim-settings.json");
    fs::write(&victim, "{\"model\":\"victim\"}\n").unwrap();
    let settings = claude.join("settings.json");
    std::os::unix::fs::symlink(&victim, &settings).unwrap();

    let out = run(&iso, &["hook", "install", "--scope", "user", "--yes"]);
    assert!(!out.status.success(), "symlink install must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("symlink"), "{stderr}");
    assert_eq!(
        fs::read_to_string(&victim).unwrap(),
        "{\"model\":\"victim\"}\n"
    );
    assert!(
        fs::symlink_metadata(&settings)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn hook_install_preview_yes_backup_and_uninstall_are_safe_and_idempotent() {
    let iso = isolated();
    let claude = iso.home.join(".claude");
    fs::create_dir_all(&claude).unwrap();
    let settings = claude.join("settings.json");
    let original = "{\n  \"model\": \"keep\",\n  \"hooks\": {\n    \"UserPromptSubmit\": [\n      { \"hooks\": [{ \"type\": \"command\", \"command\": \"my-own-hook\" }] }\n    ]\n  }\n}\n";
    fs::write(&settings, original).unwrap();

    // Preview writes nothing.
    let preview = run(&iso, &["hook", "install", "--scope", "user"]);
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    assert!(String::from_utf8_lossy(&preview.stdout).contains("dry run"));
    assert_eq!(fs::read_to_string(&settings).unwrap(), original);
    let backups = || -> Vec<PathBuf> {
        fs::read_dir(&claude)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("settings.json.bak-cortex-"))
            })
            .collect()
    };
    assert!(backups().is_empty());

    // Install with --yes creates one private backup and preserves user hooks.
    let install = run(&iso, &["hook", "install", "--scope", "user", "--yes"]);
    assert!(
        install.status.success(),
        "{}",
        String::from_utf8_lossy(&install.stderr)
    );
    let stdout = String::from_utf8_lossy(&install.stdout);
    let first_backup = backup_path(&stdout);
    assert_eq!(fs::read_to_string(&first_backup).unwrap(), original);
    let installed = fs::read_to_string(&settings).unwrap();
    assert!(installed.contains("cortex hook "));
    assert!(installed.contains("my-own-hook"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&first_backup).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&settings).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let lock = claude.join(".cortex-integrate.lock");
    assert!(!lock.exists(), "lock should be released after write");

    // Uninstall removes only Cortex groups and uses a unique second backup.
    let uninstall = run(&iso, &["hook", "uninstall", "--scope", "user", "--yes"]);
    assert!(
        uninstall.status.success(),
        "{}",
        String::from_utf8_lossy(&uninstall.stderr)
    );
    let stdout = String::from_utf8_lossy(&uninstall.stdout);
    let second_backup = backup_path(&stdout);
    assert_ne!(first_backup, second_backup, "backup names must be unique");
    assert_eq!(fs::read_to_string(&second_backup).unwrap(), installed);
    let after = fs::read_to_string(&settings).unwrap();
    assert!(!after.contains("cortex hook "));
    assert!(after.contains("my-own-hook"));
    assert!(!after.contains("SessionStart"));

    // Repeating uninstall is a no-op and creates no third backup.
    let again = run(&iso, &["hook", "uninstall", "--scope", "user", "--yes"]);
    assert!(again.status.success());
    assert!(String::from_utf8_lossy(&again.stdout).contains("nothing to change"));
    let count = backups().len();
    assert_eq!(count, 2, "no backup for no-op: {:?}", backups());
}

#[test]
fn hook_install_project_scope_uses_project_settings_only() {
    let iso = isolated();
    let claude = iso.repo.join(".claude");
    fs::create_dir_all(&claude).unwrap();
    let settings = claude.join("settings.local.json");
    let original = "{\n  \"model\": \"keep\",\n  \"hooks\": {\n    \"UserPromptSubmit\": [\n      { \"hooks\": [{ \"type\": \"command\", \"command\": \"my-own-hook\" }] }\n    ]\n  }\n}\n";
    fs::write(&settings, original).unwrap();

    let install = run(&iso, &["hook", "install", "--scope", "project", "--yes"]);
    assert!(
        install.status.success(),
        "{}",
        String::from_utf8_lossy(&install.stderr)
    );
    let stdout = String::from_utf8_lossy(&install.stdout);
    let backup = backup_path(&stdout);
    assert_eq!(
        backup.parent().unwrap().canonicalize().unwrap(),
        claude.canonicalize().unwrap()
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    let installed = fs::read_to_string(&settings).unwrap();
    assert!(installed.contains("cortex hook "));
    assert!(installed.contains("my-own-hook"));
    assert!(
        !iso.home.join(".claude").join("settings.json").exists(),
        "project scope must not write user settings"
    );

    let uninstall = run(&iso, &["hook", "uninstall", "--scope", "project", "--yes"]);
    assert!(
        uninstall.status.success(),
        "{}",
        String::from_utf8_lossy(&uninstall.stderr)
    );
    let after = fs::read_to_string(&settings).unwrap();
    assert!(!after.contains("cortex hook "));
    assert!(after.contains("my-own-hook"));
    assert!(!iso.home.join(".claude").join("settings.json").exists());
}

#[test]
fn hook_install_and_uninstall_refuse_malformed_settings_json() {
    let iso = isolated();
    let claude = iso.home.join(".claude");
    fs::create_dir_all(&claude).unwrap();
    let user_settings = claude.join("settings.json");
    let malformed = "{\"hooks\": {\"UserPromptSubmit\": [";
    fs::write(&user_settings, malformed).unwrap();

    for verb in ["install", "uninstall"] {
        let out = run(&iso, &["hook", verb, "--scope", "user", "--yes"]);
        assert!(!out.status.success(), "malformed {verb} must fail");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("not valid JSON"), "{stderr}");
        assert_eq!(fs::read_to_string(&user_settings).unwrap(), malformed);
        assert!(
            !fs::read_dir(&claude)
                .unwrap()
                .filter_map(|e| e.ok())
                .any(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("settings.json.bak-cortex-")
                }),
            "malformed settings must not create a backup"
        );
    }

    let project_claude = iso.repo.join(".claude");
    fs::create_dir_all(&project_claude).unwrap();
    let project_settings = project_claude.join("settings.local.json");
    fs::write(&project_settings, malformed).unwrap();
    let out = run(&iso, &["hook", "install", "--scope", "project", "--yes"]);
    assert!(!out.status.success(), "malformed project install must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not valid JSON"), "{stderr}");
    assert_eq!(fs::read_to_string(&project_settings).unwrap(), malformed);
    let backups: Vec<_> = fs::read_dir(&project_claude)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("settings.local.json.bak-cortex-")
        })
        .collect();
    assert!(backups.is_empty(), "malformed settings created backups");
}

#[cfg(unix)]
#[test]
fn a_linked_claude_folder_in_a_repository_is_not_written_through() {
    let iso = isolated();
    let elsewhere = iso.repo.parent().unwrap().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, iso.repo.join(".claude")).unwrap();
    let out = run(&iso, &["hook", "install", "--scope", "project", "--yes"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("symlinked path"), "{stderr}");
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}
