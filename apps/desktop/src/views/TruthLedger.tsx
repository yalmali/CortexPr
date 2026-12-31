import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  FlaskConical,
  Scale,
  Search,
  ShieldCheck,
  Sigma,
  X,
} from 'lucide-react';
import { DetailPanel } from '../components/DetailPanel';
import { fetchGraph, invalidateCachedOverview, peekGraph } from '../dataCache';
import { ReviewQueuePanel } from '../components/p3/ReviewQueuePanel';
import {
  ConfidenceBar,
  EmptyState,
  InlineError,
  KindPill,
  PageHeader,
  SkeletonRows,
  StatusBadge,
} from '../components/ui';
import { useI18n } from '../i18n';
import type { GraphData, GraphNode, Project } from '../types';
import { cx, formatRelative, hexToRgba, normalizeError, onTabListKey } from '../utils';

type Tab = 'all' | 'needs' | 'verified' | 'disputed';
const LEDGER_KINDS = new Set(['fact', 'claim', 'source']);

interface LedgerRow {
  node: GraphNode;
  evidenceCount: number;
  contradictionCount: number;
  disputed: boolean;
  needsEvidence: boolean;
}

const TABS: Array<{ id: Tab; key: 'truth.tab.all' | 'truth.tab.needs' | 'truth.tab.verified' | 'truth.tab.disputed' }> = [
  { id: 'all', key: 'truth.tab.all' },
  { id: 'needs', key: 'truth.tab.needs' },
  { id: 'verified', key: 'truth.tab.verified' },
  { id: 'disputed', key: 'truth.tab.disputed' },
];

