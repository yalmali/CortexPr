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
fn own_repo_has_zero_secret_findings_with_suppressed_counter() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let p = store.ensure_project_at(&repo).unwrap();
    let report = store.hygiene_scan(&p.id).unwrap();
    let secret_issues: Vec<_> = report
        .issues
        .iter()
        .filter(|i| i.kind == "secret")
        .collect();
    assert!(
        secret_issues.is_empty(),
        "own repo produced {} secret finding(s): {:#?}",
        secret_issues.len(),
        secret_issues
    );
    assert_eq!(report.secret_count, 0);
    assert!(
        report.suppressed_count > 0,
        "test/fixture allowlist and cortex:allow suppressions should be counted"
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
