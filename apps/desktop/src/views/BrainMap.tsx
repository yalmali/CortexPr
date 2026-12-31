import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  Camera,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Crosshair,
  Eraser,
  Eye,
  Focus,
  Folder,
  Orbit,
  Plus,
  RotateCcw,
  Share2,
  Sparkles,
  Type,
  X,
  ZoomIn,
  ZoomOut,
  type LucideIcon,
} from 'lucide-react';
import { BRAIN_ATLAS_MANIFEST } from '../brain/brain-atlas.generated';
import { linkCounts } from '../linkReason';
import { ambientPulseEdges, ambientWebEdges, selectionCascade } from '../brain/edges';
import { LAYOUT_VERSION } from '../brain/layout';
import { mapMemoryToWorld, nearestAtlasSlot, worldAnchorFor } from '../brain/world';
import { BrainScene, type BrainViewPreset, type SceneLabels } from '../components/BrainScene';
import { fetchGraph, fetchOverview, peekGraph, peekOverview } from '../dataCache';
import { CodeInspector } from '../components/CodeInspector';
import { DetailPanel } from '../components/DetailPanel';
import { SearchBox } from '../components/SearchBox';
import { InlineError, Spinner } from '../components/ui';
import {
  baseName,
  buildCodeModules,
  codeNeighbors,
  egoLayout,
  moduleFilesLayout,
  moduleKeyFor,
  moduleLinks,
  moduleOverviewLayout,
  partitionCodeFiles,
  pathInModule,
  strongestNeighbors,
  type CodeModule,
  type CodeNeighbor,
  type ModuleLink,
} from '../codeLayout';
import {
  useI18n,
  kindNameKey,
  regionHintKey,
  regionNameKey,
  statusNameKey,
  type TKey,
} from '../i18n';
import { useToast } from '../toast';
import { useOpenCodeMissing } from '../useOpenCodeMissing';
import { FLOW_COLOR, REGIONS, REGION_COLOR, langColor } from '../theme';
import type {
  CodeGraphEdge,
  CodeGraphFile,
  GraphData,
  GraphEdge,
  GraphNode,
  Overview,
  Project,
  Region,
  ViewId,
} from '../types';
import {
  cx,
  formatNumber,
  formatPercent,
  hexToRgba,
  normalizeError,
  onTabListKey,
  userError,
} from '../utils';

export interface BrainSelection {
  id: string;
  nonce: number;
}

type BrainLayer = 'memory' | 'code' | 'both';
type CodeEdgeMode = 'hidden' | 'selected' | 'all';

const TURN_STEP = Math.PI / 8;
const ZOOM_STEP = 1.25;
/** What dragging and the wheel do, as buttons (WCAG 2.5.7). */
const MOVES: Array<{ key: TKey; Icon: LucideIcon; turn: number; zoom: number }> = [
  { key: 'brain.turnLeft', Icon: ChevronLeft, turn: TURN_STEP, zoom: 1 },
  { key: 'brain.turnRight', Icon: ChevronRight, turn: -TURN_STEP, zoom: 1 },
  { key: 'brain.zoomIn', Icon: ZoomIn, turn: 0, zoom: 1 / ZOOM_STEP },
  { key: 'brain.zoomOut', Icon: ZoomOut, turn: 0, zoom: ZOOM_STEP },
];

/** Camera presets offered by the Views dock menu (accessible buttons). */
const VIEW_PRESETS = ['fit', 'lateral-l', 'lateral-r', 'anterior', 'superior'] as const;
const VIEW_PRESET_KEYS: Record<BrainViewPreset, TKey> = {
  fit: 'brain.viewFit',
  'lateral-l': 'brain.viewLateralL',
  'lateral-r': 'brain.viewLateralR',
  anterior: 'brain.viewAnterior',
  superior: 'brain.viewSuperior',
};

const OPEN_GRAPHS_KEY = 'cortex.openGraphs';
const LAYER_KEY = 'cortex.brainLayer';
const EDGE_MODE_KEY = 'cortex.brainEdges';
const MAX_OPEN_GRAPHS = 8;
/** Linked memories drawn around a selected file; the Inspector lists them all. */
const MAX_EGO_MEMORIES = 6;
const NO_HIDDEN_REGIONS: Set<Region> = new Set();

function readEdgeMode(): CodeEdgeMode {
  try {
    const raw = localStorage.getItem(EDGE_MODE_KEY);
    if (raw === 'hidden' || raw === 'selected' || raw === 'all') return raw;
  } catch {
    /* storage unavailable */
  }
  return 'selected';
}

/** Rows shown in one list; the search finds the rest. */
const LIST_ROW_CAP = 200;

function moduleLabelName(key: string): string {
  const parts = key.split('/').filter(Boolean);
  return parts.length <= 2 ? key : parts.slice(-2).join('/');
}

function moduleGraphNode(
  module: CodeModule,
  pos: [number, number, number],
  memoryCount: number,
): GraphNode {
  return {
    id: `module:${module.key}`,
    kind: 'file',
    title: module.key,
    shortName: moduleLabelName(module.key),
    summary: '',
    status: 'indexed',
    confidence: 1,
    region: 'parietal',
    pos,
    importance: Math.min(1, 0.48 + Math.log10(module.count + 1) / 4),
    degree: module.count,
    tags: [module.dominantLang],
    filePath: null,
    sourceUrl: null,
    createdAt: 0,
    updatedAt: 0,
    accessCount: 0,
    layer: 'module',
    color: langColor(module.dominantLang),
    lang: module.dominantLang,
    lines: module.lines,
    symbols: module.symbols,
    moduleKey: module.key,
    fileCount: module.count,
    memoryCount,
  };
}

function fileGraphNode(
  file: CodeGraphFile,
  pos: [number, number, number],
  moduleKey: string,
  memoryCount: number,
): GraphNode {
  return {
    id: file.id,
    kind: 'file',
    title: file.path,
    shortName: baseName(file.path),
    summary: '',
    status: 'indexed',
    confidence: 1,
    region: 'parietal',
    pos,
    importance: codeNodeImportance(file.symbols, file.degree),
    degree: file.degree,
    tags: [file.lang],
    filePath: file.path,
    sourceUrl: null,
    createdAt: 0,
    updatedAt: 0,
    accessCount: 0,
    layer: 'code',
    color: langColor(file.lang),
    lang: file.lang,
    lines: file.lines,
    symbols: file.symbols,
    moduleKey,
    memoryCount,
  };
}

/** Two `mod.rs` on screen need their folder to be told apart. */
function disambiguateLabels(nodes: GraphNode[]): GraphNode[] {
  const seen = new Map<string, number>();
  for (const n of nodes) {
    if (n.layer === 'code' && n.shortName) seen.set(n.shortName, (seen.get(n.shortName) ?? 0) + 1);
  }
  return nodes.map((n) =>
    n.layer === 'code' && n.shortName && (seen.get(n.shortName) ?? 0) > 1
      ? { ...n, shortName: n.title.split('/').slice(-2).join('/') }
      : n,
  );
}