export function TruthLedgerView({
  project,
  refreshKey,
  onAddMemory,
}: {
  project: Project;
  refreshKey: number;
  onAddMemory: () => void;
}) {
  const { t, lang } = useI18n();
  const [graph, setGraph] = useState<GraphData | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const forcedRef = useRef(0);
  const [tab, setTab] = useState<Tab>('all');
  const [query, setQuery] = useState('');
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const seqRef = useRef(0);
  const prevProjectRef = useRef(project.id);

  useEffect(() => {
    if (prevProjectRef.current !== project.id) {
      prevProjectRef.current = project.id;
      setSelectedId(null);
      setTab('all');
      setQuery('');
    }
  }, [project.id]);

  // Shared (project, refreshKey) graph cache: view switches reuse the Brain
  // Map payload; a local reload (e.g. after a review decision) forces one
  // refetch that also refreshes the cache for every other view.
  useEffect(() => {
    const seq = ++seqRef.current;
    const force = reloadTick !== forcedRef.current;
    forcedRef.current = reloadTick;
    if (!force) {
      const cached = peekGraph(project.id, refreshKey);
      if (cached) {
        setGraph(cached);
        setError(null);
        setLoading(false);
        setSelectedId((cur) => (cur && cached.nodes.some((n) => n.id === cur) ? cur : null));
        return;
      }
    }
    setLoading(true);
    setError(null);
    fetchGraph(project.id, refreshKey, force)
      .then((res) => {
        if (seq !== seqRef.current) return;
        setGraph(res);
        setLoading(false);
        setSelectedId((cur) => (cur && res.nodes.some((n) => n.id === cur) ? cur : null));
      })
      .catch((err) => {
        if (seq !== seqRef.current) return;
        setError(normalizeError(err));
        setLoading(false);
      });
  }, [project.id, refreshKey, reloadTick]);

  const rows = useMemo<LedgerRow[]>(() => {
    if (!graph) return [];
    const evidence = new Map<string, number>();
    const contradictions = new Map<string, number>();
    for (const e of graph.edges) {
      if (e.relation === 'supports') {
        evidence.set(e.target, (evidence.get(e.target) ?? 0) + 1);
      } else if (e.relation === 'contradicts') {
        contradictions.set(e.source, (contradictions.get(e.source) ?? 0) + 1);
        contradictions.set(e.target, (contradictions.get(e.target) ?? 0) + 1);
      }
    }
    return graph.nodes
      .filter((n) => LEDGER_KINDS.has(n.kind))
      .map((node) => {
        const contradictionCount = contradictions.get(node.id) ?? 0;
        return {
          node,
          evidenceCount: evidence.get(node.id) ?? 0,
          contradictionCount,
          disputed: contradictionCount > 0 || node.status === 'refuted',
          needsEvidence: node.status === 'unverified' || node.status === 'hypothesis',
        };
      })
      .sort((a, b) => {
        const d = Number(b.disputed) - Number(a.disputed);
        if (d !== 0) return d;
        if (b.contradictionCount !== a.contradictionCount) {
          return b.contradictionCount - a.contradictionCount;
        }
        return b.node.updatedAt - a.node.updatedAt;
      });
  }, [graph]);

  const stats = useMemo(() => {
    const base = graph
      ? graph.nodes.filter((n) => n.kind === 'fact' || n.kind === 'claim')
      : [];
    return {
      verified: base.filter((n) => n.status === 'verified').length,
      derived: base.filter((n) => n.status === 'derived').length,
      hypotheses: base.filter((n) => n.status === 'hypothesis').length,
      disputed: rows.filter((r) => r.disputed).length,
    };
  }, [graph, rows]);

  const tabCounts = useMemo<Record<Tab, number>>(
    () => ({
      all: rows.length,
      needs: rows.filter((r) => r.needsEvidence).length,
      verified: rows.filter((r) => r.node.status === 'verified').length,
      disputed: rows.filter((r) => r.disputed).length,
    }),
    [rows],
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return rows.filter((r) => {
      if (tab === 'needs' && !r.needsEvidence) return false;
      if (tab === 'verified' && r.node.status !== 'verified') return false;
      if (tab === 'disputed' && !r.disputed) return false;
      if (!q) return true;
      const hay = `${r.node.title} ${r.node.summary} ${r.node.tags.join(' ')} ${r.node.kind} ${r.node.status}`.toLowerCase();
      return hay.includes(q);
    });
  }, [rows, tab, query]);

  return (
    <div className="view view-truth">
      <PageHeader title={t('truth.title')} subtitle={t('truth.subtitle')} />

      <ReviewQueuePanel
        projectId={project.id}
        refreshKey={refreshKey}
        onChanged={() => {
          invalidateCachedOverview(project.id);
          setReloadTick((n) => n + 1);
        }}
      />

      <div className="truth-banner glass">
        <span className="truth-banner-icon" aria-hidden="true">
          <ShieldCheck size={22} />
        </span>
        <div>
          <h2 className="truth-banner-title">{t('truth.bannerTitle')}</h2>
          <p className="truth-banner-text">{t('truth.banner')}</p>
        </div>
      </div>

      <div className="truth-stats">
        <TruthStat
          color="#34d399"
          icon={<CheckCircle2 size={16} aria-hidden="true" />}
          label={t('truth.stat.verified')}
          value={stats.verified}
          loading={loading && !graph}
        />
        <TruthStat
          color="#22d3ee"
          icon={<Sigma size={16} aria-hidden="true" />}
          label={t('truth.stat.derived')}
          value={stats.derived}
          loading={loading && !graph}
        />
        <TruthStat
          color="#f59e0b"
          icon={<FlaskConical size={16} aria-hidden="true" />}
          label={t('truth.stat.hypotheses')}
          value={stats.hypotheses}
          loading={loading && !graph}
        />
        <TruthStat
          color="#fb7185"
          icon={<AlertTriangle size={16} aria-hidden="true" />}
          label={t('truth.stat.disputed')}
          value={stats.disputed}
          loading={loading && !graph}
        />
      </div>

      {error && (
        <InlineError
          message={`${t('truth.loadError')} ${error}`}
          onRetry={() => setReloadTick((n) => n + 1)}
        />
      )}

      {loading && !graph && (
        <div className="glass panel-card">
          <SkeletonRows rows={6} />
        </div>
      )}

      {graph && (
        <div className={cx('truth-body', selectedId && 'has-drawer')}>
          <section className="glass panel-card truth-list-card">
            <div className="truth-toolbar">
              <div className="tabs" role="tablist" aria-label={t('truth.title')} onKeyDown={onTabListKey}>
                {TABS.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="tab"
                    aria-selected={tab === item.id}
                    tabIndex={tab === item.id ? 0 : -1}
                    className={cx('tab', tab === item.id && 'is-active')}
                    onClick={() => setTab(item.id)}
                  >
                    {t(item.key)}
                    <span className="tab-count">{tabCounts[item.id]}</span>
                  </button>
                ))}
              </div>
              <div className="truth-search">
                <Search size={15} className="truth-search-icon" aria-hidden="true" />
                <input
                  className="input truth-search-input"
                  type="text"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t('truth.searchPlaceholder')}
                  aria-label={t('truth.searchPlaceholder')}
                  autoComplete="off"
                  spellCheck={false}
                />
                {query && (
                  <button
                    type="button"
                    className="truth-search-clear"
                    onClick={() => setQuery('')}
                    aria-label={t('common.clear')}
                  >
                    <X size={14} aria-hidden="true" />
                  </button>
                )}
              </div>
            </div>

            <div className="truth-meta-row">
              <span>
                {t('truth.filteredCount', { shown: filtered.length, total: rows.length })} •{' '}
                {t('truth.sortNote')}
              </span>
              <span className="truth-meta-note">{t('truth.sourcesExcluded')}</span>
            </div>

            {rows.length === 0 ? (
              <EmptyState
                icon={<Scale size={24} aria-hidden="true" />}
                title={t('truth.emptyAllTitle')}
                desc={t('truth.emptyAllDesc')}
              >
                <button type="button" className="btn btn-primary btn-sm" onClick={onAddMemory}>
                  {t('overview.quickMemory')}
                </button>
              </EmptyState>
            ) : filtered.length === 0 ? (
              <EmptyState
                icon={<Search size={22} aria-hidden="true" />}
                title={t('truth.emptyTitle')}
                desc={t('truth.emptyDesc')}
              >
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  onClick={() => {
                    setTab('all');
                    setQuery('');
                  }}
                >
                  {t('truth.tab.all')}
                </button>
              </EmptyState>
            ) : (
              <>
                <div className="truth-thead" aria-hidden="true">
                  <span />
                  <span>{t('truth.col.evidence')} / {t('truth.col.contradictions')}</span>
                  <span className="truth-col-conf">%</span>
                </div>
                <ul className="truth-list">
                  {filtered.map((row) => (
                    <li key={row.node.id}>
                      <TruthRow
                        row={row}
                        active={selectedId === row.node.id}
                        lang={lang}
                        onSelect={() => setSelectedId(row.node.id)}
                      />
                    </li>
                  ))}
                </ul>
              </>
            )}
          </section>

          {selectedId && (
            <DetailPanel
              className="truth-drawer"
              projectId={project.id}
              nodeId={selectedId}
              refreshKey={refreshKey}
              onClose={() => setSelectedId(null)}
              onSelectNode={(id) => setSelectedId(id)}
            />
          )}
        </div>
      )}
    </div>
  );
}

