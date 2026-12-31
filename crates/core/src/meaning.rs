//! Search by meaning, with a text model that the user chose.
//!
//! Cortex contains no model and downloads none: it has to work on any
//! computer. Who runs a model program, or uses a provider, can name its address
//! and model in the settings; `find_code` and `find_memories` then also find what says the same
//! thing in other words. Without a model, or when it does not answer, both
//! give exactly what the word search gives.
//!
//! This crate has no network code. The program that uses it registers a
//! [`Connect`] function (`cortex-link`).
//!
//! The vectors are derived data in their own file, `meaning.db`. It can be
//! deleted at any time.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};

use crate::code_index::{CodeHit, CodeSymbol, MAX_HITS_PER_FILE, is_test_path};
use crate::embed::{cosine, cosine_query_blob, encode_vec_quantized};
use crate::error::{CortexError, Result};
use crate::model::{NodeKind, SearchHit, status_is_invalid, tags_mark_secret};
use crate::redact::redact_secrets;
use crate::store::Store;
use crate::util::{now_ms, truncate_chars};

pub const ADDRESS_SETTING: &str = "model.address";
pub const NAME_SETTING: &str = "model.name";

/// A program that turns texts into vectors.
pub trait TextModel {
    /// One vector per text, in the same order. `Unavailable` means that nobody
    /// answers; any other error means that these texts were refused.
    fn embed(&self, texts: &[String], patience: Duration) -> Result<Vec<Vec<f32>>>;
}

/// Reach the model `name` at `address`.
pub type Connect = fn(address: &str, name: &str) -> Result<Box<dyn TextModel>>;

static CONNECT: OnceLock<Connect> = OnceLock::new();

/// Called once by each program that is able to reach a model.
pub fn set_connector(connect: Connect) {
    let _ = CONNECT.set(connect);
}

const FILE_NAME: &str = "meaning.db";
/// Texts are cut here: small models read about 512 tokens, and a program that
/// is given more refuses the text or silently drops its end.
const MAX_TEXT_CHARS: usize = 1_200;
const LARGEST_BATCH: usize = 32;
const SMALLEST_BATCH: usize = 4;
/// A question waits until the batch before it is done, so a batch should take
/// clearly less time than `QUERY_PATIENCE`.
const BATCH_TIME: Duration = Duration::from_millis(600);
const QUERY_PATIENCE: Duration = Duration::from_millis(1_500);
const BUILD_PATIENCE: Duration = Duration::from_secs(120);
/// Hits by meaning that take part in one answer.
const NEAR_MAX: usize = 40;
/// Usual constant of reciprocal rank fusion.
const RANK_K: f32 = 60.0;
/// One process builds at a time; a killed one is replaced after this.
const BUILDER_LEASE_MS: i64 = 180_000;
/// Raise it when the text that is sent for an item changes.
const TEXT_FORM: &str = "1";
/// Stored vectors are rounded to one byte per number.
const STORED_ERROR: f32 = 0.01;
/// Pairs of [`PAIRS`] a model has to recognise before its answers are used.
const PAIRS_NEEDED: usize = 12;

