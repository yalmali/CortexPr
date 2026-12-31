import { api } from './api';
import type { GraphData, Overview } from './types';

/**
 * Module-level cache for the two heavy per-project payloads (graph + overview).
 *
 * Keyed by (projectId, refreshKey): App bumps refreshKey on every mutation
 * that can change the graph (add memory, seed demo, open project, explicit
 * refresh), so a stale generation is simply dropped and refetched.
 * Bounded to the 2 most-recently-used projects (LRU) — the graph payload can
 * be ~1.5 MB, so unbounded retention is not acceptable. Survives view
 * unmount/remount, so Brain Map ↔ Overview switches do not re-download.
 * The graph is always fetched with code included; layer filtering
 * (memory/code/both) happens client-side in BrainMap.
 */
const MAX_CACHED_PROJECTS = 2;

interface ProjectCacheEntry {
  refreshKey: number;
  graph?: GraphData;
  graphPromise?: Promise<GraphData>;
  overview?: Overview;
  overviewPromise?: Promise<Overview>;
}

const cache = new Map<string, ProjectCacheEntry>();

function entryFor(projectId: string, refreshKey: number): ProjectCacheEntry {
  let entry = cache.get(projectId);
  if (entry && entry.refreshKey !== refreshKey) {
    cache.delete(projectId);
    entry = undefined;
  }
  if (!entry) {
    entry = { refreshKey };
    cache.set(projectId, entry);
    while (cache.size > MAX_CACHED_PROJECTS) {
      const oldest = cache.keys().next().value as string | undefined;
      if (oldest === undefined || oldest === projectId) break;
      cache.delete(oldest);
    }
  } else {
    // LRU touch: re-insert so Map iteration order is least→most recent.
    cache.delete(projectId);
    cache.set(projectId, entry);
  }
  return entry;
}

/** Synchronous peek for a cached graph of this (project, refreshKey); null on miss/stale. */
export function peekGraph(projectId: string, refreshKey: number): GraphData | null {
  const entry = cache.get(projectId);
  if (!entry || entry.refreshKey !== refreshKey) return null;
  if (!entry.graph) return null;
  // LRU touch on hit.
  cache.delete(projectId);
  cache.set(projectId, entry);
  return entry.graph;
}

/** Synchronous peek for a cached overview of this (project, refreshKey); null on miss/stale. */
export function peekOverview(projectId: string, refreshKey: number): Overview | null {
  const entry = cache.get(projectId);
  if (!entry || entry.refreshKey !== refreshKey) return null;
  if (!entry.overview) return null;
  cache.delete(projectId);
  cache.set(projectId, entry);
  return entry.overview;
}

/**
 * Drop only the cached overview for a project. For mutations that surface as
 * a local forced graph reload in one view (e.g. a Truth Ledger review
 * decision changes verified counts) rather than an App refreshKey bump, so
 * other views refetch overview stats while keeping the refreshed graph.
 */
export function invalidateCachedOverview(projectId: string): void {
  const entry = cache.get(projectId);
  if (!entry) return;
  entry.overview = undefined;
  entry.overviewPromise = undefined;
  dropIfEmpty(projectId, entry);
}

function dropIfEmpty(projectId: string, entry: ProjectCacheEntry): void {
  if (!entry.graph && !entry.graphPromise && !entry.overview && !entry.overviewPromise) {
    if (cache.get(projectId) === entry) cache.delete(projectId);
  }
}

/**
 * Graph for (project, refreshKey), code always included. Cache hits and
 * in-flight requests are shared; `force` (a local retry) bypasses a settled
 * value but still joins an in-flight request, and a failed forced refresh
 * keeps the previous value cached for the next mount.
 */
export function fetchGraph(
  projectId: string,
  refreshKey: number,
  force = false,
): Promise<GraphData> {
  const entry = entryFor(projectId, refreshKey);
  if (entry.graphPromise) return entry.graphPromise;
  if (!force && entry.graph) return Promise.resolve(entry.graph);
  const promise = api
    .graph(projectId, true)
    .then((res) => {
      if (cache.get(projectId) === entry) {
        entry.graph = res;
        entry.graphPromise = undefined;
      }
      return res;
    })
    .catch((err: unknown) => {
      if (cache.get(projectId) === entry) {
        entry.graphPromise = undefined;
        dropIfEmpty(projectId, entry);
      }
      throw err;
    });
  entry.graphPromise = promise;
  return promise;
}

/** Overview for (project, refreshKey); same sharing/force semantics as fetchGraph. */
export function fetchOverview(
  projectId: string,
  refreshKey: number,
  force = false,
): Promise<Overview> {
  const entry = entryFor(projectId, refreshKey);
  if (entry.overviewPromise) return entry.overviewPromise;
  if (!force && entry.overview) return Promise.resolve(entry.overview);
  const promise = api
    .overview(projectId)
    .then((res) => {
      if (cache.get(projectId) === entry) {
        entry.overview = res;
        entry.overviewPromise = undefined;
      }
      return res;
    })
    .catch((err: unknown) => {
      if (cache.get(projectId) === entry) {
        entry.overviewPromise = undefined;
        dropIfEmpty(projectId, entry);
      }
      throw err;
    });
  entry.overviewPromise = promise;
  return promise;
}
