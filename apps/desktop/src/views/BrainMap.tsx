import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Crosshair,
  Eraser,
  Focus,
  List,
  Orbit,
  Plus,
  RotateCcw,
  Share2,
  Sparkles,
  Type,
  X,
} from 'lucide-react';
import { api } from '../api';
import { BrainScene, type SceneLabels } from '../components/BrainScene';
import { CodeInspector } from '../components/CodeInspector';
import { DetailPanel } from '../components/DetailPanel';
import { SearchBox } from '../components/SearchBox';
import { InlineError, Spinner } from '../components/ui';
import {
  useI18n,
  kindNameKey,
  regionHintKey,
  regionNameKey,
  statusNameKey,
} from '../i18n';
import { useToast } from '../toast';
import { REGIONS, REGION_COLOR, langColor } from '../theme';
import type {
  GraphData,
  GraphEdge,
  GraphNode,
  Overview,
  Project,
  Region,
  ViewId,
} from '../types';
import { cx, formatNumber, hexToRgba, normalizeError } from '../utils';

export interface BrainSelection {
  id: string;
  nonce: number;
}

type BrainLayer = 'memory' | 'code' | 'both';

const OPEN_GRAPHS_KEY = 'cortex.openGraphs';
const LAYER_KEY = 'cortex.brainLayer';
const MAX_OPEN_GRAPHS = 8;
const MAX_LIST_RENDER = 400;

function readBrainLayer(): BrainLayer {
  try {
    const raw = localStorage.getItem(LAYER_KEY);
    if (raw === 'memory' || raw === 'code' || raw === 'both') return raw;
  } catch {
    /* storage unavailable */
  }
  return 'both';
}

function isCodeId(id: string | null | undefined): boolean {
  return Boolean(id && id.startsWith('code:'));
}

function codeNodeImportance(symbols: number, degree: number): number {
  return Math.min(1, 0.14 + Math.log10(Math.max(0, symbols) + 1) / 2.6 + Math.min(degree, 20) / 80);
}

