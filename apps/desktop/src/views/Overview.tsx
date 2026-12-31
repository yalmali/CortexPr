import { useCallback, useEffect, useRef, useState } from 'react';
import {
  ArrowRight,
  Brain,
  Code2,
  Layers,
  Library,
  Plus,
  RotateCcw,
  ScanLine,
  Scale,
  ShieldCheck,
  Sparkles,
} from 'lucide-react';
import { api } from '../api';
import { ActivityList } from '../components/ActivityList';
import { NextSteps } from '../components/NextSteps';
import { fetchOverview, peekOverview } from '../dataCache';
import { useI18n, type TKey, kindNameKey, regionHintKey, regionNameKey } from '../i18n';
import { REGIONS, REGION_COLOR } from '../theme';
import type { Overview as OverviewData, Project, Region, SavingsSummary, ViewId } from '../types';
import {
  cx,
  formatCompact,
  formatNumber,
  formatPercent,
  formatRelative,
  greetingPart,
  hexToRgba,
  normalizeError,
  percent,
  userError,
} from '../utils';
import { useToast } from '../toast';
import { useOpenCodeMissing } from '../useOpenCodeMissing';
import {
  CopyButton,
  EmptyState,
  InlineError,
  ProgressRing,
  Skeleton,
  SkeletonRows,
  Spinner,
  StatusBadge,
} from '../components/ui';

const OP_LABEL_KEYS: Record<string, TKey> = {
  context_pack: 'p3.op.context_pack',
  code_search: 'p3.op.code_search',
  code_read: 'p3.op.code_read',
  skill_route: 'p3.op.skill_route',
  remember_batch: 'p3.op.remember_batch',
  tool_hide: 'p3.op.tool_hide',
};

const COMPUTED_LABEL_KEYS: Record<string, TKey> = {
  skills_hidden_in_vault: 'p3.computed.skills_hidden_in_vault',
  tools_hidden_by_settings: 'p3.computed.tools_hidden_by_settings',
};

