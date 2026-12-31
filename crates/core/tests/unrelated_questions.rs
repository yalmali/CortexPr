//! Questions that have nothing to do with the project should not bring memories.
//! The memories are those of the hard retrieval set, a clinic application.

use std::fs;

use cortex_core::config::CorePaths;
use cortex_core::context::ContextPackOptions;
use cortex_core::model::RememberInput;
use cortex_core::store::Store;

const FIXTURE: &str = include_str!("../../../evals/retrieval_hard.jsonl");

/// Used while the rule was chosen.
const DEV: [&str; 18] = [
    "How do I bake sourdough bread at home?",
    "Who won the football world cup in 1998?",
    "Write a haiku about the autumn wind",
    "What is the capital of Mongolia?",
    "Explain quantum entanglement to a child",
    "Which guitar strings are best for jazz?",
    "Convert this shader from GLSL to Metal",
    "How does photosynthesis work?",
    "Implement a red-black tree in Haskell",
    "Evde ekşi mayalı ekmek nasıl yapılır?",
    "Moğolistan'ın başkenti neresidir?",
    "Sonbahar rüzgârı üzerine bir şiir yaz",
    "Fotosentez nasıl çalışır?",
    "Gitar akordu nasıl yapılır?",
    "En yakın yıldız Dünya'ya ne kadar uzak?",
    "Satrançta rok ne zaman yapılamaz?",
    "Kedim neden sürekli miyavlıyor?",
    "Bana kısa bir fıkra anlat",
];

/// Written together with DEV; its misses were seen too, so it is no proof.
const HELD: [&str; 18] = [
    "How long should I boil an egg?",
    "What is the tallest mountain in Africa?",
    "Recommend a science fiction novel",
    "Why is the sky blue?",
    "Translate good morning into Japanese",
    "How do I tie a bow tie?",
    "Tune the physics engine of my racing game",
    "Which planets have rings?",
    "Solve this integral by substitution",
    "Yumurta kaç dakika haşlanır?",
    "Afrika'nın en yüksek dağı hangisidir?",
    "Gökyüzü neden mavidir?",
    "Bir bilim kurgu romanı öner",
    "Kravat nasıl bağlanır?",
    "Halkaları olan gezegenler hangileridir?",
    "Balkonda domates nasıl yetiştirilir?",
    "Osmanlı İmparatorluğu ne zaman kuruldu?",
    "Bisiklet lastiği nasıl yamanır?",
];

// Before the filler words were listed: 8 and 5.
const DEV_MAX: usize = 1;
const HELD_MAX: usize = 4;

/// Questions by two authors who did not know the rule. `chosen` (unrelated only)
/// was used to pick it; `fresh` was written afterwards, half of it answerable.
const ABSTENTION: &str = include_str!("../../../evals/abstention.jsonl");
const FRESH_PACK_MAX: usize = 1;

const PACK: ContextPackOptions = ContextPackOptions {
    record: false,
    include_code: false,
    include_skills: false,
    explain: false,
};

fn store() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
    let pid = store.ensure_project_at(&ws).unwrap().id;
    for line in FIXTURE.lines().filter(|l| l.contains("\"memory\"")) {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let text = |k: &str| v[k].as_str().map(str::to_string);
        store
            .remember(
                &pid,
                RememberInput {
                    kind: text("kind"),
                    status: text("status"),
                    title: text("title").unwrap(),
                    content: text("content").unwrap(),
                    file_path: text("file_path"),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    (dir, store, pid)
}

/// The questions that brought at least one memory, with the best hit.
fn leaks(store: &Store, pid: &str, questions: &[&str]) -> Vec<String> {
    questions
        .iter()
        .filter_map(|q| {
            let hits = store.hybrid_search(pid, q, None, 5).unwrap();
            let pack = store
                .build_context_pack_with(pid, q, 900, &[], &PACK)
                .unwrap();
            let hit = hits.first().map(|h| {
                format!(
                    "{} (lex {:.2}, sem {:.2})",
                    h.node.title, h.lexical, h.semantic
                )
            });
            (hit.is_some() || pack.items_count > 0)
                .then(|| format!("{q} -> {hit:?}, pack {}", pack.items_count))
        })
        .collect()
}

#[test]
fn unrelated_questions_seldom_bring_a_memory() {
    let (_dir, store, pid) = store();
    let (dev, held) = (leaks(&store, &pid, &DEV), leaks(&store, &pid, &HELD));
    println!(
        "dev {}/{}, held {}/{}",
        dev.len(),
        DEV.len(),
        held.len(),
        HELD.len()
    );
    for line in dev.iter().chain(&held) {
        println!("  {line}");
    }
    // What is left shares one ordinary word with a memory, such as `dakika`.
    // Asking for two shared words would lose real answers (retrieval_hard.rs).
    assert!(dev.len() <= DEV_MAX, "{dev:#?}");
    assert!(held.len() <= HELD_MAX, "{held:#?}");
}

#[test]
fn a_pack_stays_empty_for_other_subjects_and_keeps_every_answer() {
    let (_dir, store, pid) = store();
    let pack = |q: &str| {
        store
            .build_context_pack_with(&pid, q, 900, &[], &PACK)
            .unwrap()
    };
    let titles: std::collections::HashMap<String, String> = FIXTURE
        .lines()
        .filter(|l| l.contains("\"memory\""))
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let text = |k: &str| v[k].as_str().unwrap().to_string();
            (text("key"), text("title"))
        })
        .collect();
    let (mut answers, mut chosen, mut fresh) = (0, Vec::new(), Vec::new());
    for line in ABSTENTION.lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let query = v["query"].as_str().unwrap();
        let pack = pack(query);
        if let Some(key) = v["expect"].as_str() {
            answers += 1;
            let title = &titles[key];
            assert!(
                pack.text.contains(title),
                "{query}: no `{title}`\n{}",
                pack.text
            );
        } else if pack.items_count > 0 {
            let leaks = if v["split"] == "chosen" {
                &mut chosen
            } else {
                &mut fresh
            };
            leaks.push(query.to_string());
        }
    }
    println!(
        "packs with a memory for unrelated questions: chosen {}/40, fresh {}/50; answers kept {answers}/50",
        chosen.len(),
        fresh.len()
    );
    assert_eq!(answers, 50);
    assert!(chosen.is_empty(), "{chosen:#?}");
    assert!(fresh.len() <= FRESH_PACK_MAX, "{fresh:#?}");
}

#[test]
fn a_pack_left_empty_says_how_to_see_the_weak_matches() {
    let (_dir, store, pid) = store();
    let query = "best time to visit Kyoto in autumn";
    let pack = store.build_context_pack(&pid, query, 900, &[]).unwrap();
    assert_eq!(pack.items_count, 0);
    assert!(pack.text.contains("share only one word"), "{}", pack.text);
    assert!(
        !store
            .hybrid_search(&pid, query, None, 5)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn one_word_is_enough_in_a_short_question_or_as_an_identifier() {
    let (_dir, store, pid) = store();
    for query in [
        "backups",
        "How many clinics turned on new_billing yesterday evening?",
    ] {
        let pack = store.build_context_pack(&pid, query, 900, &[]).unwrap();
        assert!(pack.items_count > 0, "{query}\n{}", pack.text);
    }
}