/// Question and answer in other words: English, Turkish, across both, code.
/// No answer fits another question.
const PAIRS: [(&str, &str); 16] = [
    (
        "how do I undo the last change",
        "Restore the previous version of a file from its saved copy",
    ),
    (
        "why is the app slow to start",
        "Launch takes four seconds because every plugin loads eagerly",
    ),
    (
        "where are passwords kept",
        "Credentials live in the operating system keychain, never on disk",
    ),
    (
        "which database did we choose",
        "We store everything in SQLite and rejected Postgres",
    ),
    (
        "send a mail when payment fails",
        "fn notify_customer_of_declined_card(invoice: &Invoice)",
    ),
    (
        "remove duplicate entries from a list",
        "def unique(items): return list(dict.fromkeys(items))",
    ),
    (
        "retry a request with growing pauses",
        "async function withExponentialBackoff(call, attempts)",
    ),
    (
        "convert a date to text",
        "fn format_timestamp(seconds: i64) -> String",
    ),
    (
        "ekran karanlıkta gözü yoruyor",
        "Gece kullanımı için koyu tema eklendi",
    ),
    (
        "toplantı ne zaman",
        "Ekip her salı saat 10'da bir araya geliyor",
    ),
    (
        "fatura nasıl iptal edilir",
        "Kesilmiş bir ödeme belgesini geri çekme adımları",
    ),
    (
        "telefonda yazılar taşıyor",
        "Dar ekranlarda metin kutunun dışına çıkıyordu",
    ),
    (
        "yedekler nereye kaydediliyor",
        "Backups are written to the external drive every night",
    ),
    (
        "testler neden kırıldı",
        "The suite fails since the clock is mocked in the wrong time zone",
    ),
    (
        "what language is the interface in",
        "Arayüz Türkçe ve İngilizce olarak sunuluyor",
    ),
    (
        "how many people can log in at once",
        "Aynı anda en fazla elli kullanıcı oturum açabilir",
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Question,
    Document,
}

/// Several model families were trained with a fixed text in front and find
/// less without it. The programs that run them do not add it.
fn framed(model: &str, purpose: Purpose, text: &str) -> String {
    let name = model.to_lowercase();
    let (question, document) = if name.contains("embeddinggemma") {
        ("task: search result | query: ", "title: none | text: ")
    } else if name.contains("qwen3-embedding") {
        (
            "Instruct: Given a question, retrieve the note or code that answers it\nQuery: ",
            "",
        )
    } else if name.contains("e5-") && !name.contains("instruct") {
        ("query: ", "passage: ")
    } else if name.contains("nomic-embed-text") {
        ("search_query: ", "search_document: ")
    } else {
        ("", "")
    };
    let front = match purpose {
        Purpose::Question => question,
        Purpose::Document => document,
    };
    format!("{front}{text}")
}

#[derive(Clone, Copy)]
enum Subject {
    Memory,
    Code,
}

impl Subject {
    fn as_str(self) -> &'static str {
        match self {
            Subject::Memory => "memory",
            Subject::Code => "code",
        }
    }
}

struct Item {
    subject: Subject,
    id: String,
    hash: String,
    text: String,
}

/// What a model achieved on the built-in pairs.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFit {
    /// Pairs that are closer to each other than unrelated texts are.
    pub recognised: usize,
    pub pairs: usize,
    /// A similarity below this one says nothing. Every model has its own.
    pub floor: f32,
    pub dimensions: usize,
}

