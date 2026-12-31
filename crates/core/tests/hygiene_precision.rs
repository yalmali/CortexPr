use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use cortex_core::config::CorePaths;
use cortex_core::hygiene::format_report_compact;
use cortex_core::store::Store;
use cortex_core::util::estimate_tokens;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    pid: String,
    ws: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let p = store.ensure_project_at(&ws).unwrap();
    Fixture {
        _dir: dir,
        store,
        pid: p.id,
        ws,
    }
}

fn corpus_secrets() -> Vec<(&'static str, String)> {
    vec![
        ("openai", "sk-proj-Ab3dEf6gHi9jKl2mNo5pQr8s".into()),
        ("stripe_live", "sk_live_51Habcdefghijklmnop".into()),
        ("stripe_test", "sk_test_51Habcdefghijklmnop".into()),
        ("stripe_rk", "rk_live_51Habcdefghijklmnop".into()),
        ("groq", "gsk_AbCdEfGhIjKlMnOpQrStUvWx".into()),
        ("xai", "xai-AbCdEfGhIjKlMnOpQrSt".into()),
        ("hf", "hf_AbCdEfGhIjKlMnOpQrStUvWx".into()),
        ("npm", "npm_AbCdEfGhIjKlMnOpQrStUvWx".into()),
        ("gitlab", "glpat-AbCdEfGhIjKlMnOpQrSt".into()),
        ("doppler", "dop_v1_AbCdEfGhIjKlMnOpQrStUvWx".into()),
        ("perplexity", "pplx-AbCdEfGhIjKlMnOpQrSt".into()),
        ("age", "AGE-SECRET-KEY-1ABCDEFGHIJKLMNOP".into()),
        ("ghp", "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890".into()),
        ("gho", "gho_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890".into()),
        ("github_pat", "github_pat_ABCDEFGHIJKLMNOPQRSTUVWX_1234567890".into()),
        ("aws_akia", "AKIA7Q2W8N4M6K9P3RTA".into()),
        ("aws_asia", "ASIA7Q2W8N4M6K9P3RTA".into()),
        ("slack", "xoxb-123456789012-AbCdEfGhIjKl".into()),
        ("google", "AIzaSyAbCdEfGhIjKlMnOpQrStUvWxYz123456".into()),
        ("jwt", "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c".into()),
        ("bearer", "Bearer AbCdEfGhIjKlMnOpQrStUvWx".into()),
        ("basic", "Authorization: Basic dXNlcjpwYXNzd29yZA==".into()),
        ("pem", "-----BEGIN PRIVATE KEY-----".into()),
        ("api_key_assign", "API_KEY=\"aB3dE6gH9jK2mN5pQ8sT\"".into()),
        ("client_secret_assign", "client_secret: \"Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2\"".into()),
        ("access_token_assign", "access_token = \"Q1w2E3r4T5y6U7i8O9p0A1s2\"".into()),
        ("env_password", "DB_PASSWORD=SuP3rS3cretP4ssw0rd!".into()),
        ("env_aws_secret", "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into()),
        ("url_password", "postgres://admin:Sup3rS3cretP@ss@db.example:5432/app".into()),
        ("account_key", "SharedAccessKey=abcd1234abcd1234abcd==".into()),
    ]
}

#[test]
fn thirty_public_corpus_secrets_have_full_recall() {
    let f = fixture();
    let secrets = corpus_secrets();
    assert_eq!(secrets.len(), 30);
    let mut expected_paths = HashSet::new();
    for (i, (name, secret)) in secrets.iter().enumerate() {
        let rel = format!("sample_{i:02}.txt");
        let line = if secret.starts_with("-----BEGIN") {
            format!("{secret}\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n-----END PRIVATE KEY-----\n")
        } else if *name == "bearer"
            || *name == "basic"
            || secret.contains('=')
            || secret.contains(':')
        {
            format!("{secret}\n")
        } else {
            format!("const TOKEN: &str = \"{secret}\";\n")
        };
        fs::write(f.ws.join(&rel), line).unwrap();
        expected_paths.insert(rel);
    }
    let report = f.store.hygiene_scan(&f.pid).unwrap();
    let flagged: HashSet<String> = report
        .issues
        .iter()
        .filter(|i| i.kind == "secret")
        .map(|i| i.path.clone())
        .collect();
    let missed: Vec<_> = expected_paths.difference(&flagged).collect();
    assert!(
        missed.is_empty(),
        "missed {} of 30 secret fixtures: {missed:?}\nflagged={flagged:?}",
        missed.len()
    );
    assert_eq!(report.secret_count, 30, "expected 30 findings: {report:?}");
    // Never echo raw secret values in grouped issue details or compact output.
    let compact = format_report_compact(&report);
    for (_name, secret) in &secrets {
        for line in report.issues.iter().filter(|i| i.kind == "secret") {
            assert!(
                !line.detail.contains(secret),
                "secret leaked in detail: {}",
                line.detail
            );
        }
        assert!(!compact.contains(secret), "secret leaked in compact output");
    }
}

#[test]
fn test_paths_inline_allow_and_grouping_cap_output() {
    let f = fixture();
    fs::create_dir_all(f.ws.join("tests")).unwrap();
    fs::create_dir_all(f.ws.join("fixtures")).unwrap();
    fs::write(
        f.ws.join("tests/helper.rs"),
        "const KEY: &str = \"AKIA7Q2W8N4M6K9P3RTA\";\n",
    )
    .unwrap();
    fs::write(
        f.ws.join("fixtures/data.txt"),
        "sk_live_51Habcdefghijklmnop\n",
    )
    .unwrap();
    fs::write(
        f.ws.join("app.rs"),
        "API_KEY=\"aB3dE6gH9jK2mN5pQ8sT\" // cortex:allow: test fixture\n",
    )
    .unwrap();
    let report = f.store.hygiene_scan(&f.pid).unwrap();
    assert_eq!(
        report.issues.iter().filter(|i| i.kind == "secret").count(),
        0,
        "allowed paths/lines must not be findings: {:?}",
        report.issues
    );
    assert!(
        report.suppressed_count >= 3,
        "suppressed counter must count allowlisted/inline hits: {}",
        report.suppressed_count
    );

    // Many files with secrets are grouped and compact output is capped.
    let f2 = fixture();
    for i in 0..10 {
        fs::write(
            f2.ws.join(format!("leak_{i}.txt")),
            format!("API_KEY=\"aB3dE6gH9jK2mN5pQ8sT{i}{i}\"\n"),
        )
        .unwrap();
    }
    let report2 = f2.store.hygiene_scan(&f2.pid).unwrap();
    let groups: Vec<_> = report2
        .issues
        .iter()
        .filter(|i| i.kind == "secret")
        .collect();
    assert_eq!(groups.len(), 10, "one grouped issue per file");
    for g in &groups {
        assert!(!g.cleanable);
        assert!(g.detail.contains("finding"), "{}", g.detail);
    }
    let compact = format_report_compact(&report2);
    let secret_lines: Vec<&str> = compact.lines().filter(|l| l.contains("(secret")).collect();
    assert!(
        secret_lines.len() <= 5,
        "secret compact output exceeds 5 lines:\n{compact}"
    );
    assert!(
        estimate_tokens(&compact) <= 150,
        "compact output exceeds 150 tokens ({}):\n{compact}",
        estimate_tokens(&compact)
    );
}

#[test]
fn fixture_repo_has_zero_secret_findings_with_pinned_suppressions() {
    let f = fixture();
    fs::create_dir_all(f.ws.join("tests")).unwrap();
    fs::create_dir_all(f.ws.join("fixtures")).unwrap();
    fs::create_dir_all(f.ws.join("src")).unwrap();
    fs::write(f.ws.join("README.md"), "# Fixture\nNo secrets here.\n").unwrap();
    fs::write(
        f.ws.join("tests/helper.rs"),
        "const KEY: &str = \"AKIA7Q2W8N4M6K9P3RTA\";\n",
    )
    .unwrap();
    fs::write(
        f.ws.join("fixtures/data.txt"),
        "sk_live_51Habcdefghijklmnop\n",
    )
    .unwrap();
    fs::write(
        f.ws.join("src/app.rs"),
        "API_KEY=\"aB3dE6gH9jK2mN5pQ8sT\" // cortex:allow: test fixture\n",
    )
    .unwrap();
    let report = f.store.hygiene_scan(&f.pid).unwrap();
    let secret_issues: Vec<_> = report
        .issues
        .iter()
        .filter(|i| i.kind == "secret")
        .collect();
    assert!(
        secret_issues.is_empty(),
        "fixture repo produced {} secret finding(s): {:#?}",
        secret_issues.len(),
        secret_issues
    );
    assert_eq!(report.secret_count, 0);
    assert_eq!(report.scanned_files, 4);
    assert_eq!(
        report.suppressed_count, 3,
        "two allowlisted paths and one inline cortex:allow line should be counted"
    );
}

#[test]
fn settings_and_expressions_are_not_secrets() {
    let f = fixture();
    fs::write(f.ws.join(".npmrc"), "package-lock=false\n").unwrap();
    fs::write(
        f.ws.join("app.py"),
        "secret_key = ConfigAttribute[t.Union[str, bytes]](\"SECRET_KEY\")\n",
    )
    .unwrap();
    let report = f.store.hygiene_scan(&f.pid).unwrap();
    assert!(report.issues.is_empty(), "{:?}", report.issues);

    fs::write(
        f.ws.join(".npmrc"),
        "//registry.npmjs.org/:_authToken=${NPM_TOKEN}\n",
    )
    .unwrap();
    let report = f.store.hygiene_scan(&f.pid).unwrap();
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    fs::write(
        f.ws.join(".npmrc"),
        "//registry.example.com/:_password=c29tZXRoaW5n\n",
    )
    .unwrap();
    let report = f.store.hygiene_scan(&f.pid).unwrap();
    assert!(
        report.issues.iter().any(|i| i.kind == "sensitive_file"),
        "{:?}",
        report.issues
    );
}

#[cfg(unix)]
#[test]
fn changed_files_include_those_in_a_new_folder_and_are_explained() {
    let f = fixture();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .current_dir(&f.ws)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(ok.status.success(), "{ok:?}");
    };
    let key = "API_KEY=\"aB3dE6gH9jK2mN5pQ8sT\"";
    fs::write(f.ws.join("old.py"), key).unwrap();
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "x"]);
    fs::create_dir_all(f.ws.join("new/deep")).unwrap();
    fs::write(
        f.ws.join("new/deep/a.py"),
        format!("{key} # cortex:allow demo until=2020-01-01\n{key}\n"),
    )
    .unwrap();

    assert_eq!(f.store.hygiene_scan(&f.pid).unwrap().secret_count, 3);
    let report = f.store.hygiene_scan_changed(&f.pid).unwrap();
    let secrets: Vec<_> = report
        .issues
        .iter()
        .filter(|i| i.kind == "secret")
        .collect();
    assert_eq!(secrets.len(), 1, "{:?}", report.issues);
    assert_eq!(secrets[0].path, "new/deep/a.py");
    // The counts speak about the changed files alone.
    assert_eq!((report.secret_count, report.scanned_files), (2, 1));
    let text = cortex_core::hygiene_explain::format_report_explained(&report);
    assert!(text.contains("past its `until=` date"), "{text}");
    assert!(text.contains("What to do"), "{text}");
    assert!(!text.contains("aB3dE6g"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_changed_file_is_scanned_even_when_old_findings_fill_the_report() {
    let f = fixture();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&f.ws)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    let key = "API_KEY=\"aB3dE6gH9jK2mN5pQ8sT\"";
    for i in 0..205 {
        fs::write(f.ws.join(format!("a{i:03}.py")), key).unwrap();
    }
    fs::create_dir_all(f.ws.join("supabase/migrations")).unwrap();
    let sql = |name: &str, text: &str| {
        fs::write(f.ws.join("supabase/migrations").join(name), text).unwrap()
    };
    sql("2.sql", "alter table notes enable row level security;");
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "x"]);
    fs::write(f.ws.join("z.py"), key).unwrap();
    sql(
        "1.sql",
        "create table notes (id int);\ncreate table open_one (id int);",
    );

    let report = f.store.hygiene_scan_changed(&f.pid).unwrap();
    let paths = |kind: &str| -> Vec<(String, String)> {
        let of_kind = report.issues.iter().filter(|i| i.kind == kind);
        of_kind
            .map(|i| (i.path.clone(), i.detail.clone()))
            .collect()
    };
    let secrets = paths("secret");
    assert_eq!(secrets.len(), 1, "{:?}", report.issues);
    assert_eq!(secrets[0].0, "z.py");
    assert!(!report.truncated);
    // `notes` is protected in a file that did not change.
    let tables = paths("open_table");
    assert_eq!(tables.len(), 1, "{tables:?}");
    assert!(tables[0].1.contains("open_one"), "{tables:?}");
}

#[test]
fn an_exception_date_must_exist_in_the_calendar() {
    let f = fixture();
    let key = "API_KEY=\"aB3dE6gH9jK2mN5pQ8sT\" # cortex:allow demo";
    for (date, hidden) in [
        ("2999-02-28", true),
        ("2996-02-29", true),
        ("2999-02-29", false),
        ("2999-04-31", false),
        ("2999-99-99", false),
        ("2999-01-00", false),
    ] {
        fs::write(f.ws.join("a.py"), format!("{key} until={date}")).unwrap();
        let count = f.store.hygiene_scan(&f.pid).unwrap().secret_count;
        assert_eq!(count == 0, hidden, "{date}");
    }
}
