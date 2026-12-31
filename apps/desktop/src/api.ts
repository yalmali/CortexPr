import { invoke } from '@tauri-apps/api/core';
import type {
  ApplyOutcome,
  Boot,
  CheckpointInfo,
  CleanOutcome,
  ContextHistoryItem,
  ContextPack,
  DiagnosticsExportOutcome,
  GraphData,
  HygieneReport,
  IntegrationInfo,
  IntegrationPreview,
  NodeDetail,
  Overview,
  Project,
  RememberInput,
  ReviewItem,
  RememberOutcome,
  RollbackOutcome,
  SearchHit,
  SearchLite,
  Verification,
  CodeBlock,
  CodeEditInput,
  CodeEditReport,
  CodeHit,
  CodeIndexReport,
  CodeIndexStats,
  ExtensionActionReport,
  ExtensionInfo,
  JsonValue,
  SavingsSummary,
  SettingItem,
  SkillCategoryNode,
  SkillHit,
  SkillLoadResult,
  SkillMutationReport,
  SkillRecord,
  SkillStats,
  SkillSyncReport,
  StorageOptimizeReport,
  RollAppendReport,
  RollCompactReport,
  RollDecision,
  RollDecisionInput,
  RollExpandReport,
  RollRebaseReport,
  RollRenderReport,
  RollResetReport,
  RollStreamSummary,
} from './types';

/**
 * True inside the Tauri webview. In plain-browser development (`npm run dev`)
 * commands fall back to a lazily imported in-memory mock so the UI can be
 * developed and screenshotted without the Rust shell. The mock is never part
 * of the production desktop bundle: outside Tauri, a production build rejects
 * calls instead of silently showing fake data.
 */
export const isTauri: boolean =
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (isTauri) return invoke<T>(cmd, args);
  if (import.meta.env.DEV || import.meta.env.VITE_CORTEX_MOCK === '1') {
    const { mockInvoke } = await import('./mock');
    return mockInvoke<T>(cmd, args);
  }
  throw new Error('Cortex desktop bridge is unavailable. Open the app with the Cortex desktop shell.');
}