export function OverviewView({
  project,
  refreshKey,
  onNavigate,
  onOpenBrain,
  onAddMemory,
  onSeedDemo,
}: {
  project: Project;
  refreshKey: number;
  onNavigate: (view: ViewId) => void;
  onOpenBrain: (nodeId: string) => void;
  onAddMemory: () => void;
  onSeedDemo: () => Promise<void>;
}) {
  const { t, lang } = useI18n();
  const { toast } = useToast();
  const openCodeMissing = useOpenCodeMissing(project.id);
  // Cached overview (shared with BrainMap) renders instantly on remount;
  // the cache is keyed by (project, refreshKey), so mutations still refetch.
  const [data, setData] = useState<OverviewData | null>(() =>
    peekOverview(project.id, refreshKey),
  );
  const [loading, setLoading] = useState(() => data === null);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const forcedRef = useRef(0);
  const [demoBusy, setDemoBusy] = useState(false);
  const [savings, setSavings] = useState<SavingsSummary | null>(null);
  const [savingsError, setSavingsError] = useState<string | null>(null);
  const [confirmReset, setConfirmReset] = useState(false);
  const [resetBusy, setResetBusy] = useState(false);
  const seqRef = useRef(0);

  useEffect(() => {
    let cancelled = false;
    setSavingsError(null);
    api
      .savingsSummary(project.id, 12)
      .then((res) => {
        if (!cancelled) setSavings(res);
      })
      .catch((err) => {
        if (!cancelled) setSavingsError(normalizeError(err));
      });
    return () => {
      cancelled = true;
    };
  }, [project.id, refreshKey, reloadTick]);

  useEffect(() => {
    const seq = ++seqRef.current;
    const force = reloadTick !== forcedRef.current;
    forcedRef.current = reloadTick;
    if (!force) {
      const cached = peekOverview(project.id, refreshKey);
      if (cached) {
        setData(cached);
        setError(null);
        setLoading(false);
        return;
      }
    }
    setLoading(true);
    setError(null);
    fetchOverview(project.id, refreshKey, force)
      .then((res) => {
        if (seq !== seqRef.current) return;
        setData(res);
        setLoading(false);
      })
      .catch((err) => {
        if (seq !== seqRef.current) return;
        setError(normalizeError(err));
        setLoading(false);
      });
  }, [project.id, refreshKey, reloadTick]);

  const handleDemo = useCallback(async () => {
    if (demoBusy) return;
    setDemoBusy(true);
    try {
      await onSeedDemo();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setDemoBusy(false);
    }
  }, [demoBusy, onSeedDemo, toast]);

  const openSettingsTab = useCallback(
    (tab: 'skills' | 'code') => {
      try {
        localStorage.setItem('cortex.settingsTab', tab);
      } catch {
        /* storage unavailable */
      }
      window.dispatchEvent(new CustomEvent('cortex:settings-tab', { detail: tab }));
      onNavigate('settings');
    },
    [onNavigate],
  );

  const handleResetSavings = useCallback(async () => {
    setResetBusy(true);
    try {
      await api.savingsReset(project.id);
      setSavings(await api.savingsSummary(project.id, 12));
      setConfirmReset(false);
      toast('success', t('p3.savings.resetDone'));
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setResetBusy(false);
    }
  }, [project.id, t, toast]);

  const greeting = t(`overview.greeting.${greetingPart(new Date().getHours())}`);
  const opLabel = (category: string) => {
    const key = OP_LABEL_KEYS[category];
    return key ? t(key) : category;
  };
  const computedLabel = (item: string) => {
    const key = COMPUTED_LABEL_KEYS[item];
    return key ? t(key) : item;
  };
  const stats = data?.stats;

  return (
    <div className="view view-overview">
      <header className="overview-hero">
        <div>
          <p className="hero-greeting">{greeting}</p>
          <h1 className="page-title">{project.name}</h1>
          <p className="page-subtitle">{t('overview.subtitle')}</p>
        </div>
        <div className="core-chip" title={t('onboarding.localNote')}>
          <span className="core-chip-dot" aria-hidden="true" />
          <span>{t('overview.coreChip')}</span>
        </div>
      </header>

      {error && (
        <InlineError message={`${t('overview.loadError')} ${error}`} onRetry={() => setReloadTick((n) => n + 1)} />
      )}

      {loading && !data && (
        <div className="overview-loading" aria-busy="true">
          <div className="stat-grid">
            {[0, 1, 2, 3].map((i) => (
              <div className="stat-card glass" key={i}>
                <Skeleton width={110} height={13} />
                <Skeleton width={92} height={32} radius={10} />
                <Skeleton width="70%" height={12} />
              </div>
            ))}
          </div>
          <div className="glass panel-card">
            <SkeletonRows rows={5} />
          </div>
        </div>
      )}

      {data && stats && (
        <>
          <NextSteps
            projectId={project.id}
            recent={data.recent}
            refreshKey={refreshKey}
            onNavigate={onNavigate}
            onOpenBrain={onOpenBrain}
          />

          {/* ---------------------------------------------------------- stat cards */}
          <section className="stat-grid">
            <article className="stat-card glass" style={{ ['--accent' as string]: REGION_COLOR.limbic }}>
              <div className="stat-top">
                <span className="stat-icon" style={{ background: hexToRgba('#8b5cf6', 0.14), color: '#a78bfa' }}>
                  <Brain size={18} aria-hidden="true" />
                </span>
                <span className="stat-label">{t('overview.stat.memories')}</span>
              </div>
              <div className="stat-main">
                <span className="stat-value">{formatNumber(stats.totalNodes, lang)}</span>
              </div>
              <p className="stat-sub">
                {t('overview.stat.memoriesSub', {
                  edges: formatNumber(stats.totalEdges, lang),
                  kinds: Object.keys(stats.byKind).length,
                })}
              </p>
              <div className="stat-spark" aria-hidden="true">
                {REGIONS.map((r) => {
                  const count = data.regions.find((rc) => rc.region === r)?.count ?? 0;
                  const w = percent(count, stats.totalNodes);
                  return w > 0 ? (
                    <span key={r} style={{ width: `${w}%`, background: REGION_COLOR[r] }} />
                  ) : null;
                })}
              </div>
            </article>

            <article className="stat-card glass" style={{ ['--accent' as string]: '#34d399' }}>
              <div className="stat-top">
                <span className="stat-icon" style={{ background: hexToRgba('#34d399', 0.13), color: '#34d399' }}>
                  <Scale size={18} aria-hidden="true" />
                </span>
                <span className="stat-label">{t('overview.stat.truth')}</span>
              </div>
              <div className="stat-main stat-main-split">
                <div>
                  <span className="stat-value">{formatPercent(data.verifiedRatio, lang)}</span>
                  <p className="stat-sub stat-sub-tight">
                    {stats.claimsTotal > 0
                      ? t('overview.stat.truthSub', { verified: stats.claimsVerified, total: stats.claimsTotal })
                      : t('overview.stat.truthEmpty')}
                  </p>
                </div>
                <ProgressRing
                  value={data.verifiedRatio}
                  size={64}
                  stroke={6}
                  color="#34d399"
                  label={`${t('overview.stat.verified')} ${formatPercent(data.verifiedRatio, lang)}`}
                >
                  <ShieldCheck size={20} aria-hidden="true" style={{ color: '#34d399' }} />
                </ProgressRing>
              </div>
            </article>

            <article className="stat-card glass" style={{ ['--accent' as string]: '#22d3ee' }}>
              <div className="stat-top">
                <span className="stat-icon" style={{ background: hexToRgba('#22d3ee', 0.13), color: '#22d3ee' }}>
                  <Layers size={18} aria-hidden="true" />
                </span>
                <span className="stat-label">{t('overview.stat.context')}</span>
              </div>
              <div className="stat-main">
                <span className="stat-value">{formatCompact(data.tokensSaved, lang)}</span>
              </div>
              <p className="stat-sub">
                {stats.contextPacks > 0
                  ? t('overview.stat.contextSub', { packs: stats.contextPacks })
                  : t('overview.stat.contextEmpty')}
              </p>
              {stats.contextTokensNaive > 0 && (
                <div className="stat-progress" aria-hidden="true">
                  <span
                    style={{
                      width: `${percent(data.tokensSaved, stats.contextTokensNaive)}%`,
                      background: 'linear-gradient(90deg, #3b82f6, #22d3ee)',
                    }}
                  />
                </div>
              )}
            </article>

            <article className="stat-card glass" style={{ ['--accent' as string]: '#f59e0b' }}>
              <div className="stat-top">
                <span className="stat-icon" style={{ background: hexToRgba('#f59e0b', 0.13), color: '#f59e0b' }}>
                  <ShieldCheck size={18} aria-hidden="true" />
                </span>
                <span className="stat-label">{t('overview.stat.safety')}</span>
              </div>
              <div className="stat-main">
                <span className="stat-value">{formatNumber(stats.checkpoints, lang)}</span>
              </div>
              <p className="stat-sub">
                {t('overview.stat.safetySub', {
                  verifications: stats.verifications,
                  failed: stats.verificationsFailed,
                })}
              </p>
            </article>
          </section>

          {/* ---------------------------------------------------------- token savings */}
          {savingsError && (
            <InlineError
              message={`${t('p3.savings.title')}: ${savingsError}`}
              onRetry={() => setReloadTick((n) => n + 1)}
            />
          )}
          {savings && (
            <section className="glass panel-card p3-savings-card">
              <div className="section-head">
                <div>
                  <h2 className="section-title">{t('p3.savings.title')}</h2>
                  <p className="section-subtitle">{t('p3.savings.subtitle')}</p>
                </div>
                <div className="p3-savings-head-actions">
                  {confirmReset ? (
                    <>
                      <button
                        type="button"
                        className="btn btn-danger btn-sm"
                        disabled={resetBusy}
                        onClick={() => void handleResetSavings()}
                      >
                        {t('p3.savings.resetConfirm')}
                      </button>
                      <button
                        type="button"
                        className="btn btn-ghost btn-sm"
                        disabled={resetBusy}
                        onClick={() => setConfirmReset(false)}
                      >
                        {t('common.cancel')}
                      </button>
                    </>
                  ) : (
                    <button
                      type="button"
                      className="btn btn-ghost btn-sm"
                      disabled={savings.events === 0}
                      onClick={() => setConfirmReset(true)}
                    >
                      <RotateCcw size={13} aria-hidden="true" />
                      {t('p3.savings.reset')}
                    </button>
                  )}
                  <span className="p3-badge p3-badge-cyan">{t('p3.savings.estimatePill')}</span>
                </div>
              </div>
              <div className="p3-savings-grid">
                <div className="p3-savings-main">
                  <span className="p3-savings-num">~{formatCompact(savings.netSavedTokens, lang)}</span>
                  <span className="p3-savings-cap">{t('p3.savings.netSaved')}</span>
                </div>
                <div className="p3-savings-cell">
                  <span className="p3-savings-num-sm">~{formatCompact(savings.savedTokens, lang)}</span>
                  <span className="p3-savings-cap">{t('p3.savings.grossSaved')} · {t('p3.savings.overhead')} ~{formatCompact(savings.overheadTokens, lang)}</span>
                </div>
                <div className="p3-savings-cell">
                  <span className="p3-savings-num-sm">{formatNumber(savings.events, lang)}</span>
                  <span className="p3-savings-cap">{t('p3.savings.events')}</span>
                </div>
                <div className="p3-savings-cell">
                  <span className="p3-savings-num-sm">{savings.enabled ? t('p3.savings.on') : t('p3.savings.off')}</span>
                  <span className="p3-savings-cap">{t('p3.savings.ledger')}</span>
                </div>
              </div>
              {savings.byCategory.some((c) => c.label === 'measured-in-process') && (
                <div className="p3-savings-cats">
                  {savings.byCategory
                    .filter((c) => c.label === 'measured-in-process')
                    .slice(0, 6)
                    .map((c) => {
                      const measuredRows = savings.byCategory.filter((x) => x.label === 'measured-in-process');
                      const max = Math.max(1, ...measuredRows.map((x) => Math.max(0, x.netSavedTokens)));
                      const pct = Math.round((Math.max(0, c.netSavedTokens) / max) * 100);
                      return (
                        <div className="p3-savings-row" key={`${c.category}:${c.label}`}>
                          <span className="p3-savings-cat">{opLabel(c.category)}</span>
                          <span className="p3-savings-track" aria-hidden="true">
                            <span style={{ width: `${pct}%` }} />
                          </span>
                          <span className="p3-savings-val">~{formatCompact(c.netSavedTokens, lang)}</span>
                        </div>
                      );
                    })}
                </div>
              )}
              {/* UX-1: all three buckets always shown, never summed; absent observed-billed = unknown, not 0 */}
              <div className="p3-savings-buckets">
                <p className="p3-note">
                  {t('p3.savings.measuredBucket')}: ~{formatCompact(savings.measured.netSavedTokens, lang)} ({formatNumber(savings.measured.events, lang)})
                </p>
                <p className="p3-note">
                  {t('p3.savings.potentialBucket')}: ~{formatCompact(savings.potential.netSavedTokens, lang)} ({formatNumber(savings.potential.events, lang)})
                </p>
                <p className="p3-note">
                  {t('p3.savings.observedBucket')}:{' '}
                  {savings.observedBilled.events > 0
                    ? `~${formatCompact(savings.observedBilled.netSavedTokens, lang)} (${formatNumber(savings.observedBilled.events, lang)})`
                    : t('p3.savings.observedUnknown')}{' '}
                  {savings.observedBilled.events === 0 && (
                    <CopyButton text="cortex usage" label="cortex usage" iconOnly title="cortex usage" />
                  )}
                </p>
              </div>
              {savings.computed.length > 0 && (
                <ul className="p3-savings-computed">
                  {savings.computed.map((c) => (
                    <li key={c.item}>
                      <span>{computedLabel(c.item)}</span>
                      <strong>~{formatNumber(c.savedTokens, lang)} tok · {t('p3.savings.potentialTag')}</strong>
                    </li>
                  ))}
                </ul>
              )}
              {savings.recent.length > 0 && (
                <details className="p3-savings-recent-wrap">
                  <summary className="p3-subhead">{t('p3.savings.recentTitle')}</summary>
                  <ul className="p3-savings-recent">
                    {savings.recent.slice(0, 4).map((event) => (
                      <li key={event.id}>
                        <span className="p3-savings-cat">
                          {opLabel(event.category)}
                          {event.label === 'potential' ? ` · ${t('p3.savings.potentialTag')}` : ''}
                        </span>
                        <span className="p3-muted">{formatRelative(event.createdAt, lang)}</span>
                        <span className="p3-savings-val">~{formatCompact(event.netSavedTokens, lang)}</span>
                      </li>
                    ))}
                  </ul>
                </details>
              )}
              {savings.potential.events > 0 && (
                <p className="p3-note">{t('p3.savings.potentialNote')}</p>
              )}
              <p className="p3-note">{t('p3.savings.disclaimer')} · {t('p3.savings.estimator')}</p>
            </section>
          )}

          {/* ---------------------------------------------------------- how it works */}
          <section className="glass panel-card how-card">
            <div className="section-head">
              <div>
                <h2 className="section-title">{t('overview.howTitle')}</h2>
                <p className="section-subtitle">{t('overview.howSubtitle')}</p>
              </div>
            </div>
            <div className="how-strip">
              <HowStep
                index={1}
                color="#22d3ee"
                icon={<Layers size={17} aria-hidden="true" />}
                title={t('overview.how1Title')}
                desc={t('overview.how1Desc')}
                action={t('overview.how1Action')}
                onClick={() => onNavigate('context')}
              />
              <HowStep
                index={2}
                color="#8b5cf6"
                icon={<Plus size={17} aria-hidden="true" />}
                title={t('overview.how2Title')}
                desc={t('overview.how2Desc')}
                action={t('overview.how2Action')}
                onClick={onAddMemory}
              />
              <HowStep
                index={3}
                color="#34d399"
                icon={<ShieldCheck size={17} aria-hidden="true" />}
                title={t('overview.how3Title')}
                desc={t('overview.how3Desc')}
                action={t('overview.how3Action')}
                onClick={() => onNavigate('checkpoints')}
              />
              <HowStep
                index={4}
                color="#f59e0b"
                icon={<ScanLine size={17} aria-hidden="true" />}
                title={t('overview.how4Title')}
                desc={t('overview.how4Desc')}
                action={t('overview.how4Action')}
                onClick={() => onNavigate('workspace')}
              />
            </div>
          </section>

          <ActivityList projectId={project.id} refreshKey={refreshKey} />

          {/* ---------------------------------------------------------- main grid */}
          <div className="overview-grid">
            <section className="glass panel-card recent-card">
              <div className="section-head">
                <div>
                  <h2 className="section-title">{t('overview.recentTitle')}</h2>
                  <p className="section-subtitle">{t('overview.recentSubtitle')}</p>
                </div>
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => onNavigate('brain')}>
                  {t('overview.recentViewAll')}
                  <ArrowRight size={14} aria-hidden="true" />
                </button>
              </div>

              {data.recent.length === 0 ? (
                <EmptyState
                  icon={<Sparkles size={22} aria-hidden="true" />}
                  title={t('overview.recentEmpty')}
                  desc={t('overview.recentEmptyDesc')}
                >
                  <button type="button" className="btn btn-primary" onClick={onAddMemory}>
                    <Plus size={15} aria-hidden="true" />
                    {t('overview.quickMemory')}
                  </button>
                  <button
                    type="button"
                    className="btn btn-ghost"
                    onClick={() => void handleDemo()}
                    disabled={demoBusy}
                  >
                    {demoBusy && <Spinner size={14} />}
                    {t('overview.loadDemo')}
                  </button>
                </EmptyState>
              ) : (
                <ul className="recent-list">
                  {data.recent.map((node) => (
                    <li key={node.id}>
                      <button
                        type="button"
                        className="recent-row"
                        onClick={() => onOpenBrain(node.id)}
                        aria-label={t('detail.selectNode', { title: node.title })}
                      >
                        <span
                          className="recent-dot"
                          style={{
                            background: REGION_COLOR[node.region],
                            boxShadow: `0 0 10px ${hexToRgba(REGION_COLOR[node.region], 0.7)}`,
                          }}
                          aria-hidden="true"
                        />
                        <span className="recent-body">
                          <span className="recent-title-line">
                            <span className="recent-title">{node.title}</span>
                            <span className="recent-kind">{t(kindNameKey(node.kind))}</span>
                          </span>
                          <span className="recent-summary">{node.summary}</span>
                        </span>
                        <span className="recent-meta">
                          <StatusBadge status={node.status} />
                          <span className="recent-time">{formatRelative(node.updatedAt, lang)}</span>
                        </span>
                        <ArrowRight size={15} className="recent-arrow" aria-hidden="true" />
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            <div className="overview-side">
              <section className="glass panel-card quick-card">
                <div className="section-head">
                  <h2 className="section-title">{t('overview.quickTitle')}</h2>
                </div>
                <div className="quick-list">
                  <QuickAction
                    color="#22d3ee"
                    icon={<Layers size={17} aria-hidden="true" />}
                    label={t('overview.quickContext')}
                    desc={t('overview.quickContextDesc')}
                    onClick={() => onNavigate('context')}
                  />
                  <QuickAction
                    color="#8b5cf6"
                    icon={<Plus size={17} aria-hidden="true" />}
                    label={t('overview.quickMemory')}
                    desc={t('overview.quickMemoryDesc')}
                    onClick={onAddMemory}
                  />
                  <QuickAction
                    color="#f59e0b"
                    icon={<ScanLine size={17} aria-hidden="true" />}
                    label={t('overview.quickScan')}
                    desc={t('overview.quickScanDesc')}
                    onClick={() => onNavigate('workspace')}
                  />
                  <QuickAction
                    color="#34d399"
                    icon={<Library size={17} aria-hidden="true" />}
                    label={t('overview.quickSkills')}
                    desc={t('overview.quickSkillsDesc')}
                    onClick={() => openSettingsTab('skills')}
                  />
                  <QuickAction
                    color="#22d3ee"
                    icon={<Code2 size={17} aria-hidden="true" />}
                    label={t('overview.quickCode')}
                    desc={t('overview.quickCodeDesc')}
                    onClick={() => openSettingsTab('code')}
                  />
                  {openCodeMissing && (
                    <QuickAction
                      color="#f472b6"
                      icon={<Sparkles size={17} aria-hidden="true" />}
                      label={t('overview.quickConnect')}
                      desc={t('overview.quickConnectDesc')}
                      onClick={() => onNavigate('connect')}
                    />
                  )}
                </div>
              </section>

              <section className="glass panel-card regions-card">
                <div className="section-head">
                  <div>
                    <h2 className="section-title">{t('overview.regionsTitle')}</h2>
                    <p className="section-subtitle">{t('overview.regionsSubtitle')}</p>
                  </div>
                </div>
                {stats.totalNodes === 0 ? (
                  <p className="regions-empty">{t('overview.regionsEmpty')}</p>
                ) : (
                  <ul className="region-bars">
                    {REGIONS.map((region) => {
                      const count = data.regions.find((rc) => rc.region === region)?.count ?? 0;
                      return (
                        <RegionBar key={region} region={region} count={count} total={stats.totalNodes} />
                      );
                    })}
                  </ul>
                )}
              </section>
            </div>
          </div>
        </>
      )}
    </div>
  );
}

function HowStep({
  index,
  color,
  icon,
  title,
  desc,
  action,
  onClick,
}: {
  index: number;
  color: string;
  icon: React.ReactNode;
  title: string;
  desc: string;
  action: string;
  onClick: () => void;
}) {
  return (
    <div className="how-step" style={{ ['--step' as string]: color }}>
      <div className="how-step-head">
        <span className="how-step-icon">{icon}</span>
        <span className="how-step-index">0{index}</span>
      </div>
      <h3 className="how-step-title">{title}</h3>
      <p className="how-step-desc">{desc}</p>
      <button type="button" className="how-step-action" onClick={onClick}>
        {action}
        <ArrowRight size={13} aria-hidden="true" />
      </button>
    </div>
  );
}

function QuickAction({
  color,
  icon,
  label,
  desc,
  onClick,
}: {
  color: string;
  icon: React.ReactNode;
  label: string;
  desc: string;
  onClick: () => void;
}) {
  return (
    <button type="button" className="quick-action" onClick={onClick}>
      <span
        className="quick-icon"
        style={{ background: hexToRgba(color, 0.14), color, borderColor: hexToRgba(color, 0.3) }}
        aria-hidden="true"
      >
        {icon}
      </span>
      <span className="quick-text">
        <span className="quick-label">{label}</span>
        <span className="quick-desc">{desc}</span>
      </span>
      <ArrowRight size={15} className="quick-arrow" aria-hidden="true" />
    </button>
  );
}

function RegionBar({ region, count, total }: { region: Region; count: number; total: number }) {
  const { t } = useI18n();
  const pct = percent(count, total);
  const color = REGION_COLOR[region];
  return (
    <li className="region-bar-row" style={{ ['--c' as string]: color }}>
      <div className="region-bar-head">
        <span className="region-bar-name">
          <span className="region-dot" style={{ background: color, boxShadow: `0 0 8px ${hexToRgba(color, 0.7)}` }} />
          {t(regionNameKey(region))}
          <span className="region-bar-hint">{t(regionHintKey(region))}</span>
        </span>
        <span className={cx('region-bar-count', count === 0 && 'is-zero')}>{count}</span>
      </div>
      <div className="region-bar-track" aria-hidden="true">
        <span className="region-bar-fill" style={{ width: `${pct}%`, background: `linear-gradient(90deg, ${hexToRgba(color, 0.55)}, ${color})` }} />
      </div>
    </li>
  );
}
