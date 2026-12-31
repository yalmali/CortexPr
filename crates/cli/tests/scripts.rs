#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn write_exec(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn python3() -> Option<PathBuf> {
    let out = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let exe = String::from_utf8(out.stdout).ok()?;
    Some(PathBuf::from(exe.trim()))
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

#[test]
fn security_check_rejects_duplicate_permissions_and_accepts_commented_commands() {
    let Some(python) = python3() else {
        return;
    };
    let bash = if Path::new("/bin/bash").exists() {
        PathBuf::from("/bin/bash")
    } else {
        find_in_path("bash").unwrap_or_else(|| PathBuf::from("bash"))
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    let bin = tmp.path().join("bin");
    let home = tmp.path().join("home");
    for dir in [
        root.join("scripts"),
        root.join("crates/gui/capabilities"),
        root.join("apps/desktop/src"),
        bin.clone(),
        home.clone(),
    ] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::copy(
        repo_root().join("scripts/security-check.sh"),
        root.join("scripts/security-check.sh"),
    )
    .unwrap();
    write_exec(&bin.join("rg"), "#!/bin/sh\nexit 1\n");
    std::os::unix::fs::symlink(&python, bin.join("python3")).unwrap();
    let dirname = find_in_path("dirname").expect("dirname in PATH");
    std::os::unix::fs::symlink(dirname, bin.join("dirname")).unwrap();
    fs::write(
        root.join("crates/gui/tauri.conf.json"),
        r#"{"app":{"security":{"csp":"default-src 'self'; script-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'"}}}"#,
    )
    .unwrap();
    fs::write(root.join("crates/gui/commands.txt"), "# review queue\nx\n").unwrap();
    let cap = |perms: &str| format!(r#"{{"windows":["main"],"permissions":[{}]}}"#, perms);
    let cap_path = root.join("crates/gui/capabilities/default.json");
    fs::write(&cap_path, cap(r#""core:default","allow-x","allow-x""#)).unwrap();
    let run = || {
        Command::new(&bash)
            .arg(root.join("scripts/security-check.sh"))
            .arg("quick")
            .current_dir(&root)
            .env("HOME", &home)
            .env("PATH", &bin)
            .output()
            .unwrap()
    };
    let dup = run();
    assert!(!dup.status.success(), "duplicate permissions must fail");
    let stderr = String::from_utf8_lossy(&dup.stderr);
    assert!(stderr.contains("duplicate permissions"), "{stderr}");

    fs::write(&cap_path, cap(r#""core:default","allow-x""#)).unwrap();
    let ok = run();
    assert!(
        ok.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&ok.stdout),
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(String::from_utf8_lossy(&ok.stdout).contains("security gate: PASS"));
}

#[test]
fn perf_self_test_requires_a_real_perf4_measurement() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    let home = tmp.path().join("home");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&home).unwrap();
    write_exec(
        &bin.join("sqlite3"),
        r#"#!/bin/sh
query="$2"
case "$query" in
  *pragma_compile_options*) exit 0 ;;
  *"FROM dbstat"*) exit 1 ;;
  *"FROM code_files"*) echo 20 ;;
  *"FROM code_symbols"*) echo 20 ;;
  *"FROM code_edges"*) echo 0 ;;
  *) echo 0 ;;
esac
"#,
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let script = repo_root().join("scripts/perf.sh");
    let out = Command::new("bash")
        .arg(&script)
        .args(["--self-test", "--binary", env!("CARGO_BIN_EXE_cortex")])
        .env("HOME", &home)
        .env("TMPDIR", tmp.path())
        .env("PATH", path)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "self-test with no PERF-4 measurement must fail\nstdout={stdout}\nstderr={stderr}"
    );
    assert!(stdout.contains("code_fts=NA"), "{stdout}");
    assert!(stderr.contains("self-test FAILED"), "{stderr}");
    assert!(stderr.contains("perf4=0/1"), "{stderr}");
}