function TruthStat({
  color,
  icon,
  label,
  value,
  loading,
}: {
  color: string;
  icon: React.ReactNode;
  label: string;
  value: number;
  loading?: boolean;
}) {
  return (
    <div className="truth-stat glass" style={{ ['--c' as string]: color }}>
      <span
        className="truth-stat-icon"
        style={{ background: hexToRgba(color, 0.13), color, borderColor: hexToRgba(color, 0.3) }}
        aria-hidden="true"
      >
        {icon}
      </span>
      <div className="truth-stat-text">
        <span className="truth-stat-value">{loading ? '—' : value}</span>
        <span className="truth-stat-label">{label}</span>
      </div>
    </div>
  );
}

function TruthRow({
  row,
  active,
  lang,
  onSelect,
}: {
  row: LedgerRow;
  active: boolean;
  lang: string;
  onSelect: () => void;
}) {
  const { t } = useI18n();
  const { node, evidenceCount, contradictionCount, disputed } = row;
  return (
    <button
      type="button"
      className={cx('truth-row', active && 'is-active', disputed && 'is-disputed')}
      onClick={onSelect}
      aria-pressed={active}
    >
      <span className="truth-row-main">
        <span className="truth-row-title-line">
          <KindPill kind={node.kind} />
          <span className="truth-row-title">{node.title}</span>
          {disputed && (
            <span className="truth-flag">
              <AlertTriangle size={11} aria-hidden="true" />
              {t('truth.disputedTag')}
            </span>
          )}
        </span>
        <span className="truth-row-summary">{node.summary}</span>
        <span className="truth-row-foot">
          <StatusBadge status={node.status} />
          {node.tags.slice(0, 3).map((tag) => (
            <span className="tag tag-sm" key={tag}>
              #{tag}
            </span>
          ))}
          <span className="truth-row-time">{formatRelative(node.updatedAt, lang)}</span>
        </span>
      </span>

      <span className="truth-row-counts">
        <span
          className={cx('count-chip', evidenceCount > 0 ? 'tone-success' : 'tone-muted')}
          title={t('truth.evidenceTitle', { count: evidenceCount })}
        >
          <CheckCircle2 size={13} aria-hidden="true" />
          <span aria-hidden="true">{evidenceCount}</span>
          <span className="sr-only">{t('truth.evidenceTitle', { count: evidenceCount })}</span>
        </span>
        <span
          className={cx('count-chip', contradictionCount > 0 ? 'tone-danger' : 'tone-muted')}
          title={t('truth.contradictionsTitle', { count: contradictionCount })}
        >
          <AlertTriangle size={13} aria-hidden="true" />
          <span aria-hidden="true">{contradictionCount}</span>
          <span className="sr-only">
            {t('truth.contradictionsTitle', { count: contradictionCount })}
          </span>
        </span>
      </span>

      <span className="truth-row-conf truth-col-conf">
        <ConfidenceBar
          value={node.confidence}
          color={node.confidence >= 0.8 ? '#34d399' : node.confidence >= 0.55 ? '#f59e0b' : '#fb7185'}
          showValue
        />
      </span>
    </button>
  );
}