impl ModelFit {
    pub fn usable(&self) -> bool {
        self.recognised >= PAIRS_NEEDED
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildReport {
    pub total: usize,
    pub added: usize,
    pub removed: usize,
    /// Texts that the model refused; they are found by words only.
    pub refused: usize,
    pub left: usize,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatus {
    pub address: String,
    pub name: String,
    pub connected: bool,
    pub ready: usize,
    pub total: usize,
}

/// The answer of a search and, when the model could not help, why.
pub struct Found<T> {
    pub hits: Vec<T>,
    pub note: Option<String>,
}

struct Link {
    name: String,
    model: Box<dyn TextModel>,
}

impl Link {
    fn embed(&self, purpose: Purpose, texts: &[&str], patience: Duration) -> Result<Vec<Vec<f32>>> {
        let framed: Vec<String> = texts
            .iter()
            .map(|t| framed(&self.name, purpose, t))
            .collect();
        let vectors = self.model.embed(&framed, patience)?;
        let dimensions = vectors.first().map_or(0, Vec::len);
        let sound = vectors.len() == texts.len()
            && dimensions > 0
            && vectors.iter().all(|v| {
                v.len() == dimensions
                    && v.iter().all(|x| x.is_finite())
                    && v.iter().any(|x| *x != 0.0)
            });
        if !sound {
            return Err(CortexError::validation(
                "the model answered with vectors that cannot be used",
            ));
        }
        Ok(vectors)
    }

    fn fit(&self) -> Result<ModelFit> {
        let (questions, answers): (Vec<&str>, Vec<&str>) = PAIRS.iter().copied().unzip();
        let questions = self.embed(Purpose::Question, &questions, BUILD_PATIENCE)?;
        let answers = self.embed(Purpose::Document, &answers, BUILD_PATIENCE)?;
        if questions[0].len() != answers[0].len() {
            return Err(CortexError::validation(
                "the model answered with vectors of different lengths",
            ));
        }
        let mut related = Vec::new();
        let mut unrelated = Vec::new();
        for (i, q) in questions.iter().enumerate() {
            for (j, a) in answers.iter().enumerate() {
                let list = if i == j { &mut related } else { &mut unrelated };
                list.push(cosine(q, a));
            }
        }
        unrelated.sort_by(f32::total_cmp);
        let ordinary = unrelated[unrelated.len() * 95 / 100];
        // Not the closest unrelated pair: one odd pair would then hide half of
        // what the model finds (docs/MEASUREMENTS.md).
        Ok(ModelFit {
            recognised: related.iter().filter(|s| **s > ordinary).count(),
            pairs: PAIRS.len(),
            floor: unrelated[unrelated.len() * 99 / 100] + STORED_ERROR,
            dimensions: questions[0].len(),
        })
    }
}

/// The vectors file, for one model.
struct Vectors {
    conn: Connection,
}

impl Vectors {
    fn open(store: &Store) -> Result<Self> {
        let path = store.paths().root.join(FILE_NAME);
        for suffix in ["", "-wal", "-shm"] {
            let p = store.paths().root.join(format!("{FILE_NAME}{suffix}"));
            if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(CortexError::security(format!(
                    "refusing to open symlinked database file: {}",
                    p.display()
                )));
            }
        }
        let conn = Connection::open(&path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS vectors (
                 project_id TEXT NOT NULL,
                 subject TEXT NOT NULL,
                 item_id TEXT NOT NULL,
                 hash TEXT NOT NULL,
                 vector BLOB,
                 PRIMARY KEY (project_id, subject, item_id)
             );",
        )?;
        #[cfg(unix)]
        let _ = crate::config::restrict_file(&path);
        Ok(Self { conn })
    }

    fn exists(store: &Store) -> bool {
        store.paths().root.join(FILE_NAME).is_file()
    }

    fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// Below this similarity a hit is chance. None while the file belongs to
    /// another model: vectors of two models cannot be compared.
    fn floor_for(&self, model: &str) -> Result<Option<f32>> {
        if self.meta("model")?.as_deref() != Some(identity(model).as_str()) {
            return Ok(None);
        }
        Ok(self.meta("floor")?.and_then(|f| f.parse().ok()))
    }

    fn take_lease(&self, owner: &str) -> Result<bool> {
        let now = now_ms();
        let changed = self.conn.execute(
            "INSERT INTO meta(key, value) VALUES ('builder', ?1 || ' ' || ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value
             WHERE substr(value, 1, instr(value, ' ') - 1) = ?1
                OR CAST(substr(value, instr(value, ' ') + 1) AS INTEGER) < ?3",
            params![owner, now + BUILDER_LEASE_MS, now],
        )?;
        Ok(changed == 1)
    }

    fn drop_lease(&self, owner: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM meta WHERE key = 'builder' AND value LIKE ?1 || ' %'",
            [owner],
        )?;
        Ok(())
    }
}

fn identity(model: &str) -> String {
    format!("{TEXT_FORM} {model}")
}

fn item(subject: Subject, id: String, text: &str) -> Item {
    let (clean, _) = redact_secrets(text);
    let text = truncate_chars(&clean, MAX_TEXT_CHARS);
    Item {
        subject,
        id,
        hash: blake3::hash(text.as_bytes()).to_hex()[..32].to_string(),
        text,
    }
}

impl Store {
    /// Whether the user named a model. It may still be switched off or gone.
    pub fn has_text_model(&self) -> bool {
        !self.setting_string(ADDRESS_SETTING).is_empty()
            && !self.setting_string(NAME_SETTING).is_empty()
    }

    fn text_model(&self) -> Result<Link> {
        let address = self.setting_string(ADDRESS_SETTING);
        let name = self.setting_string(NAME_SETTING);
        if address.is_empty() || name.is_empty() {
            return Err(CortexError::Unavailable(
                "no text model is connected; `cortex model connect` does it".into(),
            ));
        }
        let connect = CONNECT.get().ok_or_else(|| {
            CortexError::Unavailable("this program cannot reach a text model".into())
        })?;
        Ok(Link {
            model: connect(&address, &name)?,
            name,
        })
    }

