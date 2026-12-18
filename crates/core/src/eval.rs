//! Built-in retrieval quality evaluation (English + Turkish golden set).
//!
//! `cortex eval` runs this against a throwaway database so retrieval changes can
//! be compared objectively without touching user data. It reports Recall@5, MRR
//! and context-pack recall for a small bilingual set of development notes.

use std::fs;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::config::CorePaths;
use crate::error::Result;
use crate::ids::new_id;
use crate::model::RememberInput;
use crate::store::Store;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvalQuery {
    pub query: String,
    pub expected_key: &'static str,
    pub language: &'static str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvalHit {
    pub query: String,
    pub language: String,
    pub expected_title: String,
    pub rank: Option<usize>,
    pub in_pack: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvalReport {
    pub queries: usize,
    pub recall_at_5: f64,
    pub mrr: f64,
    pub pack_recall: f64,
    pub duration_ms: u128,
    pub misses: Vec<EvalHit>,
}

struct SeedNode {
    key: &'static str,
    kind: &'static str,
    title: &'static str,
    content: &'static str,
    file_path: Option<&'static str>,
}

fn seed_nodes() -> Vec<SeedNode> {
    vec![
        SeedNode {
            key: "wal",
            kind: "fact",
            title: "SQLite WAL enables concurrent readers",
            content: "Write-ahead logging lets readers continue while one writer commits. Set busy_timeout and keep the database on a local filesystem because WAL uses shared memory files.",
            file_path: Some("src/db.rs"),
        },
        SeedNode {
            key: "react",
            kind: "decision",
            title: "React renders the inspector with memoized selectors",
            content: "The detail panel uses React 19 with memoized selectors to avoid re-rendering every neuron when one node is selected in the Three.js scene.",
            file_path: Some("apps/desktop/src/DetailPanel.tsx"),
        },
        SeedNode {
            key: "rust_own",
            kind: "fact",
            title: "Rust ownership prevents use-after-free",
            content: "Each value has one owner; borrowing rules let many immutable references or one mutable reference exist at a time, preventing data races at compile time.",
            file_path: None,
        },
        SeedNode {
            key: "docker",
            kind: "fact",
            title: "Docker bridge network isolates containers",
            content: "User-defined bridge networks provide embedded DNS so containers resolve each other by name while remaining isolated from the host network unless ports are published.",
            file_path: None,
        },
        SeedNode {
            key: "auth",
            kind: "claim",
            title: "Session tokens should be short-lived",
            content: "Hypothesis: rotating short-lived access tokens with refresh tokens limits the blast radius of a leaked bearer token better than long-lived JWT sessions.",
            file_path: Some("src/auth.rs"),
        },
        SeedNode {
            key: "css",
            kind: "fact",
            title: "CSS Grid handles two-dimensional layout",
            content: "Grid places children into rows and columns with fractional fr units and minmax tracks; Flexbox is better for one-dimensional alignment along a single axis.",
            file_path: Some("apps/desktop/src/styles.css"),
        },
        SeedNode {
            key: "cache",
            kind: "fact",
            title: "HTTP cache headers reduce repeated downloads",
            content: "Cache-Control max-age and ETag validators let browsers reuse assets; immutable content-hashed filenames can be cached for a year while HTML stays no-cache.",
            file_path: None,
        },
        SeedNode {
            key: "git",
            kind: "dead_end",
            title: "Do not rebase shared main branches",
            content: "Rewriting commits that other people already pulled forces them to recover from diverged history. Use merge on shared branches and rebase only local feature work.",
            file_path: None,
        },
        SeedNode {
            key: "tr_wal",
            kind: "fact",
            title: "SQLite WAL eşzamanlı okuyuculara izin verir",
            content: "Yazma önizleme günlüğü modunda okuyucular yazarı bekletmez. Yerel dosya sisteminde shared memory dosyaları gerekir ve yazma çakışmaları için busy timeout ayarlanır.",
            file_path: Some("src/veritabani.rs"),
        },
        SeedNode {
            key: "tr_rust",
            kind: "fact",
            title: "Rust sahiplik modeli bellek güvenliği sağlar",
            content: "Her değerin tek bir sahibi vardır; ödünç alma kuralları aynı anda birçok değişmez referans ya da tek değiştirilebilir referans tanımlar. Bu durum veri yarışlarını derleme zamanında engeller.",
            file_path: None,
        },
        SeedNode {
            key: "tr_react",
            kind: "decision",
            title: "Arayüz bileşenleri React ile çizilir",
            content: "Detay paneli React 19 kullanır ve seçili düğüm değiştiğinde tüm sinir hücrelerinin yeniden çizilmesini önlemek için seçicileri önbelleğe alır.",
            file_path: Some("apps/desktop/src/DetayPanel.tsx"),
        },
        SeedNode {
            key: "tr_docker",
            kind: "fact",
            title: "Docker köprü ağı konteynerleri yalıtır",
            content: "Kullanıcı tanımlı köprü ağları gömülü DNS sağlar; konteynerler birbirini isimle bulur ve port yayınlanmadıkça ana makine ağından yalıtılmış kalır.",
            file_path: None,
        },
        SeedNode {
            key: "tr_auth",
            kind: "claim",
            title: "Oturum belirteçleri kısa ömürlü olmalı",
            content: "Hipotez: kısa ömürlü erişim belirteçlerini yenileme belirteçleriyle döndürmek, sızdırılmış bir bearer belirtecinin etkisini uzun ömürlü JWT oturumlarından daha iyi sınırlar.",
            file_path: Some("src/kimlik.rs"),
        },
        SeedNode {
            key: "tr_css",
            kind: "fact",
            title: "CSS Grid iki boyutlu yerleşim sağlar",
            content: "Grid, öğeleri satır ve sütunlara yerleştirir; kesirli fr birimleri ve minmax izleri kullanır. Flexbox tek eksende hizalama için daha uygundur.",
            file_path: Some("apps/desktop/src/stiller.css"),
        },
        SeedNode {
            key: "tr_cache",
            kind: "fact",
            title: "HTTP önbellek başlıkları tekrar indirmeyi azaltır",
            content: "Cache-Control max-age ve ETag doğrulayıcıları tarayıcının varlıkları yeniden kullanmasını sağlar; içerik karmalı dosya adları uzun süre önbellekte kalabilir.",
            file_path: None,
        },
        SeedNode {
            key: "tr_git",
            kind: "dead_end",
            title: "Paylaşılan ana dalda rebase yapılmamalı",
            content: "Başkalarının çektiği commit geçmişini yeniden yazmak, onların ayrışmış geçmişten kurtulmasını gerektirir. Paylaşılan dallarda merge, yerel özellik dallarında rebase kullanın.",
            file_path: None,
        },
        SeedNode {
            key: "budget",
            kind: "note",
            title: "Context pack budget defaults to 1200 tokens",
            content: "Focused bug fixes work well with 600 to 1200 estimated tokens; broad architecture tasks may need 2500 to 4000. Packs list dead ends and verified facts first and include node ids for citations.",
            file_path: Some("src/context.rs"),
        },
        SeedNode {
            key: "tr_budget",
            kind: "note",
            title: "Bağlam paketi bütçesi varsayılan 1200 token",
            content: "Odaklı hata düzeltmeleri 600 ile 1200 tahmini token ile iyi çalışır; geniş mimari görevler 2500 ile 4000 gerektirebilir. Paketler çıkmazları ve doğrulanmış olguları önce listeler.",
            file_path: Some("src/baglam.rs"),
        },
        SeedNode {
            key: "tr_tailwind",
            kind: "fact",
            title: "Tailwind CSS yardımcı sınıflar sunar",
            content: "Yardımcı sınıflar stilleri doğrudan işaretlemeye yazar; tekrar eden sınıf listelerini azaltmak için bileşen soyutlaması veya CSS değişkenleri kullanılabilir.",
            file_path: None,
        },
        SeedNode {
            key: "tr_cache_invalidation",
            kind: "fact",
            title: "Önbellek geçersizleştirme zor bir problemdir",
            content: "Bir kaynağı güncellediğinizde türetilmiş tüm önbellekleri ve dizinleri temizlemek gerekir; bayat kayıtlar sessiz hatalara yol açar, bu yüzden sürüm ve TTL kullanın.",
            file_path: None,
        },
    ]
}

fn queries() -> Vec<EvalQuery> {
    vec![
        EvalQuery {
            query: "sqlite concurrent readers writer busy timeout".to_string(),
            expected_key: "wal",
            language: "en",
        },
        EvalQuery {
            query: "inspector panel avoid rerender every neuron".to_string(),
            expected_key: "react",
            language: "en",
        },
        EvalQuery {
            query: "borrow checker data race compile time".to_string(),
            expected_key: "rust_own",
            language: "en",
        },
        EvalQuery {
            query: "container DNS name resolution bridge network".to_string(),
            expected_key: "docker",
            language: "en",
        },
        EvalQuery {
            query: "leaked bearer token short lived refresh".to_string(),
            expected_key: "auth",
            language: "en",
        },
        EvalQuery {
            query: "rows columns layout fr minmax flexbox".to_string(),
            expected_key: "css",
            language: "en",
        },
        EvalQuery {
            query: "etag immutable filename browser reuse assets".to_string(),
            expected_key: "cache",
            language: "en",
        },
        EvalQuery {
            query: "rewriting shared history diverged commits".to_string(),
            expected_key: "git",
            language: "en",
        },
        EvalQuery {
            query: "context pack default token budget dead ends".to_string(),
            expected_key: "budget",
            language: "en",
        },
        EvalQuery {
            query: "sqlite eşzamanlı okuyucu yazar busy timeout".to_string(),
            expected_key: "tr_wal",
            language: "tr",
        },
        EvalQuery {
            query: "ödünç alma veri yarışı derleme zamanı güvenlik".to_string(),
            expected_key: "tr_rust",
            language: "tr",
        },
        EvalQuery {
            query: "detay paneli seçili düğüm yeniden çizim".to_string(),
            expected_key: "tr_react",
            language: "tr",
        },
        EvalQuery {
            query: "konteyner isim çözümleme köprü ağı".to_string(),
            expected_key: "tr_docker",
            language: "tr",
        },
        EvalQuery {
            query: "sızdırılmış belirteç yenileme belirteci oturum".to_string(),
            expected_key: "tr_auth",
            language: "tr",
        },
        EvalQuery {
            query: "satır sütun kesirli birimler flexbox".to_string(),
            expected_key: "tr_css",
            language: "tr",
        },
        EvalQuery {
            query: "etag içerik karmalı dosya adı tarayıcı".to_string(),
            expected_key: "tr_cache",
            language: "tr",
        },
        EvalQuery {
            query: "paylaşılan dal geçmişini yeniden yazmak merge".to_string(),
            expected_key: "tr_git",
            language: "tr",
        },
        EvalQuery {
            query: "bağlam paketi bütçe çıkmazlar doğrulanmış".to_string(),
            expected_key: "tr_budget",
            language: "tr",
        },
        EvalQuery {
            query: "yardımcı sınıflar stil işaretleme bileşen soyutlaması".to_string(),
            expected_key: "tr_tailwind",
            language: "tr",
        },
        EvalQuery {
            query: "bayat kayıt türetilmiş dizin temizleme TTL".to_string(),
            expected_key: "tr_cache_invalidation",
            language: "tr",
        },
    ]
}

/// Run the built-in bilingual retrieval evaluation in a throwaway database.
pub fn run_builtin_retrieval_eval() -> Result<EvalReport> {
    let started = Instant::now();
    let dir = std::env::temp_dir().join(format!("cortex-eval-{}", new_id("t")?));
    let result = (|| -> Result<EvalReport> {
        let paths = CorePaths::new(dir.join("data"));
        let store = Store::open(&paths)?;
        let ws = dir.join("workspace");
        fs::create_dir_all(&ws)?;
        let project = store.ensure_project_at(&ws)?;
        let mut id_by_key = std::collections::HashMap::new();
        let mut title_by_key = std::collections::HashMap::new();
        for node in seed_nodes() {
            let outcome = store.remember(
                &project.id,
                RememberInput {
                    kind: Some(node.kind.to_string()),
                    title: node.title.to_string(),
                    content: node.content.to_string(),
                    file_path: node.file_path.map(|s| s.to_string()),
                    ..Default::default()
                },
            )?;
            id_by_key.insert(node.key, outcome.node.id.clone());
            title_by_key.insert(node.key, outcome.node.title.clone());
        }

        let all_queries = queries();
        let mut hits = 0usize;
        let mut mrr_sum = 0.0f64;
        let mut pack_hits = 0usize;
        let mut misses = Vec::new();
        for q in &all_queries {
            let expected_id = id_by_key.get(q.expected_key).cloned().unwrap_or_default();
            let results = store.hybrid_search(&project.id, &q.query, None, 5)?;
            let rank = results
                .iter()
                .position(|h| h.node.id == expected_id)
                .map(|i| i + 1);
            if let Some(r) = rank {
                hits += 1;
                mrr_sum += 1.0 / r as f64;
            }
            let pack = store.build_context_pack(&project.id, &q.query, 900, &[])?;
            let in_pack = pack.text.contains(&expected_id);
            if in_pack {
                pack_hits += 1;
            }
            if rank != Some(1) || !in_pack {
                misses.push(EvalHit {
                    query: q.query.clone(),
                    language: q.language.to_string(),
                    expected_title: title_by_key
                        .get(q.expected_key)
                        .cloned()
                        .unwrap_or_default(),
                    rank,
                    in_pack,
                });
            }
        }
        let n = all_queries.len() as f64;
        Ok(EvalReport {
            queries: all_queries.len(),
            recall_at_5: hits as f64 / n,
            mrr: mrr_sum / n,
            pack_recall: pack_hits as f64 / n,
            duration_ms: started.elapsed().as_millis(),
            misses,
        })
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilingual_retrieval_meets_baseline() {
        let report = run_builtin_retrieval_eval().unwrap();
        assert_eq!(report.queries, 20);
        eprintln!(
            "eval: recall@5={:.3} mrr={:.3} pack_recall={:.3} misses={}",
            report.recall_at_5,
            report.mrr,
            report.pack_recall,
            report.misses.len()
        );
        assert!(
            report.recall_at_5 >= 0.90,
            "recall@5 too low: {:?}",
            report.misses
        );
        assert!(report.mrr >= 0.70, "mrr too low: {:.3}", report.mrr);
        assert!(
            report.pack_recall >= 0.80,
            "pack recall too low: {:.3}",
            report.pack_recall
        );
    }
}
