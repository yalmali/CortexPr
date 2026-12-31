//! The prompts that skills ship for their own evaluation test the router.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use cortex_core::skills::SkillRoot;
use cortex_core::{CorePaths, Store};

fn skill(root: &Path, name: &str, description: &str, evals: Option<(&str, &str)>) {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("evals")).unwrap();
    let text = format!("---\nname: {name}\ndescription: {description}\n---\nBody.\n");
    fs::write(dir.join("SKILL.md"), text).unwrap();
    if let Some((file, body)) = evals {
        fs::write(dir.join("evals").join(file), body).unwrap();
    }
}

#[test]
fn skills_are_tested_with_their_own_prompts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("skills");
    skill(
        &root,
        "pdf-forms",
        "Fill PDF forms and extract tables from PDF documents",
        Some((
            "evals.json",
            r#"{"skill_name": "pdf-forms", "evals": [{"id": 1, "prompt": "fill this pdf form"}, {"id": 2, "prompt": "bake a cake"}]}"#,
        )),
    );
    skill(
        &root,
        "charts",
        "Draw bar charts and line charts from spreadsheet data for reports",
        Some((
            "triggers.json",
            r#"[{"query": "draw a bar chart of this data", "should_trigger": true}, {"query": "extract the tables from this pdf", "should_trigger": false}]"#,
        )),
    );
    skill(
        &root,
        "graphs",
        "Draw line charts and bar charts from spreadsheet data for a report",
        None,
    );
    skill(
        &root,
        "broken",
        "Something else entirely",
        Some(("evals.json", "{not json")),
    );

    let store = Store::open(&CorePaths::new(tmp.path().join("data"))).unwrap();
    store
        .sync_skills_from_roots(&[SkillRoot::new(&root, "global", "agents")])
        .unwrap();
    let report = store.skill_self_test().unwrap();
    assert_eq!(
        (report.skills, report.skills_with_prompts),
        (4, 2),
        "{report:?}"
    );
    assert_eq!(
        (report.prompts, report.not_meant, report.wrongly_named),
        (3, 1, 0),
        "{report:?}"
    );
    assert_eq!(report.found, 2, "{report:?}");
    assert_eq!(
        report.problems,
        vec!["pdf-forms: was not named first: bake a cake".to_string()],
        "{report:?}"
    );
    let alike: BTreeSet<_> = report.alike.iter().cloned().collect();
    let expected: BTreeSet<_> = [("charts".to_string(), "graphs".to_string())]
        .into_iter()
        .collect();
    assert_eq!(report.alike.len(), expected.len(), "{report:?}");
    assert_eq!(alike, expected);
}