function normalizePath(path: string): string {
  return path.replace(/^\.\//, '');
}

function moduleSceneEdges(links: readonly ModuleLink[], visibleIds: ReadonlySet<string>): GraphEdge[] {
  const strongest = Math.log1p(Math.max(1, ...links.map((l) => l.calls + l.imports)));
  const out: GraphEdge[] = [];
  links.forEach((link, i) => {
    const source = `module:${link.source}`;
    const target = `module:${link.target}`;
    if (!visibleIds.has(source) || !visibleIds.has(target)) return;
    out.push({
      id: 3_000_000 + i,
      source,
      target,
      relation: link.calls > 0 && link.calls >= link.imports ? 'calls' : 'imports',
      weight: Math.log1p(link.calls + link.imports) / strongest,
      semantic: false,
      note: null,
      layer: 'code',
    });
  });
  return out;
}

function fileSceneEdge(e: CodeGraphEdge, seq: number, focusId?: string): GraphEdge {
  return {
    id: 1_000_000 + seq,
    source: e.source,
    target: e.target,
    relation: e.calls > 0 && e.calls >= e.imports ? 'calls' : 'imports',
    weight: e.weight,
    semantic: false,
    note: null,
    layer: 'code',
    flow: e.source === focusId ? 'out' : e.target === focusId ? 'in' : undefined,
  };
}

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
  // A retry skips the cache once; later loads may use it again.
  const forcedGraphRef = useRef(0);
  const forcedOverviewRef = useRef(0);
  const seqRef = useRef(0);
  const graphRef = useRef<GraphData | null>(null);
  const pendingFocusRef = useRef<string | null>(null);
  const codeSearchRef = useRef<HTMLInputElement | null>(null);
  const hoverRef = useRef<((id: string | null) => void) | null>(null);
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
  // Auto-rotate is OFF by default (WCAG 2.2.2 — pause/stop/hide): motion the
  // user did not ask for must not start on its own. The dock keeps the toggle.
  const [autoRotate, setAutoRotate] = useState(false);
  const [xray, setXray] = useState(false);
  const [highlightIds, setHighlightIds] = useState<Set<string> | null>(null);
  const [demoBusy, setDemoBusy] = useState(false);
  const [layer, setLayer] = useState<BrainLayer>(() => readBrainLayer());
  const layerRef = useRef<BrainLayer>(layer);
  layerRef.current = layer;
  const [hiddenLangs, setHiddenLangs] = useState<Set<string>>(new Set());
  const [codeQuery, setCodeQuery] = useState('');
  const [appliedCodeQuery, setAppliedCodeQuery] = useState('');
  const [edgeMode, setEdgeMode] = useState<CodeEdgeMode>(() => readEdgeMode());
  const [activeModule, setActiveModule] = useState<string | null>(null);
  const [expandedModules, setExpandedModules] = useState<Set<string>>(new Set());
  /** Folders closed by hand while a filter holds all of them open. */
  const [foldedModules, setFoldedModules] = useState<Set<string>>(new Set());
  const [openIds, setOpenIds] = useState<string[]>(() => readOpenGraphIds());
  const [addOpen, setAddOpen] = useState(false);
  const tabsRef = useRef<HTMLDivElement | null>(null);
  // Camera presets (Views dock menu). A preset survives layer switches —
  // Memory/Code/Both are visibility filters of the same world.
  const [preset, setPreset] = useState<{ name: BrainViewPreset; nonce: number } | null>(null);
  const [presetOpen, setPresetOpen] = useState(false);
  const [nudge, setNudge] = useState<{ turn: number; zoom: number; nonce: number } | null>(null);
  const move = useCallback((turn: number, zoom: number) => {
    setNudge((prev) => ({ turn, zoom, nonce: (prev?.nonce ?? 0) + 1 }));
  }, []);
  const presetWrapRef = useRef<HTMLDivElement | null>(null);
  const presetBtnRef = useRef<HTMLButtonElement | null>(null);
  const presetMenuRef = useRef<HTMLDivElement | null>(null);
  const treeRef = useRef<HTMLDivElement | null>(null);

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

  useEffect(() => {
    try {
      localStorage.setItem(EDGE_MODE_KEY, edgeMode);
    } catch {
      /* storage unavailable */
    }
  }, [edgeMode]);

  useEffect(() => {
    if (!activeModule) return;
    setExpandedModules((prev) => {
      if (prev.has(activeModule)) return prev;
      const next = new Set(prev);
      next.add(activeModule);
      return next;
    });
  }, [activeModule]);

  // Debounce path filtering so each keystroke does not rebuild the 3D graph.
  useEffect(() => {
    if (codeQuery === appliedCodeQuery) return;
    const timer = window.setTimeout(() => setAppliedCodeQuery(codeQuery), 120);
    return () => window.clearTimeout(timer);
  }, [codeQuery, appliedCodeQuery]);

  // A folder folded under one filter is not folded under the next.
  useEffect(() => {
    if (!appliedCodeQuery) setFoldedModules(new Set());
  }, [appliedCodeQuery]);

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

  // Views (camera preset) menu: same open/close contract as the project menu.
  useEffect(() => {
    if (!presetOpen) return;
    const onDocDown = (event: MouseEvent) => {
      if (presetWrapRef.current && !presetWrapRef.current.contains(event.target as Node)) {
        setPresetOpen(false);
      }
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setPresetOpen(false);
        presetBtnRef.current?.focus();
      }
    };
    document.addEventListener('mousedown', onDocDown);
    document.addEventListener('keydown', onKey);
    const focusTimer = window.setTimeout(() => {
      presetMenuRef.current
        ?.querySelector<HTMLButtonElement>('[role="menuitem"]')
        ?.focus();
    }, 0);
    return () => {
      window.clearTimeout(focusTimer);
      document.removeEventListener('mousedown', onDocDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [presetOpen]);

  const applyViewPreset = useCallback((name: BrainViewPreset) => {
    setPresetOpen(false);
    setPreset((prev) => ({ name, nonce: (prev?.nonce ?? 0) + 1 }));
    presetBtnRef.current?.focus();
  }, []);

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
    setActiveModule(null);
    setExpandedModules(new Set());
    setFoldedModules(new Set());
    setHighlightIds(null);
    setError(null);
    setLoading(true);
    setResetNonce((n) => n + 1);
  }, [project.id]);

  // The graph is fetched once per (project, refreshKey) with code included
  // and cached at module level (dataCache): layer toggles and Brain Map
  // remounts reuse it and filter client-side, instead of re-downloading the
  // whole payload. A local retry (a new reloadTick) forces a refetch.
  useEffect(() => {
    const seq = ++seqRef.current;
    const applyGraph = (res: GraphData) => {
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
        const pendingIsCode = isCodeId(pending);
        if (pendingIsCode) {
          const file = codeFiles.find((f) => f.id === pending);
          if (file) {
            const key = moduleKeyFor(codeFiles, file.id);
            setActiveModule(key);
            setExpandedModules((prev) => {
              if (prev.has(key)) return prev;
              const next = new Set(prev);
              next.add(key);
              return next;
            });
          }
        }
        // In Both keep the whole brain + module orbit framed so the single
        // touches bridge stays visible; focusing a memory node would zoom it
        // under the Inspector.
        if (pendingIsCode || layerRef.current !== 'both') {
          setFocusNonce((n) => n + 1);
        }
      } else if (pending) {
        pendingFocusRef.current = null;
      }
      setSelectedId((cur) => (cur && hasNode(cur) ? cur : null));
    };

    const force = reloadTick !== forcedGraphRef.current;
    forcedGraphRef.current = reloadTick;
    if (!force) {
      const cached = peekGraph(project.id, refreshKey);
      if (cached) {
        setError(null);
        applyGraph(cached);
        return;
      }
    }
    setLoading(true);
    setError(null);
    fetchGraph(project.id, refreshKey, force)
      .then((res) => {
        if (seq !== seqRef.current) return;
        applyGraph(res);
      })
      .catch((err) => {
        if (seq !== seqRef.current) return;
        setError(normalizeError(err));
        setLoading(false);
      });
  }, [project.id, refreshKey, reloadTick]);

  useEffect(() => {
    const force = reloadTick !== forcedOverviewRef.current;
    forcedOverviewRef.current = reloadTick;
    if (!force) {
      const cached = peekOverview(project.id, refreshKey);
      if (cached) {
        setOverview(cached);
        return;
      }
    }
    let cancelled = false;
    fetchOverview(project.id, refreshKey, force)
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
      setLayer('code');
      const file = g?.code?.files.find((f) => f.id === selection.id);
      if (file) {
        const key = moduleKeyFor(g?.code?.files ?? [], file.id);
        setActiveModule(key);
        setExpandedModules((prev) => {
          if (prev.has(key)) return prev;
          const next = new Set(prev);
          next.add(key);
          return next;
        });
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
    const currentLayer = layerRef.current;
    const nextLayer: BrainLayer = isCodeId(selection.id)
      ? 'code'
      : currentLayer === 'code'
        ? 'both'
        : currentLayer;
    if (hasNode) {
      if (nextLayer !== 'both') setFocusNonce((n) => n + 1);
    } else {
      pendingFocusRef.current = selection.id;
    }
  }, [selection]);

  const codeMeta = useCallback(
    (langCode: string, lines: number, symbols: number) =>
      [
        langCode,
        t(lines === 1 ? 'code.lineCountOne' : 'code.lineCount', {
          count: formatNumber(lines, lang),
        }),
        t(symbols === 1 ? 'code.symbolCountOne' : 'code.symbolCount', {
          count: formatNumber(symbols, lang),
        }),
      ].join(' · '),
    [t, lang],
  );

  const labels = useMemo<SceneLabels>(() => {
    const regionNames = {} as Record<Region, string>;
    for (const r of REGIONS) regionNames[r] = t(regionNameKey(r));
    return {
      regionNames,
      kindName: (kind) => t(kindNameKey(kind)),
      statusName: (status) => t(statusNameKey(status)),
      codeMeta,
      fileCount: (count) =>
        count === 1
          ? t('brain.moduleFilesOne')
          : t('brain.moduleFiles', { count: formatNumber(count, lang) }),
      memoryCount: (count) =>
        count === 1
          ? t('brain.linkedMemoriesOne')
          : t('brain.linkedMemories', { count: formatNumber(count, lang) }),
    };
  }, [t, lang, codeMeta]);

  const handleAutoRotatePause = useCallback(() => {
    setAutoRotate(false);
  }, []);

  // APG Tree View keyboard support on the folder tree (and its file rows):
  // Up/Down move between visible rows, Right/Left expand/collapse, Home/End
  // jump to the ends, Enter selects (native button), type-ahead jumps to the
  // next folder starting with the typed character.
  const onTreeKeyDown = useCallback((e: React.KeyboardEvent) => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const tree = treeRef.current;
    if (!tree) return;
    const rows = Array.from(
      tree.querySelectorAll<HTMLButtonElement>('[role="treeitem"]'),
    ).filter((el) => el.offsetParent !== null);
    if (rows.length === 0) return;
    const current = rows.indexOf(document.activeElement as HTMLButtonElement);
    const focusRow = (idx: number) => {
      const row = rows[Math.max(0, Math.min(rows.length - 1, idx))];
      row?.focus();
    };
    const isFolderRow = (el: Element | null) =>
      Boolean(el && el.closest('.code-module') && el.classList.contains('code-module-head'));
    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault();
        focusRow(current < 0 ? 0 : current + 1);
        return;
      case 'ArrowUp':
        e.preventDefault();
        focusRow(current < 0 ? rows.length - 1 : current - 1);
        return;
      case 'Home':
        e.preventDefault();
        focusRow(0);
        return;
      case 'End':
        e.preventDefault();
        focusRow(rows.length - 1);
        return;
      case 'ArrowRight': {
        const el = document.activeElement;
        if (!el || !isFolderRow(el)) return; // files have no children
        e.preventDefault();
        if (el.getAttribute('aria-expanded') === 'false') {
          (el as HTMLButtonElement).click();
        } else {
          const next = rows[current + 1];
          if (next && !isFolderRow(next)) next.focus();
        }
        return;
      }
      case 'ArrowLeft': {
        const el = document.activeElement as HTMLElement | null;
        if (!el) return;
        e.preventDefault();
        if (isFolderRow(el) && el.getAttribute('aria-expanded') === 'true') {
          el.click();
          return;
        }
        const module = el.closest('.code-module');
        module?.querySelector<HTMLButtonElement>('.code-module-head')?.focus();
        return;
      }
      default:
        break;
    }
    // Type-ahead: single printable letter/digit jumps to the next matching row.
    if (e.key.length === 1 && /[a-z0-9]/i.test(e.key)) {
      const needle = e.key.toLowerCase();
      const order = current < 0 ? rows.map((_, i) => i) : [...rows.keys()].slice(current + 1).concat([...rows.keys()].slice(0, current + 1));
      for (const idx of order) {
        if (rows[idx].textContent?.trim().toLowerCase().startsWith(needle)) {
          e.preventDefault();
          rows[idx].focus();
          return;
        }
      }
    }
  }, []);

  const activeGraph = graphProjectId === project.id ? graph : null;
  const memoryNodes = useMemo<GraphNode[]>(() => activeGraph?.nodes ?? [], [activeGraph]);
  const memoryEdges = useMemo<GraphEdge[]>(() => activeGraph?.edges ?? [], [activeGraph]);
  // ONE HRA WORLD: memory somas are mapped from the theoretical
  // `brain_position()` box into the HRA envelope exactly once, here. Memory
  // and Both draw these same world coordinates, so switching layers or
  // filtering never moves a surviving point.
  const worldMemoryNodes = useMemo<GraphNode[]>(
    () => memoryNodes.map((n) => ({ ...n, pos: mapMemoryToWorld(n.pos), shortName: n.title })),
    [memoryNodes],
  );
  // The canvas cannot be read or reached by keyboard: this list can.
  const listedMemories = useMemo(
    () =>
      memoryNodes
        .filter((n) => !hiddenRegions.has(n.region))
        .sort((a, b) => b.importance - a.importance || a.title.localeCompare(b.title)),
    [memoryNodes, hiddenRegions],
  );
  const code = activeGraph?.code;
  const codeFiles = useMemo(() => code?.files ?? [], [code]);
  const codeEdges = useMemo(() => code?.edges ?? [], [code]);
  const selectedCode =
    activeGraph && selectedId ? codeFiles.find((f) => f.id === selectedId) ?? null : null;
  const selectedMemory =
    activeGraph && selectedId && !selectedCode
      ? memoryNodes.find((n) => n.id === selectedId) ?? null
      : null;

  const handleSelectAndFocus = useCallback(
    (id: string) => {
      if (id.startsWith('module:')) {
        const key = id.slice('module:'.length);
        setLayer('code');
        setActiveModule(key);
        setExpandedModules((prev) => {
          if (prev.has(key)) return prev;
          const next = new Set(prev);
          next.add(key);
          return next;
        });
        setSelectedId(null);
        setResetNonce((n) => n + 1);
        return;
      }
      setSelectedId(id);
      if (isCodeId(id)) {
        setLayer('code');
        const file = codeFiles.find((f) => f.id === id);
        if (file) {
          const key = moduleKeyFor(codeFiles, file.id);
          setActiveModule(key);
          setExpandedModules((prev) => {
            if (prev.has(key)) return prev;
            const next = new Set(prev);
            next.add(key);
            return next;
          });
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
        const nextLayer = layer === 'code' ? 'both' : layer;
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
        // In Both keep the whole brain + module cloud framed so the single
        // touches bridge stays visible; focusing a memory node would zoom it
        // under the Inspector.
        if (nextLayer !== 'both') setFocusNonce((n) => n + 1);
        return;
      }
      setFocusNonce((n) => n + 1);
    },
    [codeFiles, appliedCodeQuery, memoryNodes, layer],
  );

  const openModule = useCallback((key: string) => {
    setLayer('code');
    setActiveModule(key);
    setExpandedModules((prev) => new Set(prev).add(key));
    setSelectedId(null);
    setResetNonce((n) => n + 1);
  }, []);

  const handleSceneSelect = useCallback(
    (id: string | null) => {
      if (id === null) {
        setSelectedId(null);
        return;
      }
      if (id.startsWith('module:')) {
        const key = id.slice('module:'.length);
        // In Both a folder opens in the list; the layer and camera stay.
        if (layer === 'both') setExpandedModules((prev) => new Set(prev).add(key));
        else openModule(key);
        return;
      }
      // A memory drawn around a file lives in the memory brain: go there.
      if (isCodeId(id) || layer === 'code') {
        handleSelectAndFocus(id);
        return;
      }
      setSelectedId(id);
    },
    [handleSelectAndFocus, openModule, layer],
  );

  const changeLayer = useCallback((next: BrainLayer) => {
    setLayer(next);
    // The selection is deliberately PRESERVED across layer switches — never
    // silently cleared. The Inspector and the cross-layer chip keep pointing
    // at the same item; Both draws a selected code file as a bridge node at
    // its Code-layer lobe coordinates (see sceneNodes), and a selected memory
    // is drawn natively in Memory/Both.
    // No camera action either: Memory / Code / Both are visibility filters of
    // the same HRA world — the camera pose, target and preset stay untouched.
  }, []);

  const backToModules = useCallback(() => {
    setActiveModule(null);
    setSelectedId(null);
    setResetNonce((n) => n + 1);
  }, []);

  const selectedMemoryOpen = Boolean(selectedMemory);
  // `/` focuses the code navigator search; Escape backs out of a folder focus.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (
        target?.closest(
          'input, textarea, select, [contenteditable="true"], [role="dialog"], [role="menu"]',
        )
      ) {
        return;
      }
      if (event.key === '/' && codeSearchRef.current) {
        event.preventDefault();
        codeSearchRef.current?.focus();
        return;
      }
      if (event.key === '+' || event.key === '-') {
        event.preventDefault();
        move(0, event.key === '+' ? 1 / ZOOM_STEP : ZOOM_STEP);
        return;
      }
      if (event.key === 'Escape' && selectedMemoryOpen) {
        event.preventDefault();
        setSelectedId(null);
        return;
      }
      if (event.key === 'Escape' && !selectedId && layer === 'code' && activeModule) {
        event.preventDefault();
        backToModules();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [layer, selectedId, selectedMemoryOpen, activeModule, backToModules, move]);

  const toggleModule = useCallback(
    (key: string) => {
      const queryActive = appliedCodeQuery.trim().length > 0;
      if (queryActive) {
        // The filter opens every folder; a click only folds this one.
        setFoldedModules((prev) => {
          const next = new Set(prev);
          if (!next.delete(key)) next.add(key);
          return next;
        });
        return;
      }
      const isOpen = expandedModules.has(key);
      if (isOpen) {
        setExpandedModules((prev) => {
          const next = new Set(prev);
          next.delete(key);
          return next;
        });
        if (layer === 'code' && activeModule === key && !selectedCode) {
          setActiveModule(null);
          setResetNonce((n) => n + 1);
        }
        return;
      }
      setExpandedModules((prev) => {
        if (prev.has(key)) return prev;
        const next = new Set(prev);
        next.add(key);
        return next;
      });
      if (layer === 'code' && !selectedCode) {
        setActiveModule(key);
        setSelectedId(null);
        setResetNonce((n) => n + 1);
      }
    },
    [expandedModules, appliedCodeQuery, layer, activeModule, selectedCode],
  );

  // Pointing at a list row lights up the same node in the scene.
  const hoverProps = (id: string) => ({
    onPointerEnter: () => hoverRef.current?.(id),
    onPointerLeave: () => hoverRef.current?.(null),
    onFocus: () => hoverRef.current?.(id),
    onBlur: () => hoverRef.current?.(null),
  });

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
      toast('error', userError(err, t));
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

  // The Inspector survives layer switches (the cross-layer chip and the
  // Both-layer bridge node keep the item reachable); it only closes when the
  // item itself leaves the graph or is excluded by a filter the user set.
  useEffect(() => {
    if (!selectedId || !activeGraph) return;
    if (isCodeId(selectedId)) {
      if (!codeFiles.some((f) => f.id === selectedId)) setSelectedId(null);
      return;
    }
    const node = memoryNodes.find((n) => n.id === selectedId);
    if (!node || hiddenRegions.has(node.region)) setSelectedId(null);
  }, [selectedId, activeGraph, memoryNodes, hiddenRegions, codeFiles]);

  const codeFileById = useMemo(() => new Map(codeFiles.map((f) => [f.id, f])), [codeFiles]);
  const codeFileByPath = useMemo(() => new Map(codeFiles.map((f) => [f.path, f])), [codeFiles]);
  const moduleOf = useMemo(() => partitionCodeFiles(codeFiles), [codeFiles]);
  const allModules = useMemo(() => buildCodeModules(codeFiles), [codeFiles]);
  const visibleModules = useMemo(
    () => buildCodeModules(filteredCodeFiles, codeFiles),
    [filteredCodeFiles, codeFiles],
  );
  const allModuleByKey = useMemo(() => new Map(allModules.map((m) => [m.key, m])), [allModules]);
  const visibleModuleByKey = useMemo(
    () => new Map(visibleModules.map((m) => [m.key, m])),
    [visibleModules],
  );

  // Memories attached to indexed files: the bridge between the two layers.
  const memoriesByFile = useMemo(() => {
    const out = new Map<string, GraphNode[]>();
    for (const n of memoryNodes) {
      const file = n.filePath ? codeFileByPath.get(normalizePath(n.filePath)) : undefined;
      if (!file) continue;
      const list = out.get(file.id);
      if (list) list.push(n);
      else out.set(file.id, [n]);
    }
    for (const list of out.values()) list.sort((a, b) => b.importance - a.importance);
    return out;
  }, [memoryNodes, codeFileByPath]);
  const memoryCountByModule = useMemo(() => {
    const out = new Map<string, number>();
    for (const [fileId, list] of memoriesByFile) {
      const key = moduleOf.get(fileId);
      if (key) out.set(key, (out.get(key) ?? 0) + list.length);
    }
    return out;
  }, [memoriesByFile, moduleOf]);

  // Positions come from the full index: filtering hides folders and files
  // without moving the ones that stay, so the map keeps its shape.
  const allModuleLinks = useMemo(() => moduleLinks(codeEdges, moduleOf), [codeEdges, moduleOf]);
  const overviewPositions = useMemo(
    () => moduleOverviewLayout(allModules, allModuleLinks),
    [allModules, allModuleLinks],
  );
  const visibleModuleLinks = useMemo(() => {
    if (filteredCodeFiles.length === codeFiles.length) return allModuleLinks;
    const visible = new Map(
      filteredCodeFiles.map((f) => [f.id, moduleOf.get(f.id) ?? ''] as const),
    );
    return moduleLinks(codeEdges, visible);
  }, [allModuleLinks, codeEdges, codeFiles, filteredCodeFiles, moduleOf]);

  // Close the Inspector when the selected file is excluded by language/path filters.
  useEffect(() => {
    if (selectedCode && !filteredCodeIds.has(selectedCode.id)) setSelectedId(null);
  }, [selectedCode, filteredCodeIds]);

  // Module overview, folder focus and one-hop file ego are the three Code views.
  const moduleFocusActive =
    layer === 'code' && !selectedCode && Boolean(activeModule && allModuleByKey.has(activeModule));

  const focusPositions = useMemo(() => {
    const mod = moduleFocusActive && activeModule ? allModuleByKey.get(activeModule) : undefined;
    // The folder's files lobe around the module's own overview anchor, so
    // opening a folder keeps the cluster where its dot lives in the world.
    return mod
      ? moduleFilesLayout(mod.files, codeEdges, overviewPositions.get(mod.key))
      : null;
  }, [moduleFocusActive, activeModule, allModuleByKey, codeEdges, overviewPositions]);

  // Cross-layer bridge position for a selected file: its exact Code-layer
  // folder-lobe coordinates (same deterministic layout call as
  // focusPositions), so the Both layer can draw the file where the Code
  // folder view draws it — one world, one coordinate per item.
  const bridgeFilePos = useMemo<[number, number, number] | null>(() => {
    if (!selectedCode) return null;
    const key = moduleOf.get(selectedCode.id);
    const mod = key ? allModuleByKey.get(key) : undefined;
    if (!mod) return null;
    return (
      moduleFilesLayout(mod.files, codeEdges, overviewPositions.get(mod.key)).get(
        selectedCode.id,
      ) ?? null
    );
  }, [selectedCode, moduleOf, allModuleByKey, codeEdges, overviewPositions]);
  const egoNeighbors = useMemo<CodeNeighbor[]>(
    () =>
      selectedCode
        ? codeNeighbors(selectedCode.id, codeEdges, codeFileById).filter((row) =>
            filteredCodeIds.has(row.file.id),
          )
        : [],
    [selectedCode, codeEdges, codeFileById, filteredCodeIds],
  );
  const shownNeighbors = useMemo(
    () => (edgeMode === 'all' ? egoNeighbors : strongestNeighbors(egoNeighbors)),
    [egoNeighbors, edgeMode],
  );

  const sceneNodes = useMemo<GraphNode[]>(() => {
    const out: GraphNode[] = [];
    const fileNode = (file: CodeGraphFile, pos: [number, number, number]) =>
      fileGraphNode(
        file,
        pos,
        moduleOf.get(file.id) ?? '',
        memoriesByFile.get(file.id)?.length ?? 0,
      );
    if (layer !== 'code') out.push(...worldMemoryNodes);
    if (layer === 'memory') return out;
    if (layer === 'both') {
      // Module dots sit at their canonical HRA anchors — the exact map the
      // Code overview uses (overviewPositions), so a folder keeps the same
      // coordinates in every layer it appears in.
      allModules.forEach((mod) => {
        const visible = visibleModuleByKey.get(mod.key);
        const pos = overviewPositions.get(mod.key);
        if (!visible || !pos) return;
        out.push(moduleGraphNode(visible, pos, memoryCountByModule.get(mod.key) ?? 0));
      });
      // Cross-layer bridge: a selected code file is drawn in Both at its
      // Code-layer lobe coordinates (same HRA world position as the folder
      // view), next to its folder dot, so "View same item in Both" reveals
      // the actual item — marked by the depth-ignoring selection marker.
      if (selectedCode && bridgeFilePos) {
        out.push(
          fileGraphNode(
            selectedCode,
            bridgeFilePos,
            moduleOf.get(selectedCode.id) ?? '',
            memoriesByFile.get(selectedCode.id)?.length ?? 0,
          ),
        );
      }
      return out;
    }
    if (selectedCode) {
      const satellites = (memoriesByFile.get(selectedCode.id) ?? []).slice(0, MAX_EGO_MEMORIES);
      const layout = egoLayout(selectedCode.id, shownNeighbors, satellites.map((n) => n.id));
      const center = layout.get(selectedCode.id);
      if (center) out.push(fileNode(selectedCode, center));
      for (const { file } of shownNeighbors) {
        const pos = layout.get(file.id);
        if (pos) out.push(fileNode(file, pos));
      }
      for (const memory of satellites) {
        const pos = layout.get(memory.id);
        if (pos) out.push({ ...memory, pos, shortName: memory.title });
      }
      return disambiguateLabels(out);
    }
    if (moduleFocusActive && activeModule) {
      for (const file of visibleModuleByKey.get(activeModule)?.files ?? []) {
        const pos = focusPositions?.get(file.id);
        if (pos) out.push(fileNode(file, pos));
      }
      return disambiguateLabels(out);
    }
    for (const mod of visibleModules) {
      const pos = overviewPositions.get(mod.key);
      if (pos) out.push(moduleGraphNode(mod, pos, memoryCountByModule.get(mod.key) ?? 0));
    }
    return out;
  }, [
    layer,
    worldMemoryNodes,
    allModules,
    visibleModules,
    selectedCode,
    bridgeFilePos,
    shownNeighbors,
    moduleOf,
    memoriesByFile,
    memoryCountByModule,
    overviewPositions,
    focusPositions,
    moduleFocusActive,
    activeModule,
    visibleModuleByKey,
  ]);
  const sceneIds = useMemo(() => new Set(sceneNodes.map((n) => n.id)), [sceneNodes]);

  const touchEdge = useCallback(
    (memoryId: string, target: string, seq: number): GraphEdge => ({
      id: 4_000_000 + seq,
      source: memoryId,
      target,
      relation: 'touches',
      weight: 0.8,
      semantic: false,
      note: null,
    }),
    [],
  );

  const sceneEdges = useMemo<GraphEdge[]>(() => {
    const out: GraphEdge[] = [];
    if (layer !== 'code') {
      for (const e of memoryEdges) {
        if (sceneIds.has(e.source) && sceneIds.has(e.target)) out.push(e);
      }
    }
    if (layer === 'memory' || edgeMode === 'hidden') return out;
    if (layer === 'both') {
      if (edgeMode === 'all') out.push(...moduleSceneEdges(visibleModuleLinks, sceneIds));
      const file = selectedMemory?.filePath
        ? codeFileByPath.get(normalizePath(selectedMemory.filePath))
        : undefined;
      const target = file && filteredCodeIds.has(file.id) ? `module:${moduleOf.get(file.id)}` : null;
      if (selectedMemory && target && sceneIds.has(target)) {
        out.push(touchEdge(selectedMemory.id, target, 0));
      }
      return out;
    }
    if (selectedCode) {
      codeEdges.forEach((e, i) => {
        if (!sceneIds.has(e.source) || !sceneIds.has(e.target)) return;
        const own = e.source === selectedCode.id || e.target === selectedCode.id;
        if (own || edgeMode === 'all') out.push(fileSceneEdge(e, i, selectedCode.id));
      });
      (memoriesByFile.get(selectedCode.id) ?? []).forEach((n, i) => {
        if (sceneIds.has(n.id)) out.push(touchEdge(n.id, selectedCode.id, i));
      });
      return out;
    }
    if (edgeMode !== 'all') return out;
    if (moduleFocusActive) {
      codeEdges.forEach((e, i) => {
        if (sceneIds.has(e.source) && sceneIds.has(e.target)) out.push(fileSceneEdge(e, i));
      });
      return out;
    }
    out.push(...moduleSceneEdges(visibleModuleLinks, sceneIds));
    return out;
  }, [
    layer,
    memoryEdges,
    codeEdges,
    sceneIds,
    edgeMode,
    selectedCode,
    selectedMemory,
    moduleFocusActive,
    visibleModuleLinks,
    codeFileByPath,
    filteredCodeIds,
    moduleOf,
    memoriesByFile,
    touchEdge,
  ]);

  // Links that appear on hover: a folder's or file's connections, and in Both
  // the memories written about a folder. Nothing is drawn until then.
  const lensEdges = useMemo<GraphEdge[]>(() => {
    if (layer === 'memory' || edgeMode === 'hidden') return [];
    if (layer === 'code' && (selectedCode || moduleFocusActive)) {
      return codeEdges
        .map((e, i) => fileSceneEdge(e, i))
        .filter((e) => sceneIds.has(e.source) && sceneIds.has(e.target));
    }
    const out = moduleSceneEdges(visibleModuleLinks, sceneIds);
    if (layer === 'both') {
      let seq = 1;
      for (const [fileId, list] of memoriesByFile) {
        const target = `module:${moduleOf.get(fileId)}`;
        if (!filteredCodeIds.has(fileId) || !sceneIds.has(target)) continue;
        for (const n of list) out.push(touchEdge(n.id, target, seq++));
      }
    }
    return out;
  }, [
    layer,
    edgeMode,
    selectedCode,
    moduleFocusActive,
    codeEdges,
    sceneIds,
    visibleModuleLinks,
    memoriesByFile,
    moduleOf,
    filteredCodeIds,
    touchEdge,
  ]);

  const visibleSceneNodeCount =
    layer === 'memory'
      ? sceneNodes.filter((n) => !hiddenRegions.has(n.region)).length
      : layer === 'code'
        ? sceneNodes.length
        : sceneNodes.filter(
            (n) => n.layer === 'module' || n.layer === 'code' || !hiddenRegions.has(n.region),
          ).length;
  const visibleCodeLinkCount = useMemo(
    () => codeEdges.filter((e) => filteredCodeIds.has(e.source) && filteredCodeIds.has(e.target)).length,
    [codeEdges, filteredCodeIds],
  );
  // What the scene actually draws — computed with the exact pure functions the
  // engine uses (brain/edges.ts), so the DOM link counter and data attributes
  // always match the drawn layer: ambient web = clamp(round(1.5×items),120,600)
  // strongest visible edges + ≤24 module arcs, focus = ≤28, pulses ≤96+≤24.
  const drawnLinks = useMemo(() => {
    const nodeById = new Map(sceneNodes.map((n) => [n.id, n]));
    const nodeVisible = (id: string) => {
      const n = nodeById.get(id);
      return Boolean(n && (n.layer === 'code' || n.layer === 'module' || !hiddenRegions.has(n.region)));
    };
    const pool = sceneEdges.filter(
      (e) =>
        nodeVisible(e.source) &&
        nodeVisible(e.target) &&
        (showSemantic || !e.semantic),
    );
    const ambient = ambientWebEdges(pool, visibleSceneNodeCount);
    const ambientCodeLinks = ambient.filter((e) => e.layer === 'code').length;
    const pulses = reducedMotion
      ? 0
      : ambientPulseEdges(ambient).length + selectionCascade(pool, selectedId).length;
    return { ambientCount: ambient.length, ambientCodeLinks, pulses };
  }, [
    sceneNodes,
    sceneEdges,
    hiddenRegions,
    showSemantic,
    visibleSceneNodeCount,
    reducedMotion,
    selectedId,
  ]);
  const drawnCodeLinkCount = drawnLinks.ambientCodeLinks;

  const selectedSceneNode = selectedId ? sceneNodes.find((n) => n.id === selectedId) ?? null : null;
  const hasInspector = Boolean(selectedCode || selectedMemory);
  // Panel state nonce: 0 = no Inspector, 1 = Inspector open. BrainScene refits
  // the lane (keeping the camera orientation) whenever this flips, so the
  // whole brain stays between the navigator and the Inspector. Layer switches
  // never flip it — their camera equality invariant is preserved.
  const laneNonce = hasInspector ? 1 : 0;

  // Locate: frame the selected item without switching layer or resetting the
  // camera preset (the dock Focus button does the same).
  const handleLocateSelected = useCallback(() => {
    setFocusNonce((n) => n + 1);
  }, []);

  // Cross-layer chip: switch layer AND genuinely reveal the still-selected
  // item there — Both draws a selected file as a bridge node at its Code
  // lobe coordinates; a selected file in Code opens its own folder view;
  // memories are drawn natively in Memory/Both. The focus zoom then frames
  // the item, so "View same item in …" always ends with it visible, selected,
  // in frame.
  const handleViewInLayer = useCallback(
    (target: BrainLayer) => {
      changeLayer(target);
      if (target === 'code' && selectedCode) {
        const key = moduleOf.get(selectedCode.id);
        if (key && activeModule !== key) {
          setActiveModule(key);
          setExpandedModules((prev) => {
            if (prev.has(key)) return prev;
            const next = new Set(prev);
            next.add(key);
            return next;
          });
        }
      }
      setFocusNonce((n) => n + 1);
    },
    [changeLayer, selectedCode, activeModule, moduleOf],
  );

  // "Why is this here?" — compact provenance disclosure for the Inspector:
  // region, folder path, the RENDERED world coordinate, the HRA-nearest atlas
  // slot of that coordinate (what is actually drawn — never an independent
  // slot lookup that may describe somewhere else), the top real edges, and a
  // cross-layer continuity chip (view the same item in Memory / Code / Both).
  const selectedWhy = useMemo(() => {
    if (!selectedId) return null;
    const layerOptions: BrainLayer[] = isCodeId(selectedId) ? ['code', 'both'] : ['memory', 'both'];
    // The ACTUAL rendered position: what the scene draws for this item right
    // now (ego lens, folder lobe, or memory world coordinate). Falls back to
    // the item's canonical world coordinate when a pure layer does not draw
    // it (a selected file in Memory, a selected memory in Code).
    let rendered: [number, number, number] | null = null;
    let regionLabel: string | null = null;
    let folderLabel: string | null = null;
    if (selectedCode) {
      const file = selectedCode;
      rendered =
        sceneNodes.find((n) => n.id === file.id)?.pos ??
        bridgeFilePos ??
        worldAnchorFor(file.id);
      folderLabel = moduleOf.get(file.id) ?? '—';
    } else if (selectedMemory) {
      const node = selectedMemory;
      rendered =
        sceneNodes.find((n) => n.id === node.id)?.pos ?? mapMemoryToWorld(node.pos);
      regionLabel = t(regionNameKey(node.region));
      folderLabel = node.filePath ?? '—';
    } else {
      return null;
    }
    // Slot provenance from the rendered position: memory somas are affine-
    // mapped and ego files are lens-placed, so the honest answer is the
    // HRA-nearest slot of the coordinate actually drawn.
    const near = nearestAtlasSlot(rendered);
    const rows: Array<[string, string]> = [
      // A file belongs to a folder, not to a region.
      ...(regionLabel ? ([[t('brain.whyRegion'), regionLabel]] as Array<[string, string]>) : []),
      [t('brain.whyFolder'), folderLabel ?? '—'],
      [
        t('brain.whyRendered'),
        `(${rendered[0].toFixed(2)}, ${rendered[1].toFixed(2)}, ${rendered[2].toFixed(2)})`,
      ],
      [t('brain.whySlot'), `#${near.slot + 1}`],
    ];
    return (
      <details className="brain-why">
        <summary>{t('brain.whyTitle')}</summary>
        <dl className="brain-why-rows">
          {rows.map(([key, value]) => (
            <div key={key}>
              <dt>{key}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
        <div className="brain-why-layers" role="group" aria-label={t('brain.whyLayers')}>
          <span className="brain-why-layers-label">{t('brain.whyLayers')}</span>
          {layerOptions.map((l) => (
            <button
              key={l}
              type="button"
              className={cx('brain-why-chip', layer === l && 'is-active')}
              aria-pressed={layer === l}
              onClick={() => handleViewInLayer(l)}
            >
              {t(
                l === 'memory' ? 'brain.layerMemory' : l === 'code' ? 'brain.layerCode' : 'brain.layerBoth',
              )}
            </button>
          ))}
        </div>
      </details>
    );
  }, [
    t,
    selectedId,
    selectedCode,
    selectedMemory,
    sceneNodes,
    bridgeFilePos,
    moduleOf,
    layer,
    handleViewInLayer,
  ]);
  const bothFramePair = useMemo<[string, string] | null>(() => {
    if (layer !== 'both' || !selectedMemory?.filePath) return null;
    const file = codeFileByPath.get(normalizePath(selectedMemory.filePath));
    if (!file || !filteredCodeIds.has(file.id)) return null;
    const moduleId = `module:${moduleOf.get(file.id)}`;
    if (!sceneIds.has(selectedMemory.id) || !sceneIds.has(moduleId)) return null;
    return [selectedMemory.id, moduleId];
  }, [layer, selectedMemory, codeFileByPath, filteredCodeIds, moduleOf, sceneIds]);
  const codeTotalFiles = code?.totalFiles ?? codeFiles.length;
  const codeTotalEdges = code?.totalEdges ?? codeEdges.length;
  const nodeCount = activeGraph
    ? layer === 'memory'
      ? activeGraph.total ?? memoryNodes.length
      : layer === 'code'
        ? codeTotalFiles
        : (activeGraph.total ?? memoryNodes.length) + codeTotalFiles
    : overview?.stats.totalNodes ?? 0;
  const edgeCount = activeGraph
    ? layer === 'memory'
      ? memoryEdges.length
      : layer === 'code'
        ? codeTotalEdges
        : memoryEdges.length + codeTotalEdges
    : overview?.stats.totalEdges ?? 0;
  const verifiedPct = overview ? formatPercent(overview.verifiedRatio, lang) : '—';
  const packs = overview ? overview.stats.contextPacks : null;
  const sceneHighlight = useMemo<Set<string> | null>(() => {
    if (!highlightIds) return null;
    const out = new Set<string>();
    if (layer !== 'code') {
      for (const n of memoryNodes) if (highlightIds.has(n.id)) out.add(n.id);
    }
    if (layer !== 'memory') {
      for (const n of memoryNodes) {
        if (!highlightIds.has(n.id) || !n.filePath) continue;
        const file = codeFileByPath.get(normalizePath(n.filePath));
        if (!file) continue;
        const moduleId = `module:${moduleOf.get(file.id)}`;
        if (sceneIds.has(file.id)) out.add(file.id);
        else if (sceneIds.has(moduleId)) out.add(moduleId);
      }
    }
    return out.size > 0 ? out : null;
  }, [highlightIds, layer, memoryNodes, codeFileByPath, moduleOf, sceneIds]);

  const filtersActive =
    (layer !== 'code' && hiddenRegions.size > 0) ||
    (layer !== 'memory' &&
      (hiddenLangs.size > 0 ||
        codeQuery.trim().length > 0 ||
        appliedCodeQuery.trim().length > 0));
  const showEmpty = Boolean(
    activeGraph && !loading && memoryNodes.length === 0 && codeFiles.length === 0,
  );
  const openCodeMissing = useOpenCodeMissing(project.id, showEmpty);
  const noCodeButMemory = Boolean(
    activeGraph &&
      !loading &&
      layer === 'code' &&
      codeFiles.length === 0 &&
      memoryNodes.length > 0 &&
      !filtersActive,
  );
  const noMemoryButCode = layer === 'memory' && memoryNodes.length === 0 && codeFiles.length > 0;
  const showFilteredEmpty = Boolean(
    activeGraph && !loading && !showEmpty && !noCodeButMemory && visibleSceneNodeCount === 0,
  );
  const queryActive = appliedCodeQuery.trim().length > 0;

  return (
    <div
      className={cx('brain-view', hasInspector && 'has-inspector')}
      aria-busy={loading}
      data-layer={layer}
      data-scene-nodes={sceneNodes.length}
      data-scene-edges={sceneEdges.length}
      data-touches={sceneEdges.filter((e) => e.relation === 'touches').length}
      data-ambient-edges={drawnLinks.ambientCount}
      data-pulses={drawnLinks.pulses}
      data-atlas-source={BRAIN_ATLAS_MANIFEST.source}
      data-layout-version={LAYOUT_VERSION}
    >
      <BrainScene
        nodes={sceneNodes}
        edges={sceneEdges}
        lensEdges={lensEdges}
        hoverRef={hoverRef}
        selectedId={selectedId}
        hiddenRegions={layer === 'code' ? NO_HIDDEN_REGIONS : hiddenRegions}
        showSemantic={showSemantic}
        showLabels={showLabels}
        autoRotate={layer === 'code' ? false : autoRotate}
        xray={xray}
        highlightIds={sceneHighlight}
        labels={labels}
        focusNonce={focusNonce}
        resetNonce={resetNonce}
        framePair={bothFramePair}
        preset={preset}
        nudge={nudge}
        laneNonce={laneNonce}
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
          <div className="brain-tabs" role="tablist" aria-label={t('brain.tabsLabel')} onKeyDown={onTabListKey}>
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
          {layer === 'code' && (activeModule || selectedCode) && (
            <nav className="brain-crumbs glass" aria-label={t('brain.crumbsLabel')}>
              <button type="button" className="brain-crumb-back" onClick={backToModules}>
                <ArrowLeft size={13} aria-hidden="true" />
                {t('brain.allModules')}
              </button>
              {activeModule && (
                <>
                  <span className="brain-crumb-sep" aria-hidden="true">/</span>
                  <button
                    type="button"
                    className="brain-crumb-module"
                    onClick={() => openModule(activeModule)}
                  >
                    <Folder size={12} aria-hidden="true" />
                    {activeModule}
                  </button>
                </>
              )}
              {selectedCode && (
                <>
                  <span className="brain-crumb-sep" aria-hidden="true">/</span>
                  <span className="brain-crumb-file">{baseName(selectedCode.path)}</span>
                </>
              )}
            </nav>
          )}
        </div>
        <div className="brain-top-right">
          <SearchBox projectId={project.id} onSelect={handleSelectAndFocus} onResults={handleSearchResults} />
          <button type="button" className="btn btn-primary brain-add-btn" onClick={onAddMemory}>
            <Plus size={16} aria-hidden="true" />
            <span>{t('brain.addMemory')}</span>
          </button>
        </div>
      </div>

      {/* ------------------------------------------------- Region & Folder Navigator */}
      <aside
        className={cx(
          'brain-legend glass',
          layer === 'code' && 'is-code-layer',
          layer === 'both' && 'is-both-layer',
        )}
        aria-label={t('brain.navigatorTitle')}
      >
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
              onClick={() => changeLayer(value)}
            >
              {value === 'memory'
                ? t('brain.layerMemory')
                : value === 'code'
                  ? t('brain.layerCode')
                  : t('brain.layerBoth')}
            </button>
          ))}
        </div>
        {/* BRAIN-V2 §2: small points are satellites — say so, in both locales.
            Every count in this navigator stays a real item count. The anatomy
            line sits under the same box whenever the dim scaffold is on
            screen — which is always: the reference anatomy is drawn for
            sparse AND dense graphs alike, so it can never be mistaken for a
            data record. */}
        <p className="navigator-note">{t('brain.navigatorNote')}</p>
        <p className="navigator-note-anatomy">{t('brain.navigatorAnatomy')}</p>

        {layer !== 'memory' && codeFiles.length > 0 && (
          <div className="code-search-row navigator-search">
            <input
              ref={codeSearchRef}
              type="search"
              className="legend-code-filter"
              value={codeQuery}
              onChange={(e) => setCodeQuery(e.target.value)}
              placeholder={t('brain.codeFilterPlaceholder')}
              aria-label={t('brain.codeFilterAria')}
            />
            {codeQuery.length > 0 && (
              <button
                type="button"
                className="code-search-clear"
                aria-label={t('brain.codeSearchClear')}
                onClick={() => {
                  setCodeQuery('');
                  setAppliedCodeQuery('');
                  codeSearchRef.current?.focus();
                }}
              >
                <X size={12} aria-hidden="true" />
              </button>
            )}
          </div>
        )}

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
          <div className="legend-code code-nav">
            <div className="legend-code-head">
              <span className="legend-title">{t('brain.codeTitle')}</span>
              <span className="legend-code-count">
                {formatNumber(filteredCodeFiles.length, lang)}/
                {formatNumber(code?.totalFiles ?? codeFiles.length, lang)}
              </span>
            </div>
            {codeFiles.length > 0 ? (
              <>
                <div
                  className="code-lang-chips"
                  role="group"
                  aria-label={t('brain.codeLangAria')}
                >
                  {languageCounts.map(([name, count]) => {
                    const hidden = hiddenLangs.has(name);
                    const color = langColor(name);
                    return (
                      <button
                        key={name}
                        type="button"
                        className={cx('code-lang-chip', hidden && 'is-off')}
                        aria-pressed={!hidden}
                        onClick={() => toggleLang(name)}
                        title={`${name} — ${t('brain.codeTitle')}`}
                      >
                        <span
                          className="code-lang-dot"
                          style={{
                            background: hidden ? 'transparent' : color,
                            borderColor: color,
                          }}
                          aria-hidden="true"
                        />
                        <span>{name}</span>
                        <span className="code-lang-count">{count}</span>
                      </button>
                    );
                  })}
                </div>
                <div
                  className="code-modules"
                  role="tree"
                  aria-label={t('brain.codeModulesAria')}
                  ref={treeRef}
                  onKeyDown={onTreeKeyDown}
                >
                  {visibleModules.length === 0 ? (
                    <p className="code-nav-empty">{t('brain.filteredEmptyTitle')}</p>
                  ) : (
                    visibleModules.map((mod) => {
                      const isOpen = queryActive
                        ? !foldedModules.has(mod.key)
                        : expandedModules.has(mod.key);
                      const isActive = layer === 'code' && activeModule === mod.key;
                      return (
                        <div
                          key={mod.key}
                          role="group"
                          aria-label={mod.key}
                          className={cx(
                            'code-module',
                            isActive && 'is-active',
                            isOpen && 'is-open',
                          )}
                        >
                          <button
                            type="button"
                            role="treeitem"
                            aria-level={1}
                            aria-expanded={isOpen}
                            className="code-module-head"
                            onClick={() => toggleModule(mod.key)}
                            title={mod.key}
                            {...hoverProps(`module:${mod.key}`)}
                          >
                            {isOpen ? (
                              <ChevronDown size={13} aria-hidden="true" />
                            ) : (
                              <ChevronRight size={13} aria-hidden="true" />
                            )}
                            <Folder size={13} className="code-module-folder" aria-hidden="true" />
                            <span className="code-module-name">{mod.key}</span>
                            <MemoryBadge
                              count={memoryCountByModule.get(mod.key) ?? 0}
                              label={labels.memoryCount}
                            />
                            <span className="code-module-count">
                              {formatNumber(mod.files.length, lang)}
                            </span>
                          </button>
                          {isOpen && (
                            <ul className="code-file-list" role="group">
                              {mod.files.slice(0, LIST_ROW_CAP).map((file) => {
                                const selected = selectedCode?.id === file.id;
                                const meta = codeMeta(file.lang, file.lines, file.symbols);
                                return (
                                  <li key={file.id} role="none">
                                    <button
                                      type="button"
                                      role="treeitem"
                                      aria-level={2}
                                      aria-selected={selected}
                                      className={cx(
                                        'code-file-row',
                                        selected && 'is-selected',
                                      )}
                                      aria-current={selected ? 'true' : undefined}
                                      onClick={() => handleSelectAndFocus(file.id)}
                                      title={`${file.path} — ${meta}`}
                                      {...hoverProps(file.id)}
                                    >
                                      <span
                                        className="code-file-dot"
                                        style={{ background: langColor(file.lang) }}
                                        aria-hidden="true"
                                      />
                                      <span className="code-file-main">
                                        <span className="code-file-name">
                                          {pathInModule(file.path, mod.key)}
                                        </span>
                                        <span className="code-file-meta">{meta}</span>
                                      </span>
                                      <MemoryBadge
                                        count={memoriesByFile.get(file.id)?.length ?? 0}
                                        label={labels.memoryCount}
                                      />
                                      {file.degree > 0 && (
                                        <span
                                          className="code-file-degree"
                                          title={t('brain.codeFileDegree', {
                                            count: formatNumber(file.degree, lang),
                                          })}
                                        >
                                          <span aria-hidden="true">{formatNumber(file.degree, lang)}</span>
                                          <span className="sr-only">
                                            {t('brain.codeFileDegree', {
                                              count: formatNumber(file.degree, lang),
                                            })}
                                          </span>
                                        </span>
                                      )}
                                    </button>
                                  </li>
                                );
                              })}
                              {mod.files.length > LIST_ROW_CAP && (
                                <li className="code-nav-empty" role="none">
                                  {t('brain.listCapped', {
                                    shown: LIST_ROW_CAP,
                                    total: formatNumber(mod.files.length, lang),
                                  })}
                                </li>
                              )}
                            </ul>
                          )}
                        </div>
                      );
                    })
                  )}
                </div>
                <div className="code-edge-control">
                  <div className="code-edge-head">
                    <span className="legend-title">{t('brain.linksLabel')}</span>
                    <span className="code-edge-count">
                      {t('brain.codeLinksShown', {
                        shown: formatNumber(drawnCodeLinkCount, lang),
                        total: formatNumber(visibleCodeLinkCount, lang),
                      })}
                    </span>
                  </div>
                  <div
                    className="code-edge-modes"
                    role="group"
                    aria-label={t('brain.linkModeAria')}
                  >
                    {(['hidden', 'selected', 'all'] as const).map((mode) => (
                      <button
                        key={mode}
                        type="button"
                        className={cx('code-edge-btn', edgeMode === mode && 'is-active')}
                        aria-pressed={edgeMode === mode}
                        onClick={() => setEdgeMode(mode)}
                      >
                        {mode === 'hidden'
                          ? t('brain.linkModeHidden')
                          : mode === 'selected'
                            ? t('brain.linkModeSelected')
                            : t('brain.linkModeAll')}
                      </button>
                    ))}
                  </div>
                  {layer === 'code' && selectedCode && edgeMode !== 'hidden' ? (
                    <p className="code-flow-key">
                      <span className="code-flow-item">
                        <span style={{ background: FLOW_COLOR.in }} aria-hidden="true" />
                        {t('code.incoming')}
                      </span>
                      <span className="code-flow-item">
                        <span style={{ background: FLOW_COLOR.out }} aria-hidden="true" />
                        {t('code.outgoing')}
                      </span>
                    </p>
                  ) : (
                    edgeMode === 'selected' && (
                      <p className="code-flow-key">{t('brain.linkHoverHint')}</p>
                    )
                  )}
                  {layer === 'code' && selectedCode && shownNeighbors.length < egoNeighbors.length && (
                    <p className="code-flow-key">
                      {t('brain.neighborsCapped', {
                        shown: formatNumber(shownNeighbors.length, lang),
                        total: formatNumber(egoNeighbors.length, lang),
                      })}
                    </p>
                  )}
                </div>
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
        {layer === 'code' && activeModule && (
          <FolderLinks folder={activeModule} links={visibleModuleLinks} onOpen={openModule} />
        )}
        {layer !== 'code' && listedMemories.length > 0 && (
          <details className="memory-list">
            <summary>{t('brain.memoryList')}</summary>
            <ul className="code-file-list">
              {listedMemories.slice(0, LIST_ROW_CAP).map((node) => (
                <li key={node.id}>
                  <button
                    type="button"
                    className={cx('code-file-row', selectedId === node.id && 'is-selected')}
                    aria-current={selectedId === node.id ? 'true' : undefined}
                    onClick={() => handleSelectAndFocus(node.id)}
                    title={node.title}
                    {...hoverProps(node.id)}
                  >
                    <span
                      className="code-file-dot"
                      style={{ background: REGION_COLOR[node.region] }}
                      aria-hidden="true"
                    />
                    <span className="code-file-main">
                      <span className="code-file-name">{node.title}</span>
                      <span className="code-file-meta">
                        {t(kindNameKey(node.kind))} · {t(statusNameKey(node.status))}
                      </span>
                    </span>
                  </button>
                </li>
              ))}
              {listedMemories.length > LIST_ROW_CAP && (
                <li className="code-nav-empty">
                  {t('brain.memoriesCapped', {
                    shown: LIST_ROW_CAP,
                    total: formatNumber(listedMemories.length, lang),
                  })}
                </li>
              )}
            </ul>
          </details>
        )}
      </aside>

      {/* ------------------------------------------------------------ dock */}
      <div className="brain-dock glass" role="toolbar" aria-label={t('brain.viewControls')}>
        <DockButton
          icon={<RotateCcw size={16} aria-hidden="true" />}
          label={t('brain.dockReset')}
          onClick={() => setResetNonce((n) => n + 1)}
        />
        <span className="dock-sep" aria-hidden="true" />
        <div className="dock-preset-wrap" ref={presetWrapRef}>
          <DockButton
            ref={presetBtnRef}
            icon={<Camera size={16} aria-hidden="true" />}
            label={t('brain.dockViews')}
            active={presetOpen}
            pressed={presetOpen}
            expanded={presetOpen}
            onClick={() => setPresetOpen((v) => !v)}
          />
          {presetOpen && (
            <div
              ref={presetMenuRef}
              className="dock-preset-menu"
              role="menu"
              aria-label={t('brain.dockViews')}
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
                else if (e.key === 'Escape' || e.key === 'Tab') {
                  e.preventDefault();
                  setPresetOpen(false);
                  presetBtnRef.current?.focus();
                  return;
                }
                if (next !== null) {
                  e.preventDefault();
                  items[next]?.focus();
                }
              }}
            >
              {VIEW_PRESETS.map((name) => (
                <button
                  key={name}
                  type="button"
                  role="menuitem"
                  className="dock-preset-item"
                  onClick={() => applyViewPreset(name)}
                >
                  {t(VIEW_PRESET_KEYS[name])}
                </button>
              ))}
            </div>
          )}
        </div>
        <span className="dock-moves" role="group" aria-label={t('brain.moves')}>
          {MOVES.map(({ key, Icon, turn, zoom }) => (
            <button
              key={key}
              type="button"
              className="dock-btn dock-move"
              aria-label={t(key)}
              title={t(key)}
              onClick={() => move(turn, zoom)}
            >
              <Icon size={16} aria-hidden="true" />
            </button>
          ))}
        </span>
        {layer !== 'code' && (
          <DockButton
            icon={<Orbit size={16} aria-hidden="true" />}
            label={t('brain.dockRotate')}
            active={autoRotate}
            pressed={autoRotate}
            onClick={() => setAutoRotate((v) => !v)}
          />
        )}
        <span className="dock-sep" aria-hidden="true" />
        <DockButton
          icon={<Type size={16} aria-hidden="true" />}
          label={t('brain.dockLabels')}
          active={showLabels}
          pressed={showLabels}
          onClick={() => setShowLabels((v) => !v)}
        />
        {layer !== 'code' && (
          <DockButton
            icon={<Share2 size={16} aria-hidden="true" />}
            label={t('brain.dockSemantic')}
            active={showSemantic}
            pressed={showSemantic}
            onClick={() => setShowSemantic((v) => !v)}
          />
        )}
        {layer !== 'code' && (
          <DockButton
            icon={<Eye size={16} aria-hidden="true" />}
            label={t('brain.dockXray')}
            active={xray}
            pressed={xray}
            onClick={() => setXray((v) => !v)}
          />
        )}
        <span className="dock-sep" aria-hidden="true" />
        <DockButton
          icon={<Crosshair size={16} aria-hidden="true" />}
          label={t('brain.dockFocus')}
          disabled={!selectedSceneNode}
          onClick={() => setFocusNonce((n) => n + 1)}
        />
      </div>

      <div className="brain-hint" aria-hidden="true">
        <span className="brain-hint-dot" />
        {t('brain.hint')}
      </div>

      {/* ------------------------------------------------------------ inspector */}
      {selectedMemory && (
        <DetailPanel
          className="brain-inspector"
          projectId={project.id}
          nodeId={selectedMemory.id}
          refreshKey={refreshKey + reloadTick}
          onClose={() => setSelectedId(null)}
          onSelectNode={handleSelectAndFocus}
          onLocate={selectedSceneNode?.id === selectedMemory.id ? handleLocateSelected : undefined}
          why={selectedWhy}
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
          onLocate={selectedSceneNode?.id === selectedCode.id ? handleLocateSelected : undefined}
          why={selectedWhy}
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
              {openCodeMissing && (
                <button type="button" className="btn btn-ghost" onClick={() => onNavigate('connect')}>
                  <Focus size={15} aria-hidden="true" />
                  {t('brain.emptyConnect')}
                </button>
              )}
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
              {noCodeButMemory
                ? t('brain.codeEmpty')
                : t(noMemoryButCode ? 'brain.memoryEmpty' : 'brain.filteredEmptyTitle')}
            </h2>
            <p className="brain-empty-desc">
              {noCodeButMemory
                ? t('brain.codeEmptyDesc')
                : t(noMemoryButCode ? 'brain.memoryEmptyDesc' : 'brain.filteredEmptyDesc')}
            </p>
            <div className="brain-empty-actions">
              {noCodeButMemory && (
                <button type="button" className="btn btn-primary" onClick={() => setLayer('memory')}>
                  {t('brain.layerMemory')}
                </button>
              )}
              {noMemoryButCode && (
                <button type="button" className="btn btn-primary" onClick={onAddMemory}>
                  {t('brain.addMemory')}
                </button>
              )}
              {showFilteredEmpty && !noMemoryButCode && (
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

/** What the arcs of an open folder show, in words. */
function FolderLinks({
  folder,
  links,
  onOpen,
}: {
  folder: string;
  links: readonly ModuleLink[];
  onOpen: (folder: string) => void;
}) {
  const { t, lang } = useI18n();
  const summaryRef = useRef<HTMLElement>(null);
  const strongest = [...links].sort((a, b) => b.calls + b.imports - (a.calls + a.imports));
  const groups = [
    { title: t('brain.folderUses'), rows: strongest.filter((l) => l.source === folder), other: 'target' },
    { title: t('brain.folderUsedBy'), rows: strongest.filter((l) => l.target === folder), other: 'source' },
  ] as const;
  return (
    <details className="memory-list folder-links">
      <summary ref={summaryRef}>{t('brain.folderLinks', { folder })}</summary>
      {groups.every((g) => g.rows.length === 0) && (
        <p className="code-nav-empty">{t('brain.folderNoLinks')}</p>
      )}
      {groups.map(
        ({ title, rows, other }) =>
          rows.length > 0 && (
            <div key={other}>
              <h4 className="folder-links-head">{title}</h4>
              <ul className="code-insp-list">
                {rows.map((link) => (
                  <li key={link[other]}>
                    <button
                      type="button"
                      className="code-insp-row"
                      onClick={() => {
                        onOpen(link[other]);
                        // This row goes away with the folder it belongs to.
                        summaryRef.current?.focus();
                      }}
                    >
                      <span className="code-insp-row-main">
                        <span className="code-insp-row-path">{link[other]}</span>
                        <span className="code-insp-row-meta">
                          {linkCounts(link.calls, link.imports, t, lang)}
                        </span>
                        {link.names.length > 0 && (
                          <span className="code-insp-row-why">
                            {t('code.linkMostly', { names: link.names.join(', ') })}
                          </span>
                        )}
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            </div>
          ),
      )}
    </details>
  );
}

function MemoryBadge({ count, label }: { count: number; label: (count: number) => string }) {
  if (count === 0) return null;
  return (
    <span className="brain-memory-badge" title={label(count)}>
      <span aria-hidden="true">{count}</span>
      <span className="sr-only">{label(count)}</span>
    </span>
  );
}

function DockButton({
  icon,
  label,
  onClick,
  active,
  pressed,
  disabled,
  expanded,
  ref,
}: {
  icon: React.ReactNode;
  label: string;
  onClick: () => void;
  active?: boolean;
  pressed?: boolean;
  disabled?: boolean;
  expanded?: boolean;
  ref?: React.Ref<HTMLButtonElement>;
}) {
  return (
    <button
      ref={ref}
      type="button"
      className={cx('dock-btn', active && 'is-active')}
      onClick={onClick}
      disabled={disabled}
      aria-label={label}
      aria-pressed={pressed}
      aria-expanded={expanded}
      aria-haspopup={expanded === undefined ? undefined : 'menu'}
      title={label}
    >
      {icon}
      <span className="dock-label">{label}</span>
    </button>
  );
}
