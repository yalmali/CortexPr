//! Tauri command surface for the Cortex GUI. Every command is a thin, validated
//! wrapper around `cortex-core`; there is no arbitrary shell/file command. The
//! only network operation is the explicit, user-confirmed Extension Hub install
//! of a pinned DeskDive release (fixed HTTPS URL, verified size + SHA-256).
//!
//! All store/file operations run on Tauri's blocking thread pool via
//! `spawn_blocking`, so the webview thread never freezes during big checkpoints,
//! hygiene scans or graph loads.

use std::sync::{Arc, Mutex};

use cortex_core::api::{
    Boot, GraphData, NodeDetail, Overview, SearchLite, boot as core_boot, graph_data_with_code,
    node_detail as core_node_detail, overview as core_overview, search_lite,
};
use cortex_core::checkpoint::{CheckpointInfo, RollbackOutcome, Verification};
use cortex_core::code_index::{
    CodeBlock, CodeEditInput, CodeEditReport, CodeHit, CodeIndexReport, CodeIndexStats,
};
use cortex_core::config::CorePaths;
use cortex_core::context::{ContextPack, ContextPackOptions};
use cortex_core::demo::seed_demo as core_seed_demo;
use cortex_core::extensions::{ExtensionActionReport, ExtensionInfo};
use cortex_core::hygiene::{CleanOutcome, HygieneReport};
use cortex_core::integrations::{
    ApplyOutcome, IntegrationInfo, IntegrationPaths, IntegrationPreview, SKILL_MD,
    integration_apply as core_integration_apply, integration_infos,
    integration_preview as core_integration_preview, integration_revoke as core_integration_revoke,
};
use cortex_core::model::{Node, NodeKind, Project, RememberInput, RememberOutcome, SearchHit};
use cortex_core::review::ReviewItem;
use cortex_core::rolling::{
    RollAppendReport, RollChunkInput, RollCompactReport, RollDecision, RollDecisionInput,
    RollExpandReport, RollRebaseReport, RollRenderReport, RollResetReport, RollStreamSummary,
};
use cortex_core::savings::SavingsSummary;
use cortex_core::settings::SettingItem;
use cortex_core::skills::{
    SkillCategoryNode, SkillHit, SkillMutationReport, SkillRecord, SkillStats, SkillSyncReport,
};
use cortex_core::store::{StorageOptimizeReport, Store};
use cortex_link::settings;
use tauri::State;

struct AppState {
    store: Arc<Mutex<Store>>,
}

/// Run a blocking store operation off the webview/main thread and record a
/// content-free diagnostics counter (surface=gui, name=command).
async fn run_store_named<T, F>(
    state: State<'_, AppState>,
    name: &'static str,
    f: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Store) -> Result<T, String> + Send + 'static,
{
    let store = state.store.clone();
    offload(move || {
        let guard = store
            .lock()
            .map_err(|_| "internal state lock was poisoned".to_string())?;
        let started = std::time::Instant::now();
        let result = f(&guard);
        let ms = started.elapsed().as_millis().min(i64::MAX as u128) as u64;
        match &result {
            Ok(_) => cortex_core::diag::record(&guard, "gui", name, "", "ok", "", ms),
            Err(err) => cortex_core::diag::record(
                &guard,
                "gui",
                name,
                "",
                "error",
                cortex_core::diag::error_kind_text(err),
                ms,
            ),
        }
        result
    })
    .await
}

/// Run arbitrary blocking work (file I/O, integrations) off the webview thread.
async fn offload<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("background task failed: {e}"))?
}

/// Offloaded work without shared AppState: record a diagnostics counter using
/// a short-lived connection after the task finishes.
async fn offload_named<T, F>(name: &'static str, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let started = std::time::Instant::now();
    let result = offload(f).await;
    let ms = started.elapsed().as_millis().min(i64::MAX as u128) as u64;
    let (outcome, kind) = match &result {
        Ok(_) => ("ok", ""),
        Err(err) => ("error", cortex_core::diag::error_kind_text(err)),
    };
    if let Ok(store) = Store::open(&CorePaths::from_env()) {
        cortex_core::diag::record(&store, "gui", name, "", outcome, kind, ms);
    }
    result
}

