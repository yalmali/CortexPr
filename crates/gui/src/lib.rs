//! Tauri command surface for the Cortex GUI. Every command is a thin, validated
//! wrapper around `cortex-core`; there is no shell execution, no arbitrary file
//! read/write command and no network access in the GUI process.
//!
//! All store/file operations run on Tauri's blocking thread pool via
//! `spawn_blocking`, so the webview thread never freezes during big checkpoints,
//! hygiene scans or graph loads.

use std::sync::{Arc, Mutex};

use cortex_core::api::{
    Boot, GraphData, NodeDetail, Overview, SearchLite, boot as core_boot, graph_data,
    node_detail as core_node_detail, overview as core_overview, search_lite,
};
use cortex_core::checkpoint::{CheckpointInfo, RollbackOutcome, Verification};
use cortex_core::config::CorePaths;
use cortex_core::context::ContextPack;
use cortex_core::demo::seed_demo as core_seed_demo;
use cortex_core::hygiene::{CleanOutcome, HygieneReport};
use cortex_core::integrations::{
    ApplyOutcome, IntegrationInfo, IntegrationPaths, IntegrationPreview, SKILL_MD,
    integration_apply as core_integration_apply, integration_infos,
    integration_preview as core_integration_preview, integration_revoke_opencode,
};
use cortex_core::model::{Node, NodeKind, Project, RememberInput, RememberOutcome, SearchHit};
use cortex_core::store::Store;
use tauri::State;

struct AppState {
    store: Arc<Mutex<Store>>,
}

/// Run a blocking store operation off the webview/main thread.
async fn run_store<T, F>(state: State<'_, AppState>, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Store) -> Result<T, String> + Send + 'static,
{
    let store = state.store.clone();
    offload(move || {
        let guard = store
            .lock()
            .map_err(|_| "internal state lock was poisoned".to_string())?;
        f(&guard)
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

#[tauri::command]
async fn bootstrap(state: State<'_, AppState>) -> Result<Boot, String> {
    run_store(state, |store| {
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
    run_store(state, move |store| {
        let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
            cortex_core::config::home_dir().join(rest)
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
    run_store(state, |store| {
        core_seed_demo(store).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn overview(state: State<'_, AppState>, project: String) -> Result<Overview, String> {
    run_store(state, move |store| {
        core_overview(store, &project).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn graph(state: State<'_, AppState>, project: String) -> Result<GraphData, String> {
    run_store(state, move |store| {
        graph_data(store, &project).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn node_detail(
    state: State<'_, AppState>,
    project: String,
    id: String,
) -> Result<NodeDetail, String> {
    run_store(state, move |store| {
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
    run_store(state, move |store| {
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
    run_store(state, move |store| {
        store
            .hybrid_search(
                &project,
                &query,
                None,
                limit.unwrap_or(8).clamp(1, 30) as usize,
            )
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
    run_store(state, move |store| {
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
    run_store(state, move |store| {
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
    run_store(state, move |store| {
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
    run_store(state, move |store| {
        let files = files.unwrap_or_default();
        store
            .build_context_pack(&project, &task, budget as usize, &files)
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
    run_store(state, move |store| {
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
    run_store(state, move |store| {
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
    run_store(state, move |store| {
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
    run_store(state, move |store| {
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
    run_store(state, move |store| {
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
    run_store(state, move |store| {
        store.hygiene_scan(&project).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn hygiene_clean(
    state: State<'_, AppState>,
    project: String,
) -> Result<CleanOutcome, String> {
    run_store(state, move |store| {
        store
            .hygiene_clean_junk(&project)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn integrations() -> Result<Vec<IntegrationInfo>, String> {
    offload(|| {
        let paths = IntegrationPaths::from_env();
        Ok(integration_infos(&paths))
    })
    .await
}

#[tauri::command]
async fn integration_preview(target: String) -> Result<IntegrationPreview, String> {
    offload(move || {
        let paths = IntegrationPaths::from_env();
        core_integration_preview(&paths, &target).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn integration_apply(target: String) -> Result<ApplyOutcome, String> {
    offload(move || {
        let paths = IntegrationPaths::from_env();
        core_integration_apply(&paths, &target).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn integration_revoke(target: String) -> Result<ApplyOutcome, String> {
    offload(move || {
        if target != "opencode" {
            return Err("Revoke currently supports only OpenCode.".into());
        }
        let paths = IntegrationPaths::from_env();
        integration_revoke_opencode(&paths).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
fn skill_text() -> String {
    SKILL_MD.to_string()
}

pub fn run() {
    let paths = CorePaths::from_env();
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
            skill_text
        ])
        .run(tauri::generate_context!())
        .expect("error while running Cortex desktop");
}
