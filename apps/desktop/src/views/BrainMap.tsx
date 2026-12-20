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
import { REGIONS, REGION_COLOR } from '../theme';
import type { GraphData, Overview, Project, Region, ViewId } from '../types';
import { cx, formatNumber, hexToRgba, normalizeError } from '../utils';

export interface BrainSelection {
  id: string;
  nonce: number;
}

const OPEN_GRAPHS_KEY = 'cortex.openGraphs';
const MAX_OPEN_GRAPHS = 8;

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
  const [overview, setOverview] = useState<Overview | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const seqRef = useRef(0);
  const graphRef = useRef<GraphData | null>(null);
  const pendingFocusRef = useRef<string | null>(null);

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
    if (!addOpen) return;
    const onDocDown = (event: MouseEvent) => {
      if (tabsRef.current && !tabsRef.current.contains(event.target as Node)) setAddOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setAddOpen(false);
    };
    document.addEventListener('mousedown', onDocDown);
    document.addEventListener('keydown', onKey);
    return () => {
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
    setOverview(null);
    setSelectedId(null);
    setHiddenRegions(new Set());
    setHighlightIds(null);
    setReloadTick(0);
    setResetNonce((n) => n + 1);
  }, [project.id]);

  useEffect(() => {
    const seq = ++seqRef.current;
    setLoading(true);
    setError(null);
    api
      .graph(project.id)
      .then((res) => {
        if (seq !== seqRef.current) return;
        graphRef.current = res;
        setGraph(res);
        setLoading(false);
        const pending = pendingFocusRef.current;
        if (pending && res.nodes.some((n) => n.id === pending)) {
          pendingFocusRef.current = null;
          setSelectedId(pending);
          setFocusNonce((n) => n + 1);
        } else if (pending) {
          pendingFocusRef.current = null;
        }
        setSelectedId((cur) => (cur && res.nodes.some((n) => n.id === cur) ? cur : null));
      })
      .catch((err) => {
        if (seq !== seqRef.current) return;
        setError(normalizeError(err));
        setLoading(false);
      });
    api
      .overview(project.id)
      .then((res) => {
        if (seq !== seqRef.current) return;
        setOverview(res);
      })
      .catch(() => {
        /* chips fall back to graph counts */
      });
  }, [project.id, refreshKey, reloadTick]);

  // Selecting from another view (recent list, truth ledger, palette, add-memory).
  useEffect(() => {
    if (!selection) return;
    setSelectedId(selection.id);
    const g = graphRef.current;
    if (g && g.nodes.some((n) => n.id === selection.id)) {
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
    };
  }, [t]);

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

  const handleSelectAndFocus = useCallback((id: string) => {
    setSelectedId(id);
    setFocusNonce((n) => n + 1);
  }, []);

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

  const nodes = useMemo(() => graph?.nodes ?? [], [graph]);
  const edges = useMemo(() => graph?.edges ?? [], [graph]);

  const regionCounts = useMemo(() => {
    const counts = new Map<Region, number>();
    for (const n of nodes) counts.set(n.region, (counts.get(n.region) ?? 0) + 1);
    return counts;
  }, [nodes]);

  const listNodes = useMemo(
    () =>
      [...nodes].sort(
        (a, b) =>
          REGIONS.indexOf(a.region) - REGIONS.indexOf(b.region) || a.title.localeCompare(b.title),
      ),
    [nodes],
  );

  const selectedNode = selectedId ? nodes.find((n) => n.id === selectedId) ?? null : null;
  const hasInspector = Boolean(selectedId);

  const nodeCount = graph ? graph.nodes.length : overview?.stats.totalNodes ?? 0;
  const edgeCount = graph ? graph.edges.length : overview?.stats.totalEdges ?? 0;
  const verifiedPct = overview ? `${Math.round(overview.verifiedRatio * 100)}%` : '—';
  const packs = overview ? overview.stats.contextPacks : null;
  const showEmpty = Boolean(graph && graph.nodes.length === 0);

  return (
    <div className={cx('brain-view', hasInspector && 'has-inspector')}>
      <BrainScene
        nodes={nodes}
        edges={edges}
        selectedId={selectedId}
        hiddenRegions={hiddenRegions}
        showSemantic={showSemantic}
        showLabels={showLabels}
        autoRotate={autoRotate}
        highlightIds={highlightIds}
        labels={labels}
        focusNonce={focusNonce}
        resetNonce={resetNonce}
        onSelect={handleSceneSelect}
        onAutoRotatePause={handleAutoRotatePause}
      />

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
                      aria-selected={active}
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
                  type="button"
                  className="brain-tab-add"
                  aria-haspopup="menu"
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
                  <div className="brain-tab-menu" role="menu" aria-label={t('brain.tabAddTitle')}>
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
          disabled={!selectedNode}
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
        <div className="brain-node-list glass" role="listbox" aria-label={t('brain.nodesLabel')}
          onKeyDown={(e) => {
            const opts = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="option"]'));
            const idx = opts.indexOf(document.activeElement as HTMLButtonElement);
            if (idx < 0) return;
            if (e.key === 'ArrowDown' && opts[idx + 1]) { e.preventDefault(); opts[idx + 1].focus(); }
            else if (e.key === 'ArrowUp' && opts[idx - 1]) { e.preventDefault(); opts[idx - 1].focus(); }
            else if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              const id = opts[idx].dataset.nodeId;
              if (id) handleSelectAndFocus(id);
            }
          }}
        >
          {graph && typeof graph.total === 'number' && (
            <p className="brain-node-list-count">
              {t('brain.shownOf', { shown: formatNumber(graph.shown ?? nodes.length, lang), total: formatNumber(graph.total, lang) })}
            </p>
          )}
          {listNodes.map((n) => (
            <button
              key={n.id}
              type="button"
              role="option"
              aria-selected={n.id === selectedId}
              data-node-id={n.id}
              className={cx('brain-node-option', n.id === selectedId && 'is-selected')}
              onClick={() => handleSelectAndFocus(n.id)}
            >
              <span>{t(regionNameKey(n.region))}</span>
              <span className="brain-node-option-title">{n.title}</span>
              <span>{t(kindNameKey(n.kind))} · {t(statusNameKey(n.status))}</span>
            </button>
          ))}
        </div>
      )}

      {/* ------------------------------------------------------------ inspector */}
      {selectedId && (
        <DetailPanel
          className="brain-inspector"
          projectId={project.id}
          nodeId={selectedId}
          refreshKey={refreshKey + reloadTick}
          onClose={() => setSelectedId(null)}
          onSelectNode={handleSelectAndFocus}
        />
      )}

      {/* ------------------------------------------------------------ states */}
      {loading && !graph && (
        <div className="brain-center-state" role="status">
          <div className="glass brain-state-card">
            <Spinner size={20} />
            <span>{t('brain.loading')}</span>
          </div>
        </div>
      )}

      {error && !graph && (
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