    /// Ask the model to tell related texts from unrelated ones.
    pub fn test_text_model(&self) -> Result<ModelFit> {
        self.text_model()?.fit()
    }

    /// Check a model and use it from now on. Nothing is saved when it fails.
    pub fn connect_text_model(&self, address: &str, name: &str) -> Result<ModelFit> {
        let (address, name) = (address.trim(), name.trim());
        if address.is_empty() || name.is_empty() {
            return Err(CortexError::invalid("address and model name are required"));
        }
        let connect = CONNECT.get().ok_or_else(|| {
            CortexError::Unavailable("this program cannot reach a text model".into())
        })?;
        let link = Link {
            model: connect(address, name)?,
            name: name.to_string(),
        };
        let fit = link.fit()?;
        if !fit.usable() {
            return Err(unfit(name, &fit));
        }
        self.set_setting_str(ADDRESS_SETTING, address)?;
        self.set_setting_str(NAME_SETTING, name)?;
        Ok(fit)
    }

    /// Save a setting that a person typed. Of the two settings of the text
    /// model the second one connects it, so a wrong one is refused at once.
    pub fn save_setting(&self, key: &str, value: &serde_json::Value) -> Result<serde_json::Value> {
        let typed = value.as_str().map(str::trim);
        let (address, name) = match (key, typed) {
            (ADDRESS_SETTING, Some(v)) => (v.to_string(), self.setting_string(NAME_SETTING)),
            (NAME_SETTING, Some(v)) => (self.setting_string(ADDRESS_SETTING), v.to_string()),
            (_, Some(v)) => return self.set_setting_str(key, v),
            _ => return self.set_setting_auto(key, value),
        };
        if !address.is_empty() && !name.is_empty() {
            self.connect_text_model(&address, &name)?;
        } else if let (false, Some(connect)) = (address.is_empty(), CONNECT.get()) {
            connect(&address, &name)?;
        }
        self.set_setting_auto(key, &typed.unwrap_or_default().into())
    }

