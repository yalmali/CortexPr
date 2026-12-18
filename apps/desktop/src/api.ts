import { invoke } from '@tauri-apps/api/core';
import type {
  ApplyOutcome,
  Boot,
  CheckpointInfo,
  CleanOutcome,
  ContextHistoryItem,
  ContextPack,
  GraphData,
  HygieneReport,
  IntegrationInfo,
  IntegrationPreview,
  NodeDetail,
  Overview,
  Project,
  RememberInput,
  RememberOutcome,
  RollbackOutcome,
  SearchLite,
  Verification,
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
  graph: (project: string) => call<GraphData>('graph', { project }),
  nodeDetail: (project: string, id: string) =>
    call<NodeDetail>('node_detail', { project, id }),

  // `search` uses rename_all = "snake_case" on the Rust side.
  search: (project: string, query: string, kind?: string, limit?: number) =>
    call<SearchLite[]>('search', { project, query, kind, limit }),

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

  integrations: () => call<IntegrationInfo[]>('integrations'),
  integrationPreview: (target: string) =>
    call<IntegrationPreview>('integration_preview', { target }),
  integrationApply: (target: string) =>
    call<ApplyOutcome>('integration_apply', { target }),
  integrationRevoke: (target: string) =>
    call<ApplyOutcome>('integration_revoke', { target }),
  skillText: () => call<string>('skill_text'),
};