/// Bring the code index up to date before a read. When that fails (a moved
/// folder, a busy database) the saved index is still worth showing; only an
/// empty one makes it an error.
fn refresh_code(store: &Store, project: &str) -> Result<(), String> {
    match store.auto_refresh_code(project) {
        Err(e) if store.code_stats(project).map_or(true, |s| s.files == 0) => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[tauri::command]
async fn bootstrap(state: State<'_, AppState>) -> Result<Boot, String> {
    run_store_named(state, "bootstrap", |store| {
        core_boot(store, env!("CARGO_PKG_VERSION")).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn open_project(state: State<'_, AppState>, path: String) -> Result<Project, String> {
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() {
        return Err("Please enter a folder path.".into());
    }
    if trimmed.len() > 4096 {
        return Err("Folder path is too long.".into());
    }
    run_store_named(state, "open_project", move |store| {
        let home = trimmed
            .strip_prefix('~')
            .filter(|rest| rest.is_empty() || rest.starts_with(std::path::is_separator));
        let expanded = if let Some(rest) = home {
            cortex_core::config::home_dir().join(rest.trim_start_matches(std::path::is_separator))
        } else {
            std::path::PathBuf::from(&trimmed)
        };
        let project = store
            .ensure_project_at(&expanded)
            .map_err(|e| e.to_string())?;
        store
            .touch_project(&project.id)
            .map_err(|e| e.to_string())?;
        store
            .require_project(&project.id)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn seed_demo(state: State<'_, AppState>) -> Result<Project, String> {
    run_store_named(state, "seed_demo", |store| {
        core_seed_demo(store).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn overview(state: State<'_, AppState>, project: String) -> Result<Overview, String> {
    run_store_named(state, "overview", move |store| {
        core_overview(store, &project).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn graph(
    state: State<'_, AppState>,
    project: String,
    include_code: Option<bool>,
) -> Result<GraphData, String> {
    run_store_named(state, "graph", move |store| {
        graph_data_with_code(store, &project, include_code.unwrap_or(true))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn node_detail(
    state: State<'_, AppState>,
    project: String,
    id: String,
) -> Result<NodeDetail, String> {
    run_store_named(state, "node_detail", move |store| {
        core_node_detail(store, &project, &id).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn search(
    state: State<'_, AppState>,
    project: String,
    query: String,
    kind: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<SearchLite>, String> {
    run_store_named(state, "search", move |store| {
        let kind = match kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(k) => Some(NodeKind::parse(k).map_err(|e| e.to_string())?),
            None => None,
        };
        search_lite(
            store,
            &project,
            &query,
            kind,
            limit.unwrap_or(10).clamp(1, 30) as usize,
        )
        .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn search_hits(
    state: State<'_, AppState>,
    project: String,
    query: String,
    limit: Option<u32>,
) -> Result<Vec<SearchHit>, String> {
    run_store_named(state, "search_hits", move |store| {
        store
            .find_memories(
                &project,
                &query,
                None,
                limit.unwrap_or(8).clamp(1, 30) as usize,
            )
            .map(|found| found.hits)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn remember(
    state: State<'_, AppState>,
    project: String,
    input: RememberInput,
) -> Result<RememberOutcome, String> {
    run_store_named(state, "remember", move |store| {
        store.remember(&project, input).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
async fn update_node(
    state: State<'_, AppState>,
    project: String,
    id: String,
    title: Option<String>,
    content: Option<String>,
    status: Option<String>,
    confidence: Option<f64>,
    tags: Option<Vec<String>>,
) -> Result<Node, String> {
    run_store_named(state, "update_node", move |store| {
        store
            .update_node(
                &project,
                &id,
                title.as_deref(),
                content.as_deref(),
                status.as_deref(),
                confidence,
                tags,
            )
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn delete_node(
    state: State<'_, AppState>,
    project: String,
    id: String,
) -> Result<bool, String> {
    run_store_named(state, "delete_node", move |store| {
        store
            .delete_node(&project, &id)
            .map_err(|e| e.to_string())?;
        Ok(true)
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn context_preview(
    state: State<'_, AppState>,
    project: String,
    task: String,
    budget: u32,
    files: Option<Vec<String>>,
) -> Result<ContextPack, String> {
    run_store_named(state, "context_preview", move |store| {
        let files = files.unwrap_or_default();
        let opts = ContextPackOptions {
            record: false,
            include_code: true,
            include_skills: true,
            explain: true,
        };
        store
            .build_context_pack_with(&project, &task, budget as usize, &files, &opts)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn context_history(
    state: State<'_, AppState>,
    project: String,
    limit: Option<u32>,
) -> Result<Vec<serde_json::Value>, String> {
    run_store_named(state, "context_history", move |store| {
        store
            .list_context_packs(&project, limit.unwrap_or(8).clamp(1, 50) as usize)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn checkpoints(
    state: State<'_, AppState>,
    project: String,
    limit: Option<u32>,
) -> Result<Vec<CheckpointInfo>, String> {
    run_store_named(state, "checkpoints", move |store| {
        store
            .list_checkpoints(&project, limit.unwrap_or(20).clamp(1, 100) as usize)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn create_checkpoint(
    state: State<'_, AppState>,
    project: String,
    label: Option<String>,
) -> Result<CheckpointInfo, String> {
    run_store_named(state, "create_checkpoint", move |store| {
        store
            .create_checkpoint(&project, label.as_deref(), "manual")
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn rollback_checkpoint(
    state: State<'_, AppState>,
    project: String,
    checkpoint_id: String,
    remove_created: Option<bool>,
) -> Result<RollbackOutcome, String> {
    run_store_named(state, "rollback_checkpoint", move |store| {
        store
            .rollback_checkpoint(&project, &checkpoint_id, remove_created.unwrap_or(true))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn verifications(
    state: State<'_, AppState>,
    project: String,
    limit: Option<u32>,
) -> Result<Vec<Verification>, String> {
    run_store_named(state, "verifications", move |store| {
        store
            .list_verifications(&project, limit.unwrap_or(20).clamp(1, 100) as usize)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn hygiene_scan(
    state: State<'_, AppState>,
    project: String,
) -> Result<HygieneReport, String> {
    run_store_named(state, "hygiene_scan", move |store| {
        store.hygiene_scan(&project).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn hygiene_clean(
    state: State<'_, AppState>,
    project: String,
) -> Result<CleanOutcome, String> {
    run_store_named(state, "hygiene_clean", move |store| {
        store
            .hygiene_clean_junk(&project)
            .map_err(|e| e.to_string())
    })
    .await
}

/// Resolve the optional GUI project id to its registered workspace root so
/// `cortex integrate` also updates the project's managed instruction block.
/// An explicit id must resolve to an existing directory; never fall back to
/// global host config when a project was requested.
fn project_root_for_id(project: Option<&str>) -> Result<Option<std::path::PathBuf>, String> {
    let Some(raw) = project else {
        return Ok(None);
    };
    let pid = raw.trim();
    if pid.is_empty() {
        return Err("invalid project id: project id is empty".into());
    }
    let store = Store::open(&CorePaths::from_env())
        .map_err(|e| format!("cannot open Cortex store: {e}"))?;
    let found = store.require_project(pid).map_err(|e| e.to_string())?;
    let root = found
        .root_path
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("project {pid} has no workspace root"))?;
    let path = std::path::PathBuf::from(root);
    let canonical = cortex_core::config::canonicalize_path(&path)
        .map_err(|e| format!("project root {} is unavailable: {e}", path.display()))?;
    if !canonical.is_dir() {
        return Err(format!(
            "project root {} is not a directory",
            canonical.display()
        ));
    }
    Ok(Some(canonical))
}

fn integration_paths_for(project: Option<&str>) -> Result<IntegrationPaths, String> {
    let mut paths = IntegrationPaths::from_env();
    if let Some(root) = project_root_for_id(project)? {
        paths.project_root = Some(root);
    }
    Ok(paths)
}

#[tauri::command]
async fn integrations(project: Option<String>) -> Result<Vec<IntegrationInfo>, String> {
    offload_named("integrations", move || {
        let paths = integration_paths_for(project.as_deref())?;
        Ok(integration_infos(&paths))
    })
    .await
}

#[tauri::command]
async fn integration_preview(
    target: String,
    project: Option<String>,
) -> Result<IntegrationPreview, String> {
    offload_named("integration_preview", move || {
        let paths = integration_paths_for(project.as_deref())?;
        core_integration_preview(&paths, &target).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn integration_apply(
    target: String,
    project: Option<String>,
) -> Result<ApplyOutcome, String> {
    offload_named("integration_apply", move || {
        let paths = integration_paths_for(project.as_deref())?;
        core_integration_apply(&paths, &target).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn integration_revoke(
    target: String,
    project: Option<String>,
) -> Result<ApplyOutcome, String> {
    offload_named("integration_revoke", move || {
        let paths = integration_paths_for(project.as_deref())?;
        core_integration_revoke(&paths, &target).map_err(|e| e.to_string())
    })
    .await
}

// ---------------------------------------------------------------------
// Phase 3: settings, skills, code brain, savings, extensions
// ---------------------------------------------------------------------

#[tauri::command]
async fn settings_list(state: State<'_, AppState>) -> Result<Vec<SettingItem>, String> {
    run_store_named(state, "settings_list", |store| {
        settings::list(store).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn settings_set(
    state: State<'_, AppState>,
    key: String,
    value: serde_json::Value,
) -> Result<Vec<SettingItem>, String> {
    let is_model = key.starts_with("model.");
    let save = move |store: &Store| settings::save(store, &key, &value).map_err(|e| e.to_string());
    if !is_model {
        return run_store_named(state, "settings_set", save).await;
    }
    // Asking a model can take long; the rest of the app must not wait for it.
    offload_named("settings_set", move || {
        let store = Store::open(&CorePaths::from_env()).map_err(|e| e.to_string())?;
        save(&store)
    })
    .await
}

#[tauri::command]
async fn settings_reset(
    state: State<'_, AppState>,
    key: String,
) -> Result<Vec<SettingItem>, String> {
    run_store_named(state, "settings_reset", move |store| {
        settings::reset(store, &key).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skills_stats(state: State<'_, AppState>) -> Result<SkillStats, String> {
    run_store_named(state, "skills_stats", |store| {
        store.skill_stats().map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skills_tree(state: State<'_, AppState>) -> Result<Vec<SkillCategoryNode>, String> {
    run_store_named(state, "skills_tree", |store| {
        store.skill_tree().map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skills_list(
    state: State<'_, AppState>,
    query: Option<String>,
    category: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<SkillHit>, String> {
    run_store_named(state, "skills_list", move |store| {
        store
            .search_skills_all(
                query.as_deref().unwrap_or(""),
                category.as_deref(),
                limit.unwrap_or(100).clamp(1, 200) as usize,
            )
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skills_sync(
    state: State<'_, AppState>,
    project: Option<String>,
) -> Result<SkillSyncReport, String> {
    run_store_named(state, "skills_sync", move |store| {
        let root = match project.filter(|p| !p.trim().is_empty()) {
            Some(pid) => store
                .require_project(&pid)
                .map_err(|e| e.to_string())?
                .root_path
                .map(std::path::PathBuf::from),
            None => None,
        };
        store
            .sync_skills(root.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skills_set_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<SkillRecord, String> {
    run_store_named(state, "skills_set_enabled", move |store| {
        store
            .set_skill_enabled(&id, enabled)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skills_set_category(
    state: State<'_, AppState>,
    id: String,
    category: String,
) -> Result<SkillRecord, String> {
    run_store_named(state, "skills_set_category", move |store| {
        store
            .set_skill_category(&id, &category)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skills_adopt(
    state: State<'_, AppState>,
    scope: String,
) -> Result<SkillMutationReport, String> {
    run_store_named(state, "skills_adopt", move |store| {
        store.adopt_skills(&scope).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skills_restore(
    state: State<'_, AppState>,
    ids: Option<Vec<String>>,
) -> Result<SkillMutationReport, String> {
    run_store_named(state, "skills_restore", move |store| {
        store
            .restore_skills(ids.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skills_load(state: State<'_, AppState>, id: String) -> Result<serde_json::Value, String> {
    run_store_named(state, "skills_load", move |store| {
        let (skill, body) = store.load_skill_body(&id).map_err(|e| e.to_string())?;
        Ok(serde_json::json!({ "skill": skill, "body": body }))
    })
    .await
}

#[tauri::command]
async fn code_index(
    state: State<'_, AppState>,
    project: String,
) -> Result<CodeIndexReport, String> {
    run_store_named(state, "code_index", move |store| {
        store.index_code(&project).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn code_stats(state: State<'_, AppState>, project: String) -> Result<CodeIndexStats, String> {
    run_store_named(state, "code_stats", move |store| {
        store.code_stats(&project).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn code_search(
    state: State<'_, AppState>,
    project: String,
    query: String,
    kind: Option<String>,
    path: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<CodeHit>, String> {
    run_store_named(state, "code_search", move |store| {
        refresh_code(store, &project)?;
        store
            .find_code(
                &project,
                &query,
                kind.as_deref(),
                path.as_deref(),
                limit.unwrap_or(12).clamp(1, 30) as usize,
            )
            .map(|found| found.hits)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn code_outline(
    state: State<'_, AppState>,
    project: String,
    path: Option<String>,
    limit: Option<u32>,
) -> Result<String, String> {
    run_store_named(state, "code_outline", move |store| {
        refresh_code(store, &project)?;
        store
            .code_outline(
                &project,
                path.as_deref(),
                limit.unwrap_or(60).clamp(1, 400) as usize,
            )
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn code_read(
    state: State<'_, AppState>,
    project: String,
    id: Option<String>,
    file: Option<String>,
    start_line: Option<u32>,
    end_line: Option<u32>,
) -> Result<CodeBlock, String> {
    run_store_named(state, "code_read", move |store| {
        if let Some(id) = id.filter(|s| !s.trim().is_empty()) {
            store
                .read_code_symbol(&project, &id)
                .map_err(|e| e.to_string())
        } else if let Some(file) = file.filter(|s| !s.trim().is_empty()) {
            store
                .read_code_lines(&project, &file, start_line, end_line)
                .map_err(|e| e.to_string())
        } else {
            Err("Provide a symbol id or a file path.".into())
        }
    })
    .await
}

#[tauri::command]
async fn code_refs(
    state: State<'_, AppState>,
    project: String,
    ident: String,
    limit: Option<u32>,
) -> Result<String, String> {
    run_store_named(state, "code_refs", move |store| {
        refresh_code(store, &project)?;
        store
            .code_references(&project, &ident, limit.unwrap_or(40).clamp(1, 120) as usize)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn code_edit(
    state: State<'_, AppState>,
    project: String,
    edits: Vec<CodeEditInput>,
) -> Result<CodeEditReport, String> {
    run_store_named(state, "code_edit", move |store| {
        store.edit_code(&project, &edits).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn savings_summary(
    state: State<'_, AppState>,
    project: String,
    limit: Option<u32>,
) -> Result<SavingsSummary, String> {
    run_store_named(state, "savings_summary", move |store| {
        store
            .savings_summary(&project, limit.unwrap_or(12).clamp(1, 50) as usize)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn savings_reset(state: State<'_, AppState>, project: String) -> Result<usize, String> {
    run_store_named(state, "savings_reset", move |store| {
        store.reset_savings(&project).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn extensions_list(state: State<'_, AppState>) -> Result<Vec<ExtensionInfo>, String> {
    run_store_named(state, "extensions_list", |store| {
        store.list_extensions().map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn extension_install_plan(state: State<'_, AppState>, id: String) -> Result<String, String> {
    run_store_named(state, "extension_install_plan", move |store| {
        store.extension_install_plan(&id).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn extension_add(
    state: State<'_, AppState>,
    id: String,
    name: String,
    description: String,
    source_url: String,
    mcp_entry: serde_json::Value,
) -> Result<ExtensionInfo, String> {
    run_store_named(state, "extension_add", move |store| {
        store
            .add_custom_extension(&id, &name, &description, &source_url, &mcp_entry)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn extension_set_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<ExtensionInfo, String> {
    run_store_named(state, "extension_set_enabled", move |store| {
        store
            .set_extension_enabled(&id, enabled)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn extension_remove(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    run_store_named(state, "extension_remove", move |store| {
        store
            .remove_custom_extension(&id)
            .map_err(|e| e.to_string())
    })
    .await
}

// Long extension operations (downloads, version probes, config merges) use
// their own short-lived SQLite connection instead of the shared AppState mutex,
// so the rest of the GUI stays responsive while they run.
fn with_isolated_store<T, F>(f: F) -> Result<T, String>
where
    F: FnOnce(&Store) -> Result<T, String>,
{
    let store = Store::open(&CorePaths::from_env()).map_err(|e| e.to_string())?;
    f(&store)
}

#[tauri::command]
async fn extension_install(
    _state: State<'_, AppState>,
    id: String,
) -> Result<ExtensionActionReport, String> {
    offload_named("extension_install", move || {
        with_isolated_store(|store| store.extension_install(&id).map_err(|e| e.to_string()))
    })
    .await
}

#[tauri::command]
async fn extension_integrate(
    _state: State<'_, AppState>,
    id: String,
) -> Result<ExtensionActionReport, String> {
    offload_named("extension_integrate", move || {
        with_isolated_store(|store| {
            let paths = IntegrationPaths::from_env();
            store
                .extension_integrate(&paths, &id)
                .map_err(|e| e.to_string())
        })
    })
    .await
}

#[tauri::command]
async fn extension_unintegrate(
    _state: State<'_, AppState>,
    id: String,
) -> Result<ExtensionActionReport, String> {
    offload_named("extension_unintegrate", move || {
        with_isolated_store(|store| {
            let paths = IntegrationPaths::from_env();
            store
                .extension_remove_integration(&paths, &id)
                .map_err(|e| e.to_string())
        })
    })
    .await
}

// ---------------------------------------------------------------------
// Rolling context (append-only incremental compaction)
// ---------------------------------------------------------------------

#[tauri::command]
async fn roll_list(
    state: State<'_, AppState>,
    project: String,
) -> Result<Vec<RollStreamSummary>, String> {
    run_store_named(state, "roll_list", move |store| {
        store.roll_list(&project).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn roll_status(
    state: State<'_, AppState>,
    project: String,
    stream: String,
) -> Result<RollStreamSummary, String> {
    run_store_named(state, "roll_status", move |store| {
        store
            .roll_status(&project, &stream)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn roll_render(
    state: State<'_, AppState>,
    project: String,
    stream: String,
) -> Result<RollRenderReport, String> {
    run_store_named(state, "roll_render", move |store| {
        store
            .roll_render(&project, &stream)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn roll_append(
    state: State<'_, AppState>,
    project: String,
    stream: String,
    text: String,
    kind: Option<String>,
) -> Result<RollAppendReport, String> {
    run_store_named(state, "roll_append", move |store| {
        store
            .roll_append(&project, &stream, &[RollChunkInput { kind, text }])
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn roll_compact(
    state: State<'_, AppState>,
    project: String,
    stream: String,
    summary: Option<String>,
    keep_recent_tokens: Option<u32>,
) -> Result<RollCompactReport, String> {
    run_store_named(state, "roll_compact", move |store| {
        store
            .roll_compact_with_attribution(
                &project,
                &stream,
                summary.as_deref().filter(|s| !s.trim().is_empty()),
                keep_recent_tokens.map(|v| v as usize),
                &[],
                &cortex_core::rolling::RollAttribution::from_channel("gui"),
            )
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn roll_decide(
    state: State<'_, AppState>,
    project: String,
    stream: String,
    input: RollDecisionInput,
) -> Result<RollDecision, String> {
    run_store_named(state, "roll_decide", move |store| {
        store
            .roll_decide_with_attribution(
                &project,
                &stream,
                &input,
                &cortex_core::rolling::RollAttribution::from_channel("gui"),
            )
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn roll_rebase(
    state: State<'_, AppState>,
    project: String,
    stream: String,
    summary: Option<String>,
) -> Result<RollRebaseReport, String> {
    run_store_named(state, "roll_rebase", move |store| {
        store
            .roll_rebase(
                &project,
                &stream,
                summary.as_deref().filter(|s| !s.trim().is_empty()),
            )
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn roll_expand(
    state: State<'_, AppState>,
    project: String,
    stream: String,
    block_seq: Option<i64>,
) -> Result<RollExpandReport, String> {
    run_store_named(state, "roll_expand", move |store| {
        store
            .roll_expand(&project, &stream, block_seq)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn roll_reset(
    state: State<'_, AppState>,
    project: String,
    stream: String,
) -> Result<RollResetReport, String> {
    run_store_named(state, "roll_reset", move |store| {
        store
            .roll_reset(&project, &stream)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn optimize_storage(state: State<'_, AppState>) -> Result<StorageOptimizeReport, String> {
    run_store_named(state, "optimize_storage", |store| {
        store.optimize_storage().map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn diagnostics_export() -> Result<cortex_core::diag::DiagExportOutcome, String> {
    // Export can read the local host usage DB; use a short-lived connection so
    // the shared AppState mutex is not held during that I/O.
    offload_named("diagnostics_export", || {
        with_isolated_store(|store| {
            cortex_core::diag::write_export(
                store,
                env!("CARGO_PKG_VERSION"),
                None,
                cortex_core::diag::ExportOptions::default(),
            )
            .map_err(|e| e.to_string())
        })
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn review_queue(
    app_state: State<'_, AppState>,
    project: String,
    state: Option<String>,
    kind: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<ReviewItem>, String> {
    run_store_named(app_state, "review_queue", move |store| {
        let kind = match kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(k) => Some(NodeKind::parse(k).map_err(|e| e.to_string())?),
            None => None,
        };
        store
            .review_queue(
                &project,
                state.as_deref(),
                kind,
                limit.unwrap_or(50).clamp(1, 200) as usize,
            )
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
async fn review_approve(
    app_state: State<'_, AppState>,
    project: String,
    id: String,
    reason: String,
    evidence_kind: String,
    evidence_ref: String,
) -> Result<ReviewItem, String> {
    run_store_named(app_state, "review_approve", move |store| {
        store
            .review_approve(&project, &id, &reason, &evidence_kind, &evidence_ref)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn review_reject(
    app_state: State<'_, AppState>,
    project: String,
    id: String,
    reason: String,
    // Take the last decision back instead: the capture waits for review again.
    undo: Option<bool>,
) -> Result<ReviewItem, String> {
    run_store_named(app_state, "review_reject", move |store| {
        if undo == Some(true) {
            store.review_reopen(&project, &id)
        } else {
            store.review_reject(&project, &id, &reason)
        }
        .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn skill_text(state: State<'_, AppState>) -> Result<String, String> {
    run_store_named(state, "skill_text", |_store| Ok(SKILL_MD.to_string())).await
}

pub fn run() {
    cortex_core::meaning::set_connector(cortex_link::connect);
    let paths = CorePaths::from_env();
    cortex_link::keys::keep_in(&paths.root);
    let store = match Store::open(&paths) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "Cortex could not open its data directory {}: {e}",
                paths.root.display()
            );
            std::process::exit(1);
        }
    };
    cortex_link::keep_ready(paths, None);
    tauri::Builder::default()
        .manage(AppState {
            store: Arc::new(Mutex::new(store)),
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            open_project,
            seed_demo,
            overview,
            graph,
            node_detail,
            search,
            search_hits,
            remember,
            update_node,
            delete_node,
            context_preview,
            context_history,
            checkpoints,
            create_checkpoint,
            rollback_checkpoint,
            verifications,
            hygiene_scan,
            hygiene_clean,
            integrations,
            integration_preview,
            integration_apply,
            integration_revoke,
            skill_text,
            optimize_storage,
            roll_list,
            roll_status,
            roll_render,
            roll_append,
            roll_compact,
            roll_decide,
            roll_rebase,
            roll_expand,
            roll_reset,
            settings_list,
            settings_set,
            settings_reset,
            skills_stats,
            skills_tree,
            skills_list,
            skills_sync,
            skills_set_enabled,
            skills_set_category,
            skills_adopt,
            skills_restore,
            skills_load,
            code_index,
            code_stats,
            code_search,
            code_outline,
            code_read,
            code_refs,
            code_edit,
            savings_summary,
            savings_reset,
            extensions_list,
            extension_install_plan,
            extension_add,
            extension_set_enabled,
            extension_remove,
            extension_install,
            extension_integrate,
            extension_unintegrate,
            diagnostics_export,
            review_queue,
            review_approve,
            review_reject
        ])
        .run(tauri::generate_context!())
        .expect("error while running Cortex desktop");
}