    /// Forget the model and everything that was made with it.
    pub fn disconnect_text_model(&self) -> Result<()> {
        self.reset_setting(ADDRESS_SETTING)?;
        self.reset_setting(NAME_SETTING)?;
        for suffix in ["", "-wal", "-shm"] {
            match std::fs::remove_file(self.paths().root.join(format!("{FILE_NAME}{suffix}"))) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn text_model_status(&self, project_id: &str) -> Result<ModelStatus> {
        let name = self.setting_string(NAME_SETTING);
        let (mut ready, mut total) = (0, 0);
        if self.has_text_model() {
            total = self.meaning_items(project_id)?.len();
            if Vectors::exists(self) {
                let vectors = Vectors::open(self)?;
                if vectors.floor_for(&name)?.is_some() {
                    ready = vectors.conn.query_row(
                        "SELECT COUNT(*) FROM vectors WHERE project_id = ?1",
                        [project_id],
                        |r| r.get::<_, i64>(0),
                    )? as usize;
                }
            }
        }
        Ok(ModelStatus {
            address: self.setting_string(ADDRESS_SETTING),
            connected: self.has_text_model(),
            name,
            ready: ready.min(total),
            total,
        })
    }

    /// The memories (or the one with this id) that may be given to the model
    /// and shown: none that is hidden, secret or not reviewed yet.
    fn memory_items(&self, project_id: &str, id: Option<&str>) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        let mut stmt = self.conn().prepare_cached(
            "SELECT id, title, content, status, tags FROM nodes n
             WHERE project_id = ?1 AND valid_from <= ?2 AND (valid_to IS NULL OR valid_to > ?2)
               AND (?3 IS NULL OR id = ?3)
               AND NOT EXISTS (SELECT 1 FROM review_items ri WHERE ri.node_id = n.id AND ri.state <> 'approved')",
        )?;
        let mut rows = stmt.query(params![project_id, now_ms(), id])?;
        while let Some(r) = rows.next()? {
            let (status, tags): (String, String) = (r.get(3)?, r.get(4)?);
            let tags: Vec<String> = serde_json::from_str(&tags).unwrap_or_default();
            if status_is_invalid(&status) || tags_mark_secret(&tags) {
                continue;
            }
            let text = format!("{}\n{}", r.get::<_, String>(1)?, r.get::<_, String>(2)?);
            items.push(item(Subject::Memory, r.get(0)?, &text));
        }
        Ok(items)
    }

    /// Everything that is given to the model.
    fn meaning_items(&self, project_id: &str) -> Result<Vec<Item>> {
        let mut items = self.memory_items(project_id, None)?;
        if self.setting_bool("code.enabled") {
            let mut stmt = self.conn().prepare(
                "SELECT id, file_path, parent, name, kind, substr(preview, 1, 900) FROM code_symbols
                 WHERE project_id = ?1",
            )?;
            let mut rows = stmt.query([project_id])?;
            while let Some(r) = rows.next()? {
                let parent: Option<String> = r.get(2)?;
                let text = format!(
                    "{}\n{} {} {}\n{}",
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(4)?,
                    parent.unwrap_or_default(),
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(5)?
                );
                items.push(item(Subject::Code, r.get(0)?, &text));
            }
        }
        Ok(items)
    }

    /// Bring the vectors of a project up to date, for at most `time`.
    /// `progress` is called after each batch with what is done and to do.
    pub fn build_meaning(
        &self,
        project_id: &str,
        time: Duration,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<BuildReport> {
        let started = Instant::now();
        self.require_project(project_id)?;
        let link = self.text_model()?;
        let vectors = Vectors::open(self)?;
        let owner = crate::ids::new_id("b")?;
        if !vectors.take_lease(&owner)? {
            return Err(CortexError::Unavailable(
                "another Cortex process is already preparing the search by meaning".into(),
            ));
        }
        let result = self.build_with(&link, &vectors, &owner, project_id, |done, all| {
            progress(done, all);
            started.elapsed() < time
        });
        vectors.drop_lease(&owner)?;
        result
    }

    fn build_with(
        &self,
        link: &Link,
        vectors: &Vectors,
        owner: &str,
        project_id: &str,
        mut go_on: impl FnMut(usize, usize) -> bool,
    ) -> Result<BuildReport> {
        if vectors.floor_for(&link.name)?.is_none() {
            let fit = link.fit()?;
            if !fit.usable() {
                return Err(unfit(&link.name, &fit));
            }
            let tx = vectors.conn.unchecked_transaction()?;
            tx.execute("DELETE FROM vectors", [])?;
            vectors.set_meta("model", &identity(&link.name))?;
            vectors.set_meta("floor", &fit.floor.to_string())?;
            tx.commit()?;
        }
        let items = self.meaning_items(project_id)?;
        let mut old: HashMap<(String, String), String> = HashMap::new();
        {
            let mut stmt = vectors
                .conn
                .prepare("SELECT subject, item_id, hash FROM vectors WHERE project_id = ?1")?;
            let mut rows = stmt.query([project_id])?;
            while let Some(r) = rows.next()? {
                old.insert((r.get(0)?, r.get(1)?), r.get(2)?);
            }
        }
        let mut report = BuildReport {
            total: items.len(),
            ..Default::default()
        };
        let mut todo = Vec::new();
        for i in &items {
            let known = old.remove(&(i.subject.as_str().to_string(), i.id.clone()));
            if known.as_deref() != Some(i.hash.as_str()) {
                todo.push(i);
            }
        }
        {
            let tx = vectors.conn.unchecked_transaction()?;
            for (subject, id) in old.keys() {
                report.removed += tx.execute(
                    "DELETE FROM vectors WHERE project_id = ?1 AND subject = ?2 AND item_id = ?3",
                    params![project_id, subject, id],
                )?;
            }
            tx.commit()?;
        }
        let mut done = 0;
        let mut size = SMALLEST_BATCH;
        while done < todo.len() {
            if !go_on(done, todo.len()) || !vectors.take_lease(owner)? {
                break;
            }
            let batch = &todo[done..todo.len().min(done + size)];
            let asked = Instant::now();
            let made = embed_batch(link, batch)?;
            size = next_batch(size, asked.elapsed());
            let tx = vectors.conn.unchecked_transaction()?;
            for (i, vector) in batch.iter().zip(&made) {
                tx.execute(
                    "INSERT INTO vectors(project_id, subject, item_id, hash, vector)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(project_id, subject, item_id)
                     DO UPDATE SET hash = excluded.hash, vector = excluded.vector",
                    params![
                        project_id,
                        i.subject.as_str(),
                        i.id,
                        i.hash,
                        vector.as_deref().map(encode_vec_quantized)
                    ],
                )?;
            }
            tx.commit()?;
            let refused = made.iter().filter(|v| v.is_none()).count();
            report.refused += refused;
            report.added += made.len() - refused;
            done += batch.len();
        }
        report.left = todo.len() - done;
        Ok(report)
    }

    /// A deleted memory must not live on as a vector.
    pub(crate) fn forget_meaning(&self, project_id: &str, node_id: &str) -> Result<()> {
        if Vectors::exists(self) {
            Vectors::open(self)?.conn.execute(
                "DELETE FROM vectors WHERE project_id = ?1 AND subject = 'memory' AND item_id = ?2",
                [project_id, node_id],
            )?;
        }
        Ok(())
    }

    /// Items whose meaning is near the question, best first.
    fn near(
        &self,
        project_id: &str,
        subject: Subject,
        question: &str,
    ) -> Result<Vec<(String, f32)>> {
        let link = self.text_model()?;
        let not_ready =
            || CortexError::Unavailable("not prepared yet; `cortex model build` does it".into());
        if !Vectors::exists(self) {
            return Err(not_ready());
        }
        let vectors = Vectors::open(self)?;
        let floor = vectors.floor_for(&link.name)?.ok_or_else(not_ready)?;
        let (clean, _) = redact_secrets(question);
        let query = link
            .embed(Purpose::Question, &[&clean], QUERY_PATIENCE)?
            .remove(0);
        let mut stmt = vectors.conn.prepare(
            "SELECT item_id, vector FROM vectors
             WHERE project_id = ?1 AND subject = ?2 AND vector IS NOT NULL",
        )?;
        let mut rows = stmt.query([project_id, subject.as_str()])?;
        let mut near: Vec<(String, f32)> = Vec::new();
        let mut any = false;
        while let Some(r) = rows.next()? {
            any = true;
            let blob = r.get_ref(1)?.as_blob().unwrap_or_default();
            if let Some(s) = cosine_query_blob(&query, blob, query.len())
                && s > floor
            {
                near.push((r.get(0)?, s));
            }
        }
        if !any {
            return Err(not_ready());
        }
        near.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(near)
    }

    /// `search_code`, and with a connected model also by meaning. A single
    /// name is looked up as typed.
    pub fn find_code(
        &self,
        project_id: &str,
        query: &str,
        kind: Option<&str>,
        path_prefix: Option<&str>,
        limit: usize,
    ) -> Result<Found<CodeHit>> {
        let is_question = crate::code_names::PromptWords::new(query).is_some();
        if !self.has_text_model() || !is_question {
            let hits = self.search_code(project_id, query, kind, path_prefix, limit)?;
            return Ok(Found { hits, note: None });
        }
        let limit = limit.clamp(1, 30);
        let mut hits = self.search_code(project_id, query, kind, path_prefix, 30)?;
        let near = match self.near(project_id, Subject::Code, query) {
            Ok(near) => near,
            Err(e) => {
                hits.truncate(limit);
                return Ok(words_only(hits, &e));
            }
        };
        let kind = kind.map(str::trim).filter(|k| !k.is_empty());
        let path = path_prefix.map(crate::code_index::index_path);
        let wants_tests = query.to_lowercase().contains("test");
        let known: HashSet<String> = hits.iter().map(|h| h.symbol.id.clone()).collect();
        let mut ranks: HashMap<String, f32> = HashMap::new();
        for (rank, hit) in hits.iter().enumerate() {
            ranks.insert(hit.symbol.id.clone(), rank_score(rank));
        }
        let mut taken = 0;
        for (id, _) in near {
            if taken == NEAR_MAX {
                break;
            }
            if !known.contains(&id) {
                // Gone since the last build, or outside what was asked for.
                let Some(hit) = self.code_hit(project_id, &id)? else {
                    continue;
                };
                let s = &hit.symbol;
                let in_path = path.as_deref().is_none_or(|p| {
                    s.file_path == p
                        || s.file_path
                            .strip_prefix(p)
                            .is_some_and(|rest| rest.starts_with('/'))
                });
                let is_test = s.parent.as_deref() == Some("tests") || is_test_path(&s.file_path);
                if !in_path || kind.is_some_and(|k| k != s.kind) || is_test && !wants_tests {
                    continue;
                }
                hits.push(hit);
            }
            *ranks.entry(id).or_default() += rank_score(taken);
            taken += 1;
        }
        // A name written out in the question stays in front.
        let named = crate::code_names::identifiers(query);
        for hit in &mut hits {
            hit.score = ranks.get(&hit.symbol.id).copied().unwrap_or(0.0);
            if named.contains(&hit.symbol.name.as_str()) {
                hit.score += 1.0;
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.symbol.file_path.cmp(&b.symbol.file_path))
                .then_with(|| a.symbol.start_line.cmp(&b.symbol.start_line))
        });
        let mut per_file: HashMap<String, usize> = HashMap::new();
        let mut per_name: HashMap<String, usize> = HashMap::new();
        hits.retain(|h| {
            let same_name = per_name.entry(h.symbol.name.clone()).or_default();
            *same_name += 1;
            if *same_name > 2 {
                return false;
            }
            let in_file = per_file.entry(h.symbol.file_path.clone()).or_default();
            if path.is_none() && *in_file >= MAX_HITS_PER_FILE {
                return false;
            }
            *in_file += 1;
            true
        });
        hits.truncate(limit);
        self.mark_changed_files(project_id, &mut hits)?;
        Ok(Found { hits, note: None })
    }

    fn code_hit(&self, project_id: &str, symbol_id: &str) -> Result<Option<CodeHit>> {
        Ok(self
            .conn()
            .prepare_cached(
                "SELECT s.id, s.file_path, s.name, s.kind, s.parent, s.start_line, s.end_line,
                        s.signature, s.tokens, s.snippet_hash, f.sha, f.tokens
                 FROM code_symbols s JOIN code_files f ON f.project_id = s.project_id AND f.path = s.file_path
                 WHERE s.project_id = ?1 AND s.id = ?2",
            )?
            .query_row([project_id, symbol_id], |r| {
                Ok(CodeHit {
                    symbol: CodeSymbol {
                        id: r.get(0)?,
                        file_path: r.get(1)?,
                        name: r.get(2)?,
                        kind: r.get(3)?,
                        parent: r.get(4)?,
                        start_line: r.get::<_, i64>(5)? as u32,
                        end_line: r.get::<_, i64>(6)? as u32,
                        signature: r.get(7)?,
                        tokens: r.get(8)?,
                        snippet_hash: r.get(9)?,
                    },
                    score: 0.0,
                    file_sha: r.get(10)?,
                    file_tokens: r.get(11)?,
                    changed: false,
                    why: None,
                })
            })
            .optional()?)
    }

    /// `hybrid_search`, and with a connected model also by meaning.
    pub fn find_memories(
        &self,
        project_id: &str,
        query: &str,
        kind: Option<NodeKind>,
        limit: usize,
    ) -> Result<Found<SearchHit>> {
        if !self.has_text_model() {
            let hits = self.hybrid_search(project_id, query, kind, limit)?;
            return Ok(Found { hits, note: None });
        }
        let limit = limit.max(1);
        let mut hits = self.hybrid_search(project_id, query, kind, limit.max(NEAR_MAX))?;
        let near = match self.near(project_id, Subject::Memory, query) {
            Ok(near) => near,
            Err(e) => {
                hits.truncate(limit);
                return Ok(words_only(hits, &e));
            }
        };
        let mut ranks: HashMap<String, f32> = HashMap::new();
        for (rank, hit) in hits.iter().enumerate() {
            ranks.insert(hit.node.id.clone(), rank_score(rank));
        }
        let mut taken = 0;
        for (id, similarity) in near {
            if taken == NEAR_MAX {
                break;
            }
            if let Some(hit) = hits.iter_mut().find(|h| h.node.id == id) {
                hit.semantic = similarity;
            } else {
                // Hidden or deleted since the last build.
                if self.memory_items(project_id, Some(&id))?.is_empty() {
                    continue;
                }
                let node = self.get_node_scoped(project_id, &id)?;
                if kind.is_some_and(|k| k != node.kind) {
                    continue;
                }
                let stale = self.node_is_stale(project_id, &node)?;
                hits.push(SearchHit {
                    node,
                    score: similarity,
                    lexical: 0.0,
                    semantic: similarity,
                    stale,
                });
            }
            *ranks.entry(id).or_default() += rank_score(taken);
            taken += 1;
        }
        hits.sort_by(|a, b| {
            let rank = |h: &SearchHit| ranks.get(&h.node.id).copied().unwrap_or(0.0);
            rank(b)
                .total_cmp(&rank(a))
                .then_with(|| a.node.id.cmp(&b.node.id))
        });
        hits.truncate(limit);
        Ok(Found { hits, note: None })
    }

    fn node_is_stale(&self, project_id: &str, node: &crate::model::Node) -> Result<Option<bool>> {
        let (Some(path), Some(stored)) = (&node.file_path, &node.file_fingerprint) else {
            return Ok(None);
        };
        let root = self.require_project(project_id)?.root_path;
        Ok(self
            .linked_file_changed(root.as_deref(), path, stored)
            .then_some(true))
    }
}

fn rank_score(rank: usize) -> f32 {
    1.0 / (RANK_K + 1.0 + rank as f32)
}

fn words_only<T>(hits: Vec<T>, e: &CortexError) -> Found<T> {
    let reason = crate::util::collapse_ws(&e.to_string());
    let note = format!(
        "searched by words only; text model: {}",
        truncate_chars(&reason, 200)
    );
    Found {
        hits,
        note: Some(note),
    }
}

fn unfit(name: &str, fit: &ModelFit) -> CortexError {
    CortexError::validation(format!(
        "'{name}' tells only {} of {} related texts from unrelated ones ({PAIRS_NEEDED} needed); \
         choose a text embedding model, for Turkish a multilingual one",
        fit.recognised, fit.pairs
    ))
}

/// Small batches where the model is slow, as without a graphics card.
fn next_batch(size: usize, took: Duration) -> usize {
    if took > BATCH_TIME {
        (size / 2).max(SMALLEST_BATCH)
    } else if took < BATCH_TIME / 3 {
        (size * 2).min(LARGEST_BATCH)
    } else {
        size
    }
}

/// One vector per item; None for a text that the model refuses. A program that
/// does not answer ends the build instead.
fn embed_batch(link: &Link, batch: &[&Item]) -> Result<Vec<Option<Vec<f32>>>> {
    let texts: Vec<&str> = batch.iter().map(|i| i.text.as_str()).collect();
    match link.embed(Purpose::Document, &texts, BUILD_PATIENCE) {
        Ok(vectors) => Ok(vectors.into_iter().map(Some).collect()),
        Err(e @ CortexError::Unavailable(_)) => Err(e),
        Err(_) => {
            let mut made = Vec::with_capacity(texts.len());
            for text in texts {
                made.push(
                    match link.embed(Purpose::Document, &[text], BUILD_PATIENCE) {
                        Ok(mut v) => v.pop(),
                        Err(e @ CortexError::Unavailable(_)) => return Err(e),
                        Err(_) => None,
                    },
                );
            }
            if batch.len() > 1 && made.iter().all(Option::is_none) {
                return Err(CortexError::validation(
                    "the model refuses every text; is it a text embedding model?",
                ));
            }
            Ok(made)
        }
    }
}

#[cfg(test)]
#[path = "meaning_tests.rs"]
mod tests;
