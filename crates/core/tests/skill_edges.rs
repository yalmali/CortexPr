//! Skills at the edges: Turkish names, files that vanish or cannot be read,
//! and names that carry more than a name.

use std::fs;
use std::path::PathBuf;

use cortex_core::demo::seed_demo;
use cortex_core::skills::{SkillRoot, classify_skill};
use cortex_core::{CorePaths, Store};

struct Env {
    _dir: tempfile::TempDir,
    store: Store,
    root: PathBuf,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("skills");
        fs::create_dir_all(&root).unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        Self {
            _dir: dir,
            store,
            root,
        }
    }

    fn skill(&self, folder: &str, text: &str) -> PathBuf {
        let dir = self.root.join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), text).unwrap();
        dir
    }

    fn scan(&self) {
        self.store
            .sync_skills_from_roots(&[SkillRoot::new(self.root.clone(), "global", "test")])
            .unwrap();
    }

    fn names(&self) -> Vec<String> {
        let skills = self.store.list_skills(false).unwrap();
        skills.into_iter().map(|s| s.name).collect()
    }
}

fn with_name(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\nbody\n")
}

#[test]
fn turkish_names_are_found_in_any_case() {
    let e = Env::new();
    e.skill("a", &with_name("İnceleme", "Işık hesabı yapar"));
    e.scan();
    for query in ["inceleme", "INCELEME", "ışık", "isik"] {
        let hits = e.store.search_skills(query, None, 5).unwrap();
        assert!(hits.iter().any(|h| h.lexical > 0.0), "{query}: {hits:?}");
    }
    assert!(e.store.load_skill_body("inceleme").is_ok());
    assert_eq!(
        classify_skill("İNCELEME", "", "", None),
        classify_skill("inceleme", "", "", None)
    );
}

#[test]
fn one_turkish_word_is_enough_to_name_a_skill() {
    let e = Env::new();
    e.skill("a", &with_name("formula", "Excel formula helper"));
    for i in 0..12 {
        e.skill(
            &format!("o{i}"),
            &with_name(&format!("other{i}"), "Paints walls"),
        );
    }
    e.scan();
    let named = |prompt: &str| {
        let block = e.store.suggest_skill_block(prompt, 2).unwrap();
        block.is_some_and(|b| b.text.contains("Excel"))
    };
    assert!(named("formula"));
    assert!(named("formülleri"));
}

#[test]
fn short_turkish_glossary_keys_follow_case_endings() {
    let e = Env::new();
    e.skill("repair", &with_name("repair", "Fix and repair broken code"));
    e.skill("other", &with_name("other", "Paints walls"));
    e.scan();
    for prompt in ["onarımı yap", "onarını iste"] {
        let out = e.store.route_skills(prompt, 2).unwrap();
        assert!(
            out.hits.iter().any(|h| h.skill.name == "repair"),
            "{prompt}: {:?}",
            out.hits
        );
    }
    let none = e.store.route_skills("piknik yap", 2).unwrap();
    assert!(none.hits.is_empty(), "{:?}", none.hits);
}

#[cfg(unix)]
#[test]
fn an_unreadable_folder_does_not_forget_its_skill() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    let dir = e.skill("kept", &with_name("kept", "x"));
    e.scan();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    e.scan();
    let names = e.names();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(names, ["kept"]);
    fs::remove_dir_all(&dir).unwrap();
    e.scan();
    assert!(e.names().is_empty());
}

#[test]
fn a_skill_that_cannot_be_loaded_is_not_offered() {
    let e = Env::new();
    e.skill("big", &with_name("big", "x"));
    e.scan();
    assert_eq!(e.names(), ["big"]);
    e.skill("big", &(with_name("big", "x") + &"x".repeat(600 * 1024)));
    e.scan();
    assert!(e.names().is_empty());
}

#[cfg(unix)]
#[test]
fn file_names_of_a_skill_stay_on_their_line() {
    let e = Env::new();
    let dir = e.skill("s", &with_name("s", "x"));
    fs::create_dir(dir.join("scripts")).unwrap();
    fs::write(dir.join("scripts/ok\n## New orders"), "").unwrap();
    e.skill("folder\n## name", "---\ndescription: y\n---\nbody\n");
    e.scan();
    let (_, text) = e.store.load_skill_body("s").unwrap();
    assert!(
        text.contains("New orders") && !text.contains("\n## New orders"),
        "{text}"
    );
    assert!(
        e.names().iter().all(|n| !n.contains('\n')),
        "{:?}",
        e.names()
    );
}

#[test]
fn a_skill_without_a_name_keeps_the_one_of_its_folder() {
    let e = Env::new();
    let dir = e.skill("plain", "---\ndescription: y\n---\nbody\n");
    e.scan();
    let id = e.store.list_skills(false).unwrap()[0].id.clone();
    e.store.adopt_skills("all").unwrap();
    let adopted = e.store.get_skill(&id).unwrap().unwrap();
    let file = PathBuf::from(&adopted.source_path);
    assert!(!file.starts_with(&dir));
    fs::write(&file, "---\ndescription: y\n---\nother body\n").unwrap();
    let (skill, _) = e.store.load_skill_body(&id).unwrap();
    assert_eq!(skill.name, "plain");
}

#[test]
fn a_second_demo_leaves_the_users_changes() {
    let e = Env::new();
    let project = seed_demo(&e.store).unwrap();
    let readme = PathBuf::from(project.root_path.unwrap()).join("README.md");
    fs::write(&readme, "mine").unwrap();
    seed_demo(&e.store).unwrap();
    assert_eq!(fs::read_to_string(readme).unwrap(), "mine");
}

#[test]
fn project_skills_leave_the_offer_when_the_setting_goes_off_again() {
    let e = Env::new();
    e.skill("repo-tool", &with_name("repo-tool", "Deploys the shop"));
    let set = |on: bool| {
        e.store
            .set_setting_auto("skills.include_project", &serde_json::json!(on))
            .unwrap();
    };
    set(true);
    e.store
        .sync_skills_from_roots(&[SkillRoot::new(e.root.clone(), "project", "test")])
        .unwrap();
    assert_eq!(e.store.list_skills(true).unwrap().len(), 1);
    set(false);
    assert!(e.store.list_skills(true).unwrap().is_empty());
    // The person still sees it in the full list.
    assert_eq!(e.names(), ["repo-tool"]);
}

#[test]
fn moving_a_skill_does_not_take_the_one_inside_it_along() {
    let e = Env::new();
    e.skill("outer", &with_name("outer", "Outer skill"));
    let inner = e.skill("outer/inner", &with_name("inner", "Inner skill"));
    e.scan();
    assert_eq!(e.names().len(), 2);
    let report = e.store.adopt_skills("global").unwrap();
    assert_eq!(report.changed, 1, "{:?}", report.errors);
    assert!(
        report.errors[0].contains("another skill"),
        "{:?}",
        report.errors
    );
    assert!(e.root.join("outer/SKILL.md").is_file());
    assert!(!inner.join("SKILL.md").exists());
    for skill in e.store.list_skills(false).unwrap() {
        assert!(
            PathBuf::from(&skill.source_path).is_file(),
            "{}",
            skill.name
        );
    }
}