function readOpenGraphIds(): string[] {
  try {
    const raw = localStorage.getItem(OPEN_GRAPHS_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((v): v is string => typeof v === 'string').slice(-MAX_OPEN_GRAPHS);
  } catch {
    return [];
  }
}

export function BrainMapView({
  project,
  projects,
  selection,
  refreshKey,
  onSelectProject,
  onAddMemory,
  onSeedDemo,
  onNavigate,
}: {
  project: Project;
  projects: Project[];
  selection: BrainSelection | null;
  refreshKey: number;
  onSelectProject: (project: Project) => void;
  onAddMemory: () => void;
  onSeedDemo: () => Promise<void>;
  onNavigate: (view: ViewId) => void;
}) {
  const { t, lang } = useI18n();
  const { toast } = useToast();

  const [graph, setGraph] = useState<GraphData | null>(null);
  const [graphProjectId, setGraphProjectId] = useState<string | null>(null);
  const [overview, setOverview] = useState<Overview | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const seqRef = useRef(0);
  const graphRef = useRef<GraphData | null>(null);
  const pendingFocusRef = useRef<string | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);
  const addBtnRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);

  const reducedMotion = useMemo(
    () => typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches,
    [],
  );

  const [selectedId, setSelectedId] = useState<string | null>(selection?.id ?? null);
  const [focusNonce, setFocusNonce] = useState(0);
  const [resetNonce, setResetNonce] = useState(0);
  const [hiddenRegions, setHiddenRegions] = useState<Set<Region>>(new Set());
  const [showSemantic, setShowSemantic] = useState(true);
  const [showLabels, setShowLabels] = useState(true);
  const [autoRotate, setAutoRotate] = useState(!reducedMotion);
  const [highlightIds, setHighlightIds] = useState<Set<string> | null>(null);
  const [demoBusy, setDemoBusy] = useState(false);
  const [listOpen, setListOpen] = useState(false);
  const [layer, setLayer] = useState<BrainLayer>(() => readBrainLayer());
  const [hiddenLangs, setHiddenLangs] = useState<Set<string>>(new Set());
  const [codeQuery, setCodeQuery] = useState('');
  const [appliedCodeQuery, setAppliedCodeQuery] = useState('');
  const [openIds, setOpenIds] = useState<string[]>(() => readOpenGraphIds());
  const [addOpen, setAddOpen] = useState(false);
  const tabsRef = useRef<HTMLDivElement | null>(null);

  const projectById = useMemo(() => new Map(projects.map((p) => [p.id, p])), [projects]);
  const openProjects = useMemo(
    () => openIds.map((id) => projectById.get(id)).filter((p): p is Project => Boolean(p)),
    [openIds, projectById],
  );
  const availableProjects = useMemo(
    () => projects.filter((p) => !openIds.includes(p.id)),
    [projects, openIds],
  );

  // Keep the active project tab open; prune removed projects and cap the strip.
  useEffect(() => {
    const known = new Set(projects.map((p) => p.id));
    setOpenIds((prev) => {
      const next = prev.filter((id) => known.has(id));
      if (!next.includes(project.id)) next.push(project.id);
      let limited = next;
      if (limited.length > MAX_OPEN_GRAPHS) {
        limited = limited.slice(-MAX_OPEN_GRAPHS);
        if (!limited.includes(project.id)) limited[limited.length - 1] = project.id;
      }
      if (limited.length === prev.length && limited.every((id, i) => id === prev[i])) return prev;
      return limited;
    });
  }, [projects, project.id]);

  useEffect(() => {
    try {
      localStorage.setItem(OPEN_GRAPHS_KEY, JSON.stringify(openIds));
    } catch {
      /* storage unavailable */
    }
  }, [openIds]);

  useEffect(() => {
    try {
      localStorage.setItem(LAYER_KEY, layer);
    } catch {
      /* storage unavailable */
    }
  }, [layer]);

  // Debounce path filtering so each keystroke does not rebuild the 3D graph.
  useEffect(() => {
    if (codeQuery === appliedCodeQuery) return;
    const timer = window.setTimeout(() => setAppliedCodeQuery(codeQuery), 120);
    return () => window.clearTimeout(timer);
  }, [codeQuery, appliedCodeQuery]);

  useEffect(() => {
    if (!addOpen) return;
    const onDocDown = (event: MouseEvent) => {
      if (tabsRef.current && !tabsRef.current.contains(event.target as Node)) setAddOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setAddOpen(false);
        addBtnRef.current?.focus();
      }
    };
    document.addEventListener('mousedown', onDocDown);
    document.addEventListener('keydown', onKey);
    const focusTimer = window.setTimeout(() => {
      menuRef.current
        ?.querySelector<HTMLButtonElement>('[role="menuitem"]')
        ?.focus();
    }, 0);
    return () => {
      window.clearTimeout(focusTimer);
      document.removeEventListener('mousedown', onDocDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [addOpen]);

  const openGraph = useCallback(
    (next: Project) => {
      setAddOpen(false);
      if (next.id !== project.id) onSelectProject(next);
    },
    [onSelectProject, project.id],
  );

  const closeGraphTab = useCallback(
    (id: string) => {
      const index = openIds.indexOf(id);
      const next = openIds.filter((x) => x !== id);
      if (next.length === 0) return;
      setOpenIds(next);
      setAddOpen(false);
      if (id === project.id) {
        const nextId = next[Math.min(index, next.length - 1)] ?? next[0];
        const nextProject = projectById.get(nextId);
        if (nextProject) onSelectProject(nextProject);
      }
    },
    [onSelectProject, openIds, project.id, projectById],
  );

  // Reset view state when switching projects.
  const prevProjectRef = useRef(project.id);
  useEffect(() => {
    if (prevProjectRef.current === project.id) return;
    prevProjectRef.current = project.id;
    graphRef.current = null;
    pendingFocusRef.current = null;
    setGraph(null);
    setGraphProjectId(null);
    setOverview(null);
    setSelectedId(null);
    setHiddenRegions(new Set());
    setHiddenLangs(new Set());
    setCodeQuery('');
    setAppliedCodeQuery('');
    setHighlightIds(null);
    setError(null);
    setLoading(true);
    setResetNonce((n) => n + 1);
  }, [project.id]);

  const includeCode = layer !== 'memory';

  useEffect(() => {
    const seq = ++seqRef.current;
    setLoading(true);
    setError(null);
    api
      .graph(project.id, includeCode)
      .then((res) => {
        if (seq !== seqRef.current) return;
        graphRef.current = res;
        setGraph(res);
        setGraphProjectId(project.id);
        setLoading(false);
        const codeFiles = res.code?.files ?? [];
        const hasNode = (id: string) =>
          res.nodes.some((n) => n.id === id) || codeFiles.some((f) => f.id === id);
        const pending = pendingFocusRef.current;
        if (pending && hasNode(pending)) {
          pendingFocusRef.current = null;
          setSelectedId(pending);
          setFocusNonce((n) => n + 1);
        } else if (pending) {
          pendingFocusRef.current = null;
        }
        setSelectedId((cur) => (cur && hasNode(cur) ? cur : null));
      })
      .catch((err) => {
        if (seq !== seqRef.current) return;
        setError(normalizeError(err));
        setLoading(false);
      });
  }, [project.id, refreshKey, reloadTick, includeCode]);

  useEffect(() => {
    let cancelled = false;
    api
      .overview(project.id)
      .then((res) => {
        if (!cancelled) setOverview(res);
      })
      .catch(() => {
        /* chips fall back to graph counts */
      });
    return () => {
      cancelled = true;
    };
  }, [project.id, refreshKey, reloadTick]);

  // Selecting from another view (recent list, truth ledger, palette, add-memory).
  useEffect(() => {
    if (!selection) return;
    setSelectedId(selection.id);
    const g = graphRef.current;
    if (isCodeId(selection.id)) {
      setLayer((cur) => (cur === 'memory' ? 'both' : cur));
      const file = g?.code?.files.find((f) => f.id === selection.id);
      if (file) {
        setHiddenLangs((prev) => {
          if (!prev.has(file.lang)) return prev;
          const next = new Set(prev);
          next.delete(file.lang);
          return next;
        });
        setCodeQuery('');
        setAppliedCodeQuery('');
      }
    } else {
      setLayer((cur) => (cur === 'code' ? 'both' : cur));
      const node = g?.nodes.find((n) => n.id === selection.id);
      if (node) {
        setHiddenRegions((prev) => {
          if (!prev.has(node.region)) return prev;
          const next = new Set(prev);
          next.delete(node.region);
          return next;
        });
      }
    }
    const hasNode =
      Boolean(g) &&
      (g!.nodes.some((n) => n.id === selection.id) ||
        (g!.code?.files ?? []).some((f) => f.id === selection.id));
    if (hasNode) {
      setFocusNonce((n) => n + 1);
    } else {
      pendingFocusRef.current = selection.id;
    }
  }, [selection]);

  const labels = useMemo<SceneLabels>(() => {
    const regionNames = {} as Record<Region, string>;
    for (const r of REGIONS) regionNames[r] = t(regionNameKey(r));
    return {
      regionNames,
      kindName: (kind) => t(kindNameKey(kind)),
      statusName: (status) => t(statusNameKey(status)),
      codeMeta: (langCode, lines, symbols) =>
        t('brain.codeTooltipMeta', {
          lang: langCode,
          lines: formatNumber(lines, lang),
          symbols: formatNumber(symbols, lang),
        }),
    };
  }, [t, lang]);

  // Roving tabindex for project graph tabs (pattern from Settings tabs).
  const onTabKeyDown = (e: React.KeyboardEvent) => {
    const tabs = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    const idx = tabs.indexOf(document.activeElement as HTMLButtonElement);
    if (idx < 0) return;
    let next: number | null = null;
    if (e.key === 'ArrowRight') next = (idx + 1) % tabs.length;
    else if (e.key === 'ArrowLeft') next = (idx - 1 + tabs.length) % tabs.length;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = tabs.length - 1;
    if (next !== null) {
      e.preventDefault();
      tabs[next]?.focus();
      tabs[next]?.click();
    }
  };

  const handleSceneSelect = useCallback((id: string | null) => {
    setSelectedId(id);
  }, []);

  const handleAutoRotatePause = useCallback(() => {
    setAutoRotate(false);
  }, []);

  const activeGraph = graphProjectId === project.id ? graph : null;
  const memoryNodes = useMemo<GraphNode[]>(() => activeGraph?.nodes ?? [], [activeGraph]);
  const memoryEdges = useMemo<GraphEdge[]>(() => activeGraph?.edges ?? [], [activeGraph]);
  const code = activeGraph?.code;
  const codeFiles = useMemo(() => code?.files ?? [], [code]);
  const codeEdges = useMemo(() => code?.edges ?? [], [code]);

  const handleSelectAndFocus = useCallback(
    (id: string) => {
      setSelectedId(id);
      if (isCodeId(id)) {
        setLayer((cur) => (cur === 'memory' ? 'both' : cur));
        const file = codeFiles.find((f) => f.id === id);
        if (file) {
          setHiddenLangs((prev) => {
            if (!prev.has(file.lang)) return prev;
            const next = new Set(prev);
            next.delete(file.lang);
            return next;
          });
          const needle = appliedCodeQuery.trim().toLowerCase();
          if (needle && !file.path.toLowerCase().includes(needle)) {
            setCodeQuery('');
            setAppliedCodeQuery('');
          }
        }
      } else {
        setLayer((cur) => (cur === 'code' ? 'both' : cur));
        const node = memoryNodes.find((n) => n.id === id);
        if (node) {
          setHiddenRegions((prev) => {
            if (!prev.has(node.region)) return prev;
            const next = new Set(prev);
            next.delete(node.region);
            return next;
          });
        }
      }
      setFocusNonce((n) => n + 1);
    },
    [codeFiles, appliedCodeQuery, memoryNodes],
  );

  const handleSearchResults = useCallback((ids: string[] | null) => {
    setHighlightIds(ids ? new Set(ids) : null);
  }, []);

  const toggleRegion = (region: Region) => {
    setHiddenRegions((prev) => {
      const next = new Set(prev);
      if (next.has(region)) next.delete(region);
      else next.add(region);
      return next;
    });
  };

  const toggleLang = (lang: string) => {
    setHiddenLangs((prev) => {
      const next = new Set(prev);
      if (next.has(lang)) next.delete(lang);
      else next.add(lang);
      return next;
    });
  };

  const clearFilters = useCallback(() => {
    setHiddenRegions(new Set());
    setHiddenLangs(new Set());
    setCodeQuery('');
    setAppliedCodeQuery('');
  }, []);

  useEffect(() => {
    if (!listOpen) return;
    const root = listRef.current;
    if (!root) return;
    const target =
      root.querySelector<HTMLButtonElement>('[role="option"][aria-selected="true"]') ??
      root.querySelector<HTMLButtonElement>('[role="option"]');
    target?.focus();
  }, [listOpen]);

  const openCodeSettings = useCallback(() => {
    try {
      localStorage.setItem('cortex.settingsTab', 'code');
    } catch {
      /* storage unavailable */
    }
    window.dispatchEvent(new CustomEvent('cortex:settings-tab', { detail: 'code' }));
    onNavigate('settings');
  }, [onNavigate]);

  const handleDemo = async () => {
    if (demoBusy) return;
    setDemoBusy(true);
    try {
      await onSeedDemo();
    } catch (err) {
      toast('error', normalizeError(err));
    } finally {
      setDemoBusy(false);
    }
  };

  const regionCounts = useMemo(() => {
    const counts = new Map<Region, number>();
    for (const n of memoryNodes) counts.set(n.region, (counts.get(n.region) ?? 0) + 1);
    return counts;
  }, [memoryNodes]);

  const languageCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const f of codeFiles) counts.set(f.lang, (counts.get(f.lang) ?? 0) + 1);
    return [...counts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  }, [codeFiles]);

  const filteredCodeFiles = useMemo(() => {
    const needle = appliedCodeQuery.trim().toLowerCase();
    return codeFiles.filter((f) => {
      if (hiddenLangs.has(f.lang)) return false;
      if (needle && !f.path.toLowerCase().includes(needle)) return false;
      return true;
    });
  }, [codeFiles, hiddenLangs, appliedCodeQuery]);

  const filteredCodeIds = useMemo(
    () => new Set(filteredCodeFiles.map((f) => f.id)),
    [filteredCodeFiles],
  );

  // Close the inspector when the selected node is hidden by layer/filter/region.
  useEffect(() => {
    if (!selectedId || !activeGraph) return;
    if (isCodeId(selectedId)) {
      if (layer === 'memory' || !filteredCodeIds.has(selectedId)) setSelectedId(null);
      return;
    }
    if (layer === 'code') {
      setSelectedId(null);
      return;
    }
    const node = memoryNodes.find((n) => n.id === selectedId);
    if (!node || hiddenRegions.has(node.region)) setSelectedId(null);
  }, [selectedId, activeGraph, layer, filteredCodeIds, memoryNodes, hiddenRegions]);

  const sceneNodes = useMemo<GraphNode[]>(() => {
    const out: GraphNode[] = [];
    if (layer !== 'code') out.push(...memoryNodes);
    if (layer !== 'memory') {
      for (const f of filteredCodeFiles) {
        out.push({
          id: f.id,
          kind: 'file',
          title: f.path,
          summary: '',
          status: 'indexed',
          confidence: 1,
          region: 'parietal',
          pos: f.pos,
          importance: codeNodeImportance(f.symbols, f.degree),
          degree: f.degree,
          tags: [f.lang],
          filePath: f.path,
          sourceUrl: null,
          createdAt: 0,
          updatedAt: 0,
          accessCount: 0,
          layer: 'code',
          color: langColor(f.lang),
          lang: f.lang,
          lines: f.lines,
          symbols: f.symbols,
        });
      }
    }
    return out;
  }, [layer, memoryNodes, filteredCodeFiles]);

  const sceneEdges = useMemo<GraphEdge[]>(() => {
    const visibleIds = new Set(sceneNodes.map((n) => n.id));
    const out: GraphEdge[] = [];
    if (layer !== 'code') {
      for (const e of memoryEdges) {
        if (visibleIds.has(e.source) && visibleIds.has(e.target)) out.push(e);
      }
    }
    if (layer !== 'memory') {
      let seq = 0;
      for (const e of codeEdges) {
        if (!visibleIds.has(e.source) || !visibleIds.has(e.target)) continue;
        out.push({
          id: 1_000_000 + seq++,
          source: e.source,
          target: e.target,
          relation: e.calls > 0 ? 'calls' : 'imports',
          weight: e.weight,
          semantic: false,
          note: null,
          layer: 'code',
        });
      }
      if (layer === 'both') {
        const fileByPath = new Map(filteredCodeFiles.map((f) => [f.path, f.id]));
        let bridgeSeq = 0;
        for (const m of memoryNodes) {
          if (!m.filePath) continue;
          const target = fileByPath.get(m.filePath.replace(/^\.\//, ''));
          if (!target || !visibleIds.has(target)) continue;
          out.push({
            id: 2_000_000 + bridgeSeq++,
            source: m.id,
            target,
            relation: 'touches',
            weight: 0.8,
            semantic: false,
            note: null,
          });
        }
      }
    }
    return out;
  }, [layer, memoryNodes, memoryEdges, codeEdges, filteredCodeFiles, sceneNodes]);

  const visibleCodeLinkCount = useMemo(
    () => codeEdges.filter((e) => filteredCodeIds.has(e.source) && filteredCodeIds.has(e.target)).length,
    [codeEdges, filteredCodeIds],
  );

  const listNodes = useMemo(
    () =>
      [...sceneNodes]
        .filter((n) => n.layer === 'code' || !hiddenRegions.has(n.region))
        .sort((a, b) => {
          const layerDiff = (a.layer === 'code' ? 1 : 0) - (b.layer === 'code' ? 1 : 0);
          if (layerDiff !== 0) return layerDiff;
          if (a.layer === 'code') return a.title.localeCompare(b.title);
          return (
            REGIONS.indexOf(a.region) - REGIONS.indexOf(b.region) ||
            a.title.localeCompare(b.title)
          );
        }),
    [sceneNodes, hiddenRegions],
  );

  const selectedCode =
    activeGraph && selectedId ? codeFiles.find((f) => f.id === selectedId) ?? null : null;
  const selectedMemory =
    activeGraph && selectedId && !selectedCode
      ? memoryNodes.find((n) => n.id === selectedId) ?? null
      : null;
  const selectedSceneNode = selectedId
    ? listNodes.find((n) => n.id === selectedId) ?? null
    : null;
  const hasInspector = Boolean(selectedCode || selectedMemory);

  const nodeCount = activeGraph ? sceneNodes.length : overview?.stats.totalNodes ?? 0;
  const edgeCount = activeGraph ? sceneEdges.length : overview?.stats.totalEdges ?? 0;
  const verifiedPct = overview ? `${Math.round(overview.verifiedRatio * 100)}%` : '—';
  const packs = overview ? overview.stats.contextPacks : null;
  const sceneHighlight = useMemo<Set<string> | null>(() => {
    if (!highlightIds) return null;
    const out = new Set<string>();
    if (layer !== 'code') {
      for (const n of memoryNodes) if (highlightIds.has(n.id)) out.add(n.id);
    }
    if (layer !== 'memory') {
      const fileByPath = new Map(filteredCodeFiles.map((f) => [f.path, f.id]));
      for (const n of memoryNodes) {
        if (!highlightIds.has(n.id) || !n.filePath) continue;
        const target = fileByPath.get(n.filePath.replace(/^\.\//, ''));
        if (target) out.add(target);
      }
    }
    return out.size > 0 ? out : null;
  }, [highlightIds, layer, memoryNodes, filteredCodeFiles]);

  const filtersActive =
    (layer !== 'code' && hiddenRegions.size > 0) ||
    (layer !== 'memory' &&
      (hiddenLangs.size > 0 ||
        codeQuery.trim().length > 0 ||
        appliedCodeQuery.trim().length > 0));
  const showEmpty = Boolean(
    activeGraph && !loading && memoryNodes.length === 0 && codeFiles.length === 0,
  );
  const noCodeButMemory = Boolean(
    activeGraph &&
      !loading &&
      layer === 'code' &&
      codeFiles.length === 0 &&
      memoryNodes.length > 0 &&
      !filtersActive,
  );
  const showFilteredEmpty = Boolean(
    activeGraph &&
      !loading &&
      !showEmpty &&
      !noCodeButMemory &&
      listNodes.length === 0,
  );
  const layerTotal =
    layer === 'memory'
      ? activeGraph?.total ?? memoryNodes.length
      : layer === 'code'
        ? code?.totalFiles ?? codeFiles.length
        : (activeGraph?.total ?? memoryNodes.length) + (code?.totalFiles ?? codeFiles.length);
  const listShown = listNodes.length;
  const listTotal = Math.max(layerTotal, listShown);
  const renderedListNodes = useMemo(() => {
    const memoryRows = listNodes.filter((n) => n.layer !== 'code');
    const codeRows = listNodes.filter((n) => n.layer === 'code');
    let rendered = [
      ...memoryRows.slice(0, MAX_LIST_RENDER),
      ...(layer !== 'memory' ? codeRows.slice(0, MAX_LIST_RENDER) : []),
    ];
    const selectedRow = selectedId ? listNodes.find((n) => n.id === selectedId) : undefined;
    if (selectedRow && !rendered.some((n) => n.id === selectedRow.id)) {
      rendered = [selectedRow, ...rendered.slice(0, Math.max(0, rendered.length - 1))];
    }
    return rendered;
  }, [listNodes, layer, selectedId]);

  return (
    <div className={cx('brain-view', hasInspector && 'has-inspector')} aria-busy={loading}>
      <BrainScene
        nodes={sceneNodes}
        edges={sceneEdges}
        selectedId={selectedId}
        hiddenRegions={hiddenRegions}
        showSemantic={showSemantic}
        showLabels={showLabels}
        autoRotate={autoRotate}
        highlightIds={sceneHighlight}
        labels={labels}
        focusNonce={focusNonce}
        resetNonce={resetNonce}
        panelLabelledBy={`brain-tab-${project.id}`}
        onSelect={handleSceneSelect}
        onAutoRotatePause={handleAutoRotatePause}
      />

      {error && activeGraph && (
        <div className="brain-refresh-error glass" role="alert">
          <InlineError
            message={`${t('brain.loadError')} ${error}`}
            onRetry={() => setReloadTick((n) => n + 1)}
          />
        </div>
      )}
      {loading && activeGraph && (
        <div className="brain-refresh-status glass" role="status">
          <Spinner size={12} />
          <span>{t('brain.refreshing')}</span>
        </div>
      )}

      {/* ------------------------------------------------------------ top bar */}
      <div className="brain-top">
        <div className="brain-top-left">
          <div className="brain-tabs" role="tablist" aria-label={t('brain.tabsLabel')} onKeyDown={onTabKeyDown}>
            <div className="brain-tabs-list">
              {openProjects.map((p) => {
                const active = p.id === project.id;
                return (
                  <div key={p.id} className={cx('brain-tab', active && 'is-active')}>
                    <button
                      type="button"
                      role="tab"
                      id={`brain-tab-${p.id}`}
                      aria-selected={active}
                      aria-controls="brain-scene-panel"
                      tabIndex={active ? 0 : -1}
                      className="brain-tab-main"
                      title={p.rootPath ?? p.name}
                      onClick={() => openGraph(p)}
                    >
                      <span className="brain-tab-initial" aria-hidden="true">
                        {p.name.slice(0, 1).toUpperCase()}
                      </span>
                      <span className="brain-tab-name">{p.name}</span>
                    </button>
                    {openProjects.length > 1 && (
                      <button
                        type="button"
                        className="brain-tab-close"
                        aria-label={t('brain.tabClose', { name: p.name })}
                        onClick={() => closeGraphTab(p.id)}
                      >
                        <X size={12} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
            {availableProjects.length > 0 && (
              <div className="brain-tab-add-wrap" ref={tabsRef}>
                <button
                  ref={addBtnRef}
                  type="button"
                  className="brain-tab-add"
                  aria-haspopup="menu"
                  aria-controls="brain-tab-menu"
                  aria-expanded={addOpen}
                  disabled={openIds.length >= MAX_OPEN_GRAPHS}
                  title={
                    openIds.length >= MAX_OPEN_GRAPHS
                      ? t('brain.tabLimit', { count: MAX_OPEN_GRAPHS })
                      : t('brain.tabAddTitle')
                  }
                  onClick={() => {
                    if (openIds.length < MAX_OPEN_GRAPHS) setAddOpen((v) => !v);
                  }}
                >
                  <Plus size={13} aria-hidden="true" />
                  {t('brain.tabOpen')}
                </button>
                {addOpen && (
                  <div
                    ref={menuRef}
                    id="brain-tab-menu"
                    className="brain-tab-menu"
                    role="menu"
                    aria-label={t('brain.tabAddTitle')}
                    onKeyDown={(e) => {
                      const items = Array.from(
                        e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'),
                      );
                      if (items.length === 0) return;
                      const idx = items.indexOf(document.activeElement as HTMLButtonElement);
                      let next: number | null = null;
                      if (e.key === 'ArrowDown') next = (idx + 1 + items.length) % items.length;
                      else if (e.key === 'ArrowUp') next = (idx - 1 + items.length) % items.length;
                      else if (e.key === 'Home') next = 0;
                      else if (e.key === 'End') next = items.length - 1;
                      else if (e.key === 'Escape') {
                        e.preventDefault();
                        e.stopPropagation();
                        setAddOpen(false);
                        addBtnRef.current?.focus();
                        return;
                      } else if (e.key === 'Tab') {
                        setAddOpen(false);
                        return;
                      }
                      if (next !== null) {
                        e.preventDefault();
                        items[next]?.focus();
                      }
                    }}
                  >
                    {availableProjects.map((p) => (
                      <button
                        key={p.id}
                        type="button"
                        role="menuitem"
                        className="brain-tab-menu-item"
                        onClick={() => openGraph(p)}
                      >
                        <span className="brain-tab-initial" aria-hidden="true">
                          {p.name.slice(0, 1).toUpperCase()}
                        </span>
                        <span className="brain-tab-menu-text">
                          <span className="brain-tab-name">{p.name}</span>
                          <span className="brain-tab-menu-path">{p.rootPath ?? t('project.noRoot')}</span>
                        </span>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            )}
          </div>
          <div className="brain-heading">
            <h1 className="brain-title">{t('brain.title')}</h1>
            <p className="brain-subtitle">{t('brain.subtitle')}</p>
          </div>
          <div className="brain-chips" aria-label={t('brain.statsLabel')}>
            <span className="graph-chip">
              <span className="graph-chip-dot" style={{ background: '#a78bfa', boxShadow: '0 0 10px rgba(167,139,250,0.85)' }} aria-hidden="true" />
              <strong>{formatNumber(nodeCount, lang)}</strong> {t('brain.chip.nodes')}
            </span>
            <span className="graph-chip">
              <span className="graph-chip-dot" style={{ background: '#22d3ee', boxShadow: '0 0 10px rgba(34,211,238,0.85)' }} aria-hidden="true" />
              <strong>{formatNumber(edgeCount, lang)}</strong> {t('brain.chip.edges')}
            </span>
            <span className="graph-chip">
              <span className="graph-chip-dot" style={{ background: '#34d399', boxShadow: '0 0 10px rgba(52,211,153,0.85)' }} aria-hidden="true" />
              <strong>{verifiedPct}</strong> {t('brain.chip.verified')}
            </span>
            <span className="graph-chip">
              <span className="graph-chip-dot" style={{ background: '#f59e0b', boxShadow: '0 0 10px rgba(245,158,11,0.85)' }} aria-hidden="true" />
              <strong>{packs ?? '—'}</strong> {t('brain.chip.packs')}
            </span>
          </div>
        </div>
        <div className="brain-top-right">
          <SearchBox projectId={project.id} onSelect={handleSelectAndFocus} onResults={handleSearchResults} />
          <button type="button" className="btn btn-primary brain-add-btn" onClick={onAddMemory}>
            <Plus size={16} aria-hidden="true" />
            <span>{t('brain.addMemory')}</span>
          </button>
        </div>
      </div>

      {/* ------------------------------------------------------------ legend */}
      <aside className="brain-legend glass" aria-label={t('brain.legendTitle')}>
        <div className="legend-head">
          <span className="legend-title">{t('brain.layersLabel')}</span>
        </div>
        <div className="legend-layers" role="group" aria-label={t('brain.layersLabel')}>
          {(['memory', 'code', 'both'] as const).map((value) => (
            <button
              key={value}
              type="button"
              className={cx('legend-layer-btn', layer === value && 'is-active')}
              aria-pressed={layer === value}
              onClick={() => setLayer(value)}
            >
              {value === 'memory'
                ? t('brain.layerMemory')
                : value === 'code'
                  ? t('brain.layerCode')
                  : t('brain.layerBoth')}
            </button>
          ))}
        </div>

        {layer !== 'code' && (
          <>
            <div className="legend-head legend-subhead">
              <span className="legend-title">{t('brain.legendTitle')}</span>
              {hiddenRegions.size > 0 && (
                <button
                  type="button"
                  className="legend-reset"
                  onClick={() => setHiddenRegions(new Set())}
                >
                  {t('brain.legendShowAll')}
                </button>
              )}
            </div>
            <ul className="legend-list">
              {REGIONS.map((region) => {
                const hidden = hiddenRegions.has(region);
                const count = regionCounts.get(region) ?? 0;
                const color = REGION_COLOR[region];
                const name = t(regionNameKey(region));
                return (
                  <li key={region}>
                    <button
                      type="button"
                      className={cx('legend-item', hidden && 'is-off')}
                      aria-pressed={!hidden}
                      onClick={() => toggleRegion(region)}
                      title={
                        hidden
                          ? t('brain.regionHidden', { region: name })
                          : `${t(regionHintKey(region))} — ${t('brain.legendTitle')}`
                      }
                    >
                      <span
                        className="legend-dot"
                        style={{
                          background: hidden ? 'transparent' : color,
                          borderColor: color,
                          boxShadow: hidden ? 'none' : `0 0 9px ${hexToRgba(color, 0.75)}`,
                        }}
                        aria-hidden="true"
                      />
                      <span className="legend-name">{name}</span>
                      <span className="legend-hint">{t(regionHintKey(region))}</span>
                      <span className="legend-count">{count}</span>
                    </button>
                  </li>
                );
              })}
            </ul>
          </>
        )}

        {layer !== 'memory' && (
          <div className="legend-code">
            <div className="legend-code-head">
              <span className="legend-title">{t('brain.codeTitle')}</span>
              <span className="legend-code-count">
                {formatNumber(filteredCodeFiles.length, lang)}/
                {formatNumber(code?.totalFiles ?? codeFiles.length, lang)}
              </span>
            </div>
            {codeFiles.length > 0 ? (
              <>
                <input
                  type="search"
                  className="legend-code-filter"
                  value={codeQuery}
                  onChange={(e) => setCodeQuery(e.target.value)}
                  placeholder={t('brain.codeFilterPlaceholder')}
                  aria-label={t('brain.codeFilterAria')}
                />
                <ul className="legend-list legend-lang-list">
                  {languageCounts.map(([name, count]) => {
                    const hidden = hiddenLangs.has(name);
                    const color = langColor(name);
                    return (
                      <li key={name}>
                        <button
                          type="button"
                          className={cx('legend-item', hidden && 'is-off')}
                          aria-pressed={!hidden}
                          onClick={() => toggleLang(name)}
                          title={`${name} — ${t('brain.codeTitle')}`}
                        >
                          <span
                            className="legend-dot"
                            style={{
                              background: hidden ? 'transparent' : color,
                              borderColor: color,
                              boxShadow: hidden ? 'none' : `0 0 9px ${hexToRgba(color, 0.75)}`,
                            }}
                            aria-hidden="true"
                          />
                          <span className="legend-name">{name}</span>
                          <span className="legend-count">{count}</span>
                        </button>
                      </li>
                    );
                  })}
                </ul>
                <p
                  className="legend-code-foot"
                  title={
                    code
                      ? t('brain.codeRaw', {
                          symbols: formatNumber(code.totalSymbols, lang),
                          rawEdges: formatNumber(code.rawEdges, lang),
                        })
                      : undefined
                  }
                >
                  {t('brain.codeStats', {
                    files: formatNumber(filteredCodeFiles.length, lang),
                    links: formatNumber(visibleCodeLinkCount, lang),
                  })}
                </p>
                {code && code.shownFiles < code.totalFiles && (
                  <p className="legend-code-note">
                    {t('brain.codeCapped', {
                      shown: formatNumber(code.shownFiles, lang),
                      total: formatNumber(code.totalFiles, lang),
                    })}
                  </p>
                )}
                {code && code.shownEdges < code.totalEdges && (
                  <p className="legend-code-note">
                    {t('brain.codeEdgesCapped', {
                      shown: formatNumber(code.shownEdges, lang),
                      total: formatNumber(code.totalEdges, lang),
                    })}
                  </p>
                )}
              </>
            ) : loading ? (
              <div className="legend-code-empty" role="status">
                <Spinner size={13} />
                <p>{t('brain.loading')}</p>
              </div>
            ) : (
              <div className="legend-code-empty">
                <p>{t('brain.codeEmpty')}</p>
                <button type="button" className="btn btn-ghost btn-sm" onClick={openCodeSettings}>
                  {t('brain.codeIndexAction')}
                </button>
              </div>
            )}
          </div>
        )}
      </aside>

      {/* ------------------------------------------------------------ dock */}
      <div className="brain-dock glass" role="toolbar" aria-label={t('brain.viewControls')}>
        <DockButton
          icon={<RotateCcw size={16} aria-hidden="true" />}
          label={t('brain.dockReset')}
          onClick={() => setResetNonce((n) => n + 1)}
        />
        <DockButton
          icon={<Orbit size={16} aria-hidden="true" />}
          label={t('brain.dockRotate')}
          active={autoRotate}
          pressed={autoRotate}
          onClick={() => setAutoRotate((v) => !v)}
        />
        <span className="dock-sep" aria-hidden="true" />
        <DockButton
          icon={<Type size={16} aria-hidden="true" />}
          label={t('brain.dockLabels')}
          active={showLabels}
          pressed={showLabels}
          onClick={() => setShowLabels((v) => !v)}
        />
        <DockButton
          icon={<Share2 size={16} aria-hidden="true" />}
          label={t('brain.dockSemantic')}
          active={showSemantic}
          pressed={showSemantic}
          onClick={() => setShowSemantic((v) => !v)}
        />
        <span className="dock-sep" aria-hidden="true" />
        <DockButton
          icon={<Crosshair size={16} aria-hidden="true" />}
          label={t('brain.dockFocus')}
          disabled={!selectedSceneNode}
          onClick={() => setFocusNonce((n) => n + 1)}
        />
        <DockButton
          icon={<List size={16} aria-hidden="true" />}
          label={listOpen ? t('brain.listHide') : t('brain.listView')}
          active={listOpen}
          pressed={listOpen}
          onClick={() => setListOpen((v) => !v)}
        />
      </div>

      <div className="brain-hint" aria-hidden="true">
        <span className="brain-hint-dot" />
        {t('brain.hint')}
      </div>

      {/* UX-A11Y-LIST: accessible list fallback (keyboard-first, no 2D canvas) */}
      {listOpen && (
        <div
          ref={listRef}
          className="brain-node-list glass"
          role="listbox"
          aria-label={t('brain.nodesLabel')}
          onKeyDown={(e) => {
            const opts = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="option"]'));
            const idx = opts.indexOf(document.activeElement as HTMLButtonElement);
            if (idx < 0) return;
            if (e.key === 'ArrowDown' && opts[idx + 1]) { e.preventDefault(); opts[idx + 1].focus(); }
            else if (e.key === 'ArrowUp' && opts[idx - 1]) { e.preventDefault(); opts[idx - 1].focus(); }
            else if (e.key === 'Home' && opts[0]) { e.preventDefault(); opts[0].focus(); }
            else if (e.key === 'End' && opts[opts.length - 1]) {
              e.preventDefault();
              opts[opts.length - 1].focus();
            } else if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              const id = opts[idx].dataset.nodeId;
              if (id) handleSelectAndFocus(id);
            }
          }}
        >
          {activeGraph && (
            <p className="brain-node-list-count">
              {t('brain.shownOf', {
                shown: formatNumber(listShown, lang),
                total: formatNumber(listTotal, lang),
              })}
            </p>
          )}
          {listNodes.length === 0 && (
            <p className="brain-node-list-empty">
              {loading
                ? t('brain.loading')
                : showEmpty
                  ? t('brain.emptyTitle')
                  : noCodeButMemory
                    ? t('brain.codeEmpty')
                    : filtersActive
                      ? t('brain.filteredEmptyTitle')
                      : t('brain.emptyTitle')}
            </p>
          )}
          {listNodes.length > renderedListNodes.length && (
            <p className="brain-node-list-note">
              {t('brain.listTruncated', {
                shown: formatNumber(renderedListNodes.length, lang),
                total: formatNumber(listNodes.length, lang),
              })}
            </p>
          )}
          {renderedListNodes.map((n) => (
            <button
              key={n.id}
              type="button"
              role="option"
              aria-selected={n.id === selectedId}
              tabIndex={n.id === (selectedId ?? renderedListNodes[0]?.id) ? 0 : -1}
              data-node-id={n.id}
              className={cx(
                'brain-node-option',
                n.layer === 'code' && 'is-code',
                n.id === selectedId && 'is-selected',
              )}
              onClick={() => handleSelectAndFocus(n.id)}
            >
              {n.layer === 'code' ? (
                <>
                  <span
                    className="brain-node-option-lang"
                    style={{ color: langColor(n.lang ?? '') }}
                  >
                    {n.lang}
                  </span>
                  <span className="brain-node-option-title">{n.title}</span>
                  <span>{t('brain.lines', { count: formatNumber(n.lines ?? 0, lang) })}</span>
                </>
              ) : (
                <>
                  <span>{t(regionNameKey(n.region))}</span>
                  <span className="brain-node-option-title">{n.title}</span>
                  <span>{t(kindNameKey(n.kind))} · {t(statusNameKey(n.status))}</span>
                </>
              )}
            </button>
          ))}
        </div>
      )}

      {/* ------------------------------------------------------------ inspector */}
      {selectedMemory && (
        <DetailPanel
          className="brain-inspector"
          projectId={project.id}
          nodeId={selectedMemory.id}
          refreshKey={refreshKey + reloadTick}
          onClose={() => setSelectedId(null)}
          onSelectNode={handleSelectAndFocus}
        />
      )}
      {selectedCode && code && (
        <CodeInspector
          key={`${project.id}:${selectedCode.id}`}
          projectId={project.id}
          file={selectedCode}
          code={code}
          memoryNodes={memoryNodes}
          onClose={() => setSelectedId(null)}
          onSelectFile={handleSelectAndFocus}
          onSelectMemory={handleSelectAndFocus}
          onOpenCode={openCodeSettings}
        />
      )}

      {/* ------------------------------------------------------------ states */}
      {loading && !activeGraph && (
        <div className="brain-center-state" role="status">
          <div className="glass brain-state-card">
            <Spinner size={20} />
            <span>{t('brain.loading')}</span>
          </div>
        </div>
      )}

      {error && !activeGraph && (
        <div className="brain-center-state">
          <div className="glass brain-state-card brain-state-error">
            <InlineError
              message={`${t('brain.loadError')} ${error}`}
              onRetry={() => setReloadTick((n) => n + 1)}
            />
          </div>
        </div>
      )}

      {showEmpty && (
        <div className="brain-empty-wrap">
          <div className="brain-empty glass">
            <span className="brain-empty-icon" aria-hidden="true">
              <Sparkles size={22} />
            </span>
            <h2 className="brain-empty-title">{t('brain.emptyTitle')}</h2>
            <p className="brain-empty-desc">{t('brain.emptyDesc')}</p>
            <div className="brain-empty-actions">
              <button type="button" className="btn btn-primary" onClick={onAddMemory}>
                <Plus size={15} aria-hidden="true" />
                {t('brain.addMemory')}
              </button>
              <button
                type="button"
                className="btn btn-ghost"
                onClick={() => void handleDemo()}
                disabled={demoBusy}
              >
                {demoBusy ? <Spinner size={14} /> : <Eraser size={15} aria-hidden="true" />}
                {t('brain.emptyDemo')}
              </button>
              <button type="button" className="btn btn-ghost" onClick={() => onNavigate('connect')}>
                <Focus size={15} aria-hidden="true" />
                {t('brain.emptyConnect')}
              </button>
            </div>
          </div>
        </div>
      )}

      {(noCodeButMemory || showFilteredEmpty) && (
        <div className="brain-empty-wrap brain-empty-wrap-soft">
          <div className="brain-empty glass">
            <span className="brain-empty-icon" aria-hidden="true">
              {noCodeButMemory ? <Focus size={22} /> : <Eraser size={22} />}
            </span>
            <h2 className="brain-empty-title">
              {noCodeButMemory ? t('brain.codeEmpty') : t('brain.filteredEmptyTitle')}
            </h2>
            <p className="brain-empty-desc">
              {noCodeButMemory ? t('brain.codeEmptyDesc') : t('brain.filteredEmptyDesc')}
            </p>
            <div className="brain-empty-actions">
              {noCodeButMemory && (
                <button type="button" className="btn btn-primary" onClick={() => setLayer('memory')}>
                  {t('brain.layerMemory')}
                </button>
              )}
              {showFilteredEmpty && (
                <button type="button" className="btn btn-primary" onClick={clearFilters}>
                  {t('brain.clearFilters')}
                </button>
              )}
              {noCodeButMemory && (
                <button type="button" className="btn btn-ghost" onClick={openCodeSettings}>
                  {t('brain.codeIndexAction')}
                </button>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function DockButton({
  icon,
  label,
  onClick,
  active,
  pressed,
  disabled,
}: {
  icon: React.ReactNode;
  label: string;
  onClick: () => void;
  active?: boolean;
  pressed?: boolean;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      className={cx('dock-btn', active && 'is-active')}
      onClick={onClick}
      disabled={disabled}
      aria-label={label}
      aria-pressed={pressed}
      title={label}
    >
      {icon}
      <span className="dock-label">{label}</span>
    </button>
  );
}
