use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::model::RememberInput;
use cortex_core::skills::SkillRoot;
use cortex_core::store::Store;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    pid: String,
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
    }
}

fn write_skill(root: &std::path::Path, dir: &str, name: &str, desc: &str) {
    let d = root.join(dir);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {desc}\n---\n# {name}\nBody text for {name}.\n"),
    )
    .unwrap();
}

fn seed_skills(f: &Fixture) {
    let host = f._dir.path().join("host-skills");
    let long = "Detailed debugging guidance. ".repeat(30);
    write_skill(
        &host,
        "systematic-debugging",
        "systematic-debugging",
        &format!("Diagnose bugs and root causes with hypothesis testing. {long}"),
    );
    write_skill(
        &host,
        "api-backend",
        "api-backend",
        "Build backend SQLite API services with migrations and routes",
    );
    write_skill(
        &host,
        "frontend-design",
        "frontend-design",
        "Design and critique frontend UI visuals and CSS layout",
    );
    f.store
        .sync_skills_from_roots(&[SkillRoot::new(&host, "global", "opencode")])
        .unwrap();
}

fn seed_memory(f: &Fixture) {
    f.store
        .remember(
            &f.pid,
            RememberInput {
                kind: Some("fact".into()),
                title: "Debug crash root cause".into(),
                content: "Reproduce the crash deterministically and test hypotheses about the root cause. ".repeat(2),
                ..Default::default()
            },
        )
        .unwrap();
}

#[test]
fn defaults_suggest_with_the_gated_router_and_cap_two() {
    let f = fixture();
    assert!(
        f.store.setting_bool("skills.suggest"),
        "skills.suggest defaults to true (precision-gated router)"
    );
    assert!(
        !f.store.setting_bool("skills.include_project"),
        "project skills stay off by default"
    );
    assert_eq!(f.store.setting_int("skills.max_suggestions"), 2);
    assert!(
        f.store
            .set_setting_str("skills.max_suggestions", "3")
            .is_err(),
        "max suggestions must be capped at 2"
    );
    seed_skills(&f);
    seed_memory(&f);
    f.store
        .set_setting_str("context.include_code", "false")
        .unwrap();
    // On by default: a clear task gets the matching card (never more than 2).
    let pack = f
        .store
        .build_context_pack(&f.pid, "debug crash root cause failure", 900, &[])
        .unwrap();
    assert!(
        pack.text.contains("Suggested Skills") && pack.text.contains("systematic-debugging"),
        "default pack should name the debugging skill:\n{}",
        pack.text
    );
    assert!(pack.text.matches("[sk_").count() <= 2, "{}", pack.text);
    // Turning it off removes every card.
    f.store.set_setting_str("skills.suggest", "false").unwrap();
    for task in [
        "debug crash root cause failure",
        "review frontend React CSS layout for accessibility",
        "build sqlite api backend migrations",
    ] {
        let pack = f.store.build_context_pack(&f.pid, task, 900, &[]).unwrap();
        assert!(
            !pack.text.contains("Suggested Skills"),
            "disabled pack must have 0 skill cards for {task:?}:\n{}",
            pack.text
        );
    }
}

#[test]
fn tie_gate_suppresses_generic_tasks_and_clear_match_caps_at_two() {
    let f = fixture();
    seed_skills(&f);
    seed_memory(&f);
    f.store
        .set_setting_str("context.include_code", "false")
        .unwrap();
    f.store.set_setting_str("skills.suggest", "true").unwrap();

    // Negative task still gets no cards.
    let none = f
        .store
        .suggest_skill_block("inspect hello_world in src/lib.rs", 3)
        .unwrap();
    assert!(none.is_none(), "negative task suggested: {none:?}");

    // Clear unique match works and never exceeds 2 cards even if asked for 3.
    let block = f
        .store
        .suggest_skill_block("debug failing crash root cause test", 3)
        .unwrap()
        .expect("clear debugging skill should be suggested");
    assert!(
        block.text.contains("systematic-debugging"),
        "{}",
        block.text
    );
    assert!(
        block.suggested.len() <= 2,
        "cap 2 cards: {:?}",
        block.suggested
    );

    // Two equivalent skills tie: both may be named (still at most 2 cards),
    // never a third, weaker one.
    let host2 = f._dir.path().join("ambiguous-skills");
    write_skill(
        &host2,
        "debug-helper-a",
        "debug-helper-a",
        "Diagnose debug crash failure root cause with hypothesis testing",
    );
    write_skill(
        &host2,
        "debug-helper-b",
        "debug-helper-b",
        "Diagnose debug crash failure root cause with hypothesis testing",
    );
    f.store
        .sync_skills_from_roots(&[SkillRoot::new(&host2, "global", "opencode")])
        .unwrap();
    let tie = f
        .store
        .suggest_skill_block("debug crash failure root cause hypothesis", 3)
        .unwrap()
        .expect("tied equivalent skills are both relevant");
    assert_eq!(tie.suggested.len(), 2, "{}", tie.text);
    assert!(tie.text.contains("debug-helper-a") && tie.text.contains("debug-helper-b"));

    // A three-way near tie means the task is too generic: no card at all.
    let host3 = f._dir.path().join("generic-skills");
    write_skill(
        &host3,
        "debug-helper-c",
        "debug-helper-c",
        "Diagnose debug crash failure root cause with hypothesis testing",
    );
    f.store
        .sync_skills_from_roots(&[SkillRoot::new(&host3, "global", "opencode")])
        .unwrap();
    let ambiguous = f
        .store
        .suggest_skill_block("debug crash failure root cause hypothesis", 3)
        .unwrap();
    assert!(
        ambiguous.is_none(),
        "three-way tie must be suppressed: {:?}",
        ambiguous.map(|b| b.text)
    );
    let pack = f
        .store
        .build_context_pack(
            &f.pid,
            "debug crash failure root cause hypothesis",
            900,
            &[],
        )
        .unwrap();
    assert!(
        !pack.text.contains("Suggested Skills"),
        "ambiguous pack must not show skill cards:\n{}",
        pack.text
    );
}

#[test]
fn route_eval_uses_the_same_block_builder_as_context_pack() {
    use cortex_core::skill_route::RouteCase;

    let f = fixture();
    seed_skills(&f);
    let task = "debug crash root cause failure";
    let skills = f.store.list_skills(true).unwrap();
    let extras = f.store.skill_route_extras(&skills).unwrap();
    let shared = cortex_core::skills::suggest_skill_block_from(&skills, &extras, task, 2);
    let direct = f.store.suggest_skill_block(task, 2).unwrap();
    assert_eq!(
        shared.as_ref().map(|b| &b.text),
        direct.as_ref().map(|b| &b.text)
    );

    let cases = vec![
        RouteCase {
            prompt: task.into(),
            expect: vec!["systematic-debugging".into()],
        },
        RouteCase {
            prompt: "inspect hello_world in src/lib.rs".into(),
            expect: vec![],
        },
    ];
    let rep = f.store.route_eval(&cases).unwrap();
    assert_eq!(rep.router.any_correct, 1, "{rep:?}");
    assert_eq!(rep.context_pack.any_correct, rep.router.any_correct);
    assert_eq!(rep.context_pack.false_fires, rep.router.false_fires);
    assert_eq!(rep.context_pack.cards_shown, rep.router.cards_shown);
    assert!(rep.avg_route_micros > 0);
}