export const api = {
  bootstrap: () => call<Boot>('bootstrap'),

  openProject: (path: string) => call<Project>('open_project', { path }),
  seedDemo: () => call<Project>('seed_demo'),

  overview: (project: string) => call<Overview>('overview', { project }),
  graph: (project: string, includeCode = true) =>
    call<GraphData>('graph', { project, includeCode }),
  nodeDetail: (project: string, id: string) =>
    call<NodeDetail>('node_detail', { project, id }),

  // `search` uses rename_all = "snake_case" on the Rust side.
  search: (project: string, query: string, kind?: string, limit?: number) =>
    call<SearchLite[]>('search', { project, query, kind, limit }),
  searchHits: (project: string, query: string, limit?: number) =>
    call<SearchHit[]>('search_hits', { project, query, limit }),
  updateNode: (
    project: string,
    id: string,
    patch: { title?: string; content?: string; status?: string; confidence?: number; tags?: string[] },
  ) => call<import('./types').Node>('update_node', { project, id, ...patch }),
  deleteNode: (project: string, id: string) => call<boolean>('delete_node', { project, id }),

  remember: (project: string, input: RememberInput) =>
    call<RememberOutcome>('remember', { project, input }),

  contextPreview: (project: string, task: string, budget: number, files?: string[]) =>
    call<ContextPack>('context_preview', { project, task, budget, files }),
  contextHistory: (project: string, limit?: number) =>
    call<ContextHistoryItem[]>('context_history', { project, limit }),

  checkpoints: (project: string, limit?: number) =>
    call<CheckpointInfo[]>('checkpoints', { project, limit }),
  createCheckpoint: (project: string, label?: string) =>
    call<CheckpointInfo>('create_checkpoint', { project, label }),
  // `rollback_checkpoint` uses snake_case args: checkpoint_id, remove_created.
  rollbackCheckpoint: (project: string, checkpointId: string, removeCreated?: boolean) =>
    call<RollbackOutcome>('rollback_checkpoint', {
      project,
      checkpoint_id: checkpointId,
      remove_created: removeCreated ?? true,
    }),
  verifications: (project: string, limit?: number) =>
    call<Verification[]>('verifications', { project, limit }),

  hygieneScan: (project: string) => call<HygieneReport>('hygiene_scan', { project }),
  hygieneClean: (project: string) => call<CleanOutcome>('hygiene_clean', { project }),

  integrations: (project?: string) => call<IntegrationInfo[]>('integrations', { project }),
  integrationPreview: (target: string, project?: string) =>
    call<IntegrationPreview>('integration_preview', { target, project }),
  integrationApply: (target: string, project?: string) =>
    call<ApplyOutcome>('integration_apply', { target, project }),
  integrationRevoke: (target: string, project?: string) =>
    call<ApplyOutcome>('integration_revoke', { target, project }),
  skillText: () => call<string>('skill_text'),

  // Phase 3: settings, skills, code brain, savings, extensions
  optimizeStorage: () => call<StorageOptimizeReport>('optimize_storage'),
  rollList: (project: string) => call<RollStreamSummary[]>('roll_list', { project }),
  rollStatus: (project: string, stream: string) =>
    call<RollStreamSummary>('roll_status', { project, stream }),
  rollRender: (project: string, stream: string) =>
    call<RollRenderReport>('roll_render', { project, stream }),
  rollAppend: (project: string, stream: string, text: string, kind = 'text') =>
    call<RollAppendReport>('roll_append', { project, stream, text, kind }),
  // rename_all = "snake_case" on the Rust command.
  rollCompact: (
    project: string,
    stream: string,
    summary?: string,
    keepRecentTokens?: number,
  ) =>
    call<RollCompactReport>('roll_compact', {
      project,
      stream,
      summary,
      keep_recent_tokens: keepRecentTokens,
    }),
  rollDecide: (project: string, stream: string, input: RollDecisionInput) =>
    call<RollDecision>('roll_decide', { project, stream, input }),
  rollRebase: (project: string, stream: string, summary?: string) =>
    call<RollRebaseReport>('roll_rebase', { project, stream, summary }),
  rollExpand: (project: string, stream: string, blockSeq?: number) =>
    call<RollExpandReport>('roll_expand', {
      project,
      stream,
      block_seq: blockSeq,
    }),
  rollReset: (project: string, stream: string) =>
    call<RollResetReport>('roll_reset', { project, stream }),
  settingsList: () => call<SettingItem[]>('settings_list'),
  settingsSet: (key: string, value: JsonValue) =>
    call<SettingItem[]>('settings_set', { key, value }),
  settingsReset: (key: string) => call<SettingItem[]>('settings_reset', { key }),

  skillsStats: () => call<SkillStats>('skills_stats'),
  skillsTree: () => call<SkillCategoryNode[]>('skills_tree'),
  skillsList: (query?: string, category?: string, limit?: number) =>
    call<SkillHit[]>('skills_list', { query, category, limit }),
  skillsSync: (project?: string) => call<SkillSyncReport>('skills_sync', { project }),
  skillsSetEnabled: (id: string, enabled: boolean) =>
    call<SkillRecord>('skills_set_enabled', { id, enabled }),
  skillsSetCategory: (id: string, category: string) =>
    call<SkillRecord>('skills_set_category', { id, category }),
  skillsAdopt: (scope: string) => call<SkillMutationReport>('skills_adopt', { scope }),
  skillsRestore: (ids?: string[]) => call<SkillMutationReport>('skills_restore', { ids }),
  skillsLoad: (id: string) => call<SkillLoadResult>('skills_load', { id }),

  codeIndex: (project: string) => call<CodeIndexReport>('code_index', { project }),
  codeStats: (project: string) => call<CodeIndexStats>('code_stats', { project }),
  codeSearch: (project: string, query: string, kind?: string, path?: string, limit?: number) =>
    call<CodeHit[]>('code_search', { project, query, kind, path, limit }),
  codeOutline: (project: string, path?: string, limit?: number) =>
    call<string>('code_outline', { project, path, limit }),
  // rename_all = "snake_case" on the Rust command.
  codeRead: (
    project: string,
    opts: { id?: string; file?: string; startLine?: number; endLine?: number },
  ) =>
    call<CodeBlock>('code_read', {
      project,
      id: opts.id,
      file: opts.file,
      start_line: opts.startLine,
      end_line: opts.endLine,
    }),
  codeRefs: (project: string, ident: string, limit?: number) =>
    call<string>('code_refs', { project, ident, limit }),
  codeEdit: (project: string, edits: CodeEditInput[]) =>
    call<CodeEditReport>('code_edit', { project, edits }),

  savingsSummary: (project: string, limit?: number) =>
    call<SavingsSummary>('savings_summary', { project, limit }),
  savingsReset: (project: string) => call<number>('savings_reset', { project }),

  diagnosticsExport: () => call<DiagnosticsExportOutcome>('diagnostics_export'),

  reviewQueue: (project: string, state?: string, kind?: string, limit?: number) =>
    call<ReviewItem[]>('review_queue', { project, state, kind, limit }),
  reviewApprove: (
    project: string,
    id: string,
    reason: string,
    evidenceKind: string,
    evidenceRef: string,
  ) =>
    call<ReviewItem>('review_approve', {
      project,
      id,
      reason,
      evidence_kind: evidenceKind,
      evidence_ref: evidenceRef,
    }),
  reviewReject: (project: string, id: string, reason: string) =>
    call<ReviewItem>('review_reject', { project, id, reason }),
  reviewReopen: (project: string, id: string) =>
    call<ReviewItem>('review_reject', { project, id, reason: '', undo: true }),

  extensionsList: () => call<ExtensionInfo[]>('extensions_list'),
  extensionInstallPlan: (id: string) => call<string>('extension_install_plan', { id }),
  // rename_all = "snake_case" on the Rust command.
  extensionAdd: (input: {
    id: string;
    name: string;
    description: string;
    sourceUrl: string;
    mcpEntry: JsonValue;
  }) =>
    call<ExtensionInfo>('extension_add', {
      id: input.id,
      name: input.name,
      description: input.description,
      source_url: input.sourceUrl,
      mcp_entry: input.mcpEntry,
    }),
  extensionSetEnabled: (id: string, enabled: boolean) =>
    call<ExtensionInfo>('extension_set_enabled', { id, enabled }),
  extensionRemove: (id: string) => call<boolean>('extension_remove', { id }),
  extensionInstall: (id: string) => call<ExtensionActionReport>('extension_install', { id }),
  extensionIntegrate: (id: string) => call<ExtensionActionReport>('extension_integrate', { id }),
  extensionUnintegrate: (id: string) => call<ExtensionActionReport>('extension_unintegrate', { id }),
};
