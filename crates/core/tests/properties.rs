//! Small deterministic property tests (proptest) for path safety, redaction /
//! sanitize idempotence, token-estimator monotonicity, and rolling prefix/quota
//! invariants (P1-8).

use std::fs;
use std::path::Component;

use cortex_core::checkpoint::validate_rel_path;
use cortex_core::config::CorePaths;
use cortex_core::redact::{redact_secrets, sanitize_untrusted};
use cortex_core::rolling::{RollChunkInput, RollDecisionInput};
use cortex_core::store::Store;
use cortex_core::util::estimate_tokens;
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn relative_path_safety_property(raw in ".*", depth in 1usize..6) {
        let candidate = raw.trim_matches('/');
        if let Ok(path) = validate_rel_path(candidate) {
            prop_assert!(!path.as_os_str().is_empty());
            prop_assert!(!path.is_absolute());
            for comp in path.components() {
                prop_assert!(matches!(comp, Component::Normal(_)), "unsafe component in {path:?}");
            }
        }
        // Traversal or absolute-looking components must always be rejected.
        let mut dangerous = String::new();
        for _ in 0..depth {
            dangerous.push_str("../");
        }
        dangerous.push_str(&candidate.replace(['/', '\\'], "_"));
        let dangerous_result = validate_rel_path(&dangerous);
        prop_assert!(dangerous_result.is_err());
        let absolute = format!("/{}", candidate.replace(['/', '\\'], "_"));
        let absolute_result = validate_rel_path(&absolute);
        prop_assert!(absolute_result.is_err());
    }

    #[test]
    fn redaction_and_sanitize_are_idempotent(text in ".{0,500}") {
        let (once, _) = redact_secrets(&text);
        let (twice, changed_twice) = redact_secrets(&once);
        prop_assert_eq!(&once, &twice);
        prop_assert!(!changed_twice, "redaction changed on second pass: {once:?}");

        let (clean, _) = sanitize_untrusted(&text);
        let (clean_again, flagged_again) = sanitize_untrusted(&clean);
        prop_assert_eq!(&clean, &clean_again);
        prop_assert!(!flagged_again, "sanitize flagged an already-clean string");
    }

    #[test]
    fn token_estimator_is_monotone_and_zero_for_empty(prefix in ".{0,300}", suffix in ".{0,300}") {
        prop_assert_eq!(estimate_tokens(""), 0);
        if !prefix.is_empty() {
            prop_assert!(estimate_tokens(&prefix) >= 1);
        }
        let combined = format!("{prefix}{suffix}");
        prop_assert!(estimate_tokens(&combined) >= estimate_tokens(&prefix));
        prop_assert!(estimate_tokens(&combined) >= estimate_tokens(&suffix));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(6))]

    #[test]
    fn rolling_prefix_is_append_only_and_quota_is_bounded(
        first in "[a-z ]{20,200}",
        second in "[a-z ]{20,200}",
    ) {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        let store = Store::open(&CorePaths::new(dir.path().join("data"))).unwrap();
        store.set_setting_str("rolling.enabled", "true").unwrap();
        let p = store.ensure_project_at(&ws).unwrap();
        store
            .roll_append(
                &p.id,
                "prop",
                &[RollChunkInput { kind: Some("note".into()), text: first }],
            )
            .unwrap();
        let rep = store
            .roll_compact(&p.id, "prop", None, None, &[])
            .unwrap();
        let r1 = store.roll_render(&p.id, "prop").unwrap();
        prop_assert!(r1.hash_verified);
        store
            .roll_append(
                &p.id,
                "prop",
                &[RollChunkInput { kind: Some("note".into()), text: second }],
            )
            .unwrap();
        // Recording a decision changes the register inside the cacheable prefix,
        // but immutable block bytes stay byte-identical.
        store
            .roll_decide(
                &p.id,
                "prop",
                &RollDecisionInput {
                    key: Some("k".into()),
                    text: "decision text".into(),
                    supersedes: vec![],
                    expected_active: Some("none".into()),
                },
            )
            .unwrap();
        let r2 = store.roll_render(&p.id, "prop").unwrap();
        prop_assert!(r2.hash_verified);
        prop_assert_eq!(&r1.prefix_hash, &r2.prefix_hash);
        let blocks1 = r1.text.split("## Active Decisions").next().unwrap_or(&r1.text);
        let immutable_section = blocks1
            .split("## Tail")
            .next()
            .unwrap_or(blocks1);
        let contains_block = r2.text.starts_with(immutable_section.trim_end());
        prop_assert!(contains_block, "immutable blocks changed");
        prop_assert_eq!(rep.block_seq, 1);
        // Overlong chunk is rejected by the quota/validation boundary.
        let overlong = "x".repeat(16_001);
        let overlong_result = store.roll_append(
            &p.id,
            "prop",
            &[RollChunkInput { kind: Some("note".into()), text: overlong }],
        );
        prop_assert!(overlong_result.is_err());
    }
}
