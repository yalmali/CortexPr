import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  CheckCircle2,
  Eraser,
  FileText,
  FolderGit2,
  FolderSearch,
  Info,
  KeyRound,
  Lock,
  RefreshCw,
  ShieldAlert,
  Trash2,
  TriangleAlert,
  X,
} from 'lucide-react';
import { api } from '../api';
import { ConfirmModal } from '../components/ConfirmModal';
import {
  EmptyState,
  InlineError,
  PageHeader,
  Skeleton,
  SkeletonRows,
  Spinner,
} from '../components/ui';
import { useI18n, type TKey } from '../i18n';
import { useToast } from '../toast';
import type { CleanOutcome, HygieneIssue, HygieneReport, Project } from '../types';
import {
  cx,
  formatDateTime,
  formatRelative,
  normalizeError,
  onTabListKey,
  truncate,
  userError,
} from '../utils';

type WsTab = 'all' | 'secret' | 'risk' | 'junk' | 'untracked';

const SEVERITY_TONE: Record<string, string> = {
  high: 'tone-danger',
  medium: 'tone-warn',
  low: 'tone-info',
};

const KIND_KEY: Record<string, TKey> = {
  junk: 'workspace.kind.junk',
  secret: 'workspace.kind.secret',
  untracked: 'workspace.kind.untracked',
  sensitive_file: 'workspace.kind.sensitive_file',
  auto_run: 'workspace.kind.auto_run',
  open_table: 'workspace.kind.open_table',
};

function isSecretCategory(issue: HygieneIssue): boolean {
  return issue.kind === 'secret' || issue.kind === 'sensitive_file';
}

/** A task that runs on opening the folder, a table anyone can read, or a
 *  kind this version does not know yet: never dropped from the list. */
function isRiskCategory(issue: HygieneIssue): boolean {
  return !isSecretCategory(issue) && issue.kind !== 'junk' && issue.kind !== 'untracked';
}

function issueIcon(issue: HygieneIssue): React.ReactNode {
  switch (issue.kind) {
    case 'secret':
      return <KeyRound size={15} aria-hidden="true" />;
    case 'sensitive_file':
      return <Lock size={15} aria-hidden="true" />;
    case 'junk':
      return <Trash2 size={15} aria-hidden="true" />;
    default:
      return <FileText size={15} aria-hidden="true" />;
  }
}

function issueTone(issue: HygieneIssue): string {
  if (issue.kind === 'secret' || issue.kind === 'sensitive_file') return 'danger';
  if (issue.kind === 'open_table') return 'danger';
  if (issue.kind === 'junk' || issue.kind === 'auto_run') return 'warn';
  return 'info';
}

export function WorkspaceView({
  project,
  refreshKey,
  onRefresh,
}: {
  project: Project;
  refreshKey: number;
  onRefresh: () => void;
}) {
  const { t, lang } = useI18n();
  const { toast } = useToast();

  const [report, setReport] = useState<HygieneReport | null>(null);
  const [scanning, setScanning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<WsTab>('all');
  const [cleanOpen, setCleanOpen] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const [cleanError, setCleanError] = useState<string | null>(null);
  const [cleaned, setCleaned] = useState<CleanOutcome | null>(null);

  const scanSeq = useRef(0);
  const prevProjectRef = useRef(project.id);
  const hasRoot = Boolean(project.rootPath);

  const scan = useCallback(async (): Promise<void> => {
    if (!hasRoot) return;
    const seq = ++scanSeq.current;
    setScanning(true);
    setError(null);
    try {
      const res = await api.hygieneScan(project.id);
      if (seq !== scanSeq.current) return;
      setReport(res);
      setScanning(false);
    } catch (err) {
      if (seq !== scanSeq.current) return;
      setError(normalizeError(err));
      setScanning(false);
    }
  }, [project.id, hasRoot]);

  // Reset + auto-scan on project change and when the app refreshes data.
  useEffect(() => {
    if (prevProjectRef.current !== project.id) {
      prevProjectRef.current = project.id;
      scanSeq.current++;
      setReport(null);
      setError(null);
      setTab('all');
      setCleaned(null);
      setCleanOpen(false);
      setCleaning(false);
      setCleanError(null);
    }
    void scan();
  }, [project.id, scan]);

  const firstRefresh = useRef(true);
  useEffect(() => {
    if (firstRefresh.current) {
      firstRefresh.current = false;
      return;
    }
    void scan();
  }, [refreshKey, scan]);

  const stats = useMemo(() => {
    if (!report) return { scanned: 0, junk: 0, secrets: 0, untracked: 0 };
    return {
      scanned: report.scannedFiles,
      junk: report.junkCount,
      secrets: report.issues.filter(isSecretCategory).length,
      untracked: report.untrackedCount,
    };
  }, [report]);

  const issues = useMemo(() => report?.issues ?? [], [report]);

  const counts = useMemo(
    () => ({
      all: issues.length,
      secret: issues.filter(isSecretCategory).length,
      risk: issues.filter(isRiskCategory).length,
      junk: issues.filter((i) => i.kind === 'junk').length,
      untracked: issues.filter((i) => i.kind === 'untracked').length,
    }),
    [issues],
  );

  const cleanable = useMemo(() => issues.filter((i) => i.cleanable), [issues]);

  const filtered = useMemo(() => {
    if (tab === 'all') return issues;
    if (tab === 'secret') return issues.filter(isSecretCategory);
    if (tab === 'risk') return issues.filter(isRiskCategory);
    if (tab === 'junk') return issues.filter((i) => i.kind === 'junk');
    return issues.filter((i) => i.kind === 'untracked');
  }, [issues, tab]);

  const handleClean = async () => {
    if (cleaning) return;
    setCleaning(true);
    setCleanError(null);
    try {
      const outcome = await api.hygieneClean(project.id);
      setCleaned(outcome);
      setCleanOpen(false);
      toast('success', t('workspace.cleaned', { count: outcome.removedCount }));
      await scan();
      onRefresh();
    } catch (err) {
      setCleanError(userError(err, t));
    } finally {
      setCleaning(false);
    }
  };

  const tabs: Array<{ id: WsTab; label: string }> = [
    { id: 'all', label: t('workspace.tab.all') },
    { id: 'secret', label: t('workspace.tab.secret') },
    { id: 'risk', label: t('workspace.tab.risk') },
    { id: 'junk', label: t('workspace.tab.junk') },
    { id: 'untracked', label: t('workspace.tab.untracked') },
  ];

  const groups: Array<{ id: Exclude<WsTab, 'all'>; title: string; items: HygieneIssue[] }> = [
    { id: 'secret', title: t('workspace.groupSecret'), items: issues.filter(isSecretCategory) },
    { id: 'risk', title: t('workspace.groupRisk'), items: issues.filter(isRiskCategory) },
    { id: 'junk', title: t('workspace.groupJunk'), items: issues.filter((i) => i.kind === 'junk') },
    { id: 'untracked', title: t('workspace.groupUntracked'), items: issues.filter((i) => i.kind === 'untracked') },
  ];

  return (
    <div className="view view-workspace">
      <PageHeader
        title={t('workspace.title')}
        subtitle={t('workspace.subtitle')}
        actions={
          <>
            <button
              type="button"
              className="btn btn-ghost"
              onClick={() => void scan()}
              disabled={!hasRoot || scanning || cleaning}
            >
              {scanning ? <Spinner size={15} /> : <RefreshCw size={15} aria-hidden="true" />}
              {scanning ? t('workspace.scanning') : t('workspace.scan')}
            </button>
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => {
                setCleanError(null);
                setCleanOpen(true);
              }}
              disabled={!report || report.cleanableCount === 0 || scanning || cleaning}
              title={report && report.cleanableCount === 0 ? t('workspace.noCleanable') : undefined}
            >
              {cleaning ? <Spinner size={15} /> : <Eraser size={15} aria-hidden="true" />}
              {cleaning ? t('workspace.cleaning') : t('workspace.clean')}
            </button>
          </>
        }
      />

      {!hasRoot && (
        <div className="notice notice-warn" role="status">
          <FolderGit2 size={18} aria-hidden="true" />
          <div>
            <strong>{t('workspace.noRootTitle')}</strong>
            <p>{t('workspace.noRootDesc')}</p>
          </div>
        </div>
      )}

      {hasRoot && (
        <div className="ws-root-bar glass">
          <span className="ws-root-label">
            <FolderSearch size={14} aria-hidden="true" />
            {t('workspace.root')}
          </span>
          <code className="ws-root-path" title={project.rootPath ?? ''}>
            {project.rootPath}
          </code>
          <span className="ws-root-time">
            {report
              ? t('workspace.lastScanned', {
                  time: report.scannedAt
                    ? `${formatRelative(report.scannedAt, lang)} (${formatDateTime(report.scannedAt, lang)})`
                    : '—',
                })
              : scanning
                ? t('workspace.scanning')
                : '—'}
          </span>
        </div>
      )}

      <div className="ws-notice">
        <Info size={15} aria-hidden="true" />
        <div>
          <span>{t('workspace.notice')}</span>
          <p className="ws-severity-legend">{t('workspace.severityLegend')}</p>
        </div>
      </div>

      {hasRoot && error && !report && (
        <InlineError message={`${t('workspace.scanFailed')}: ${error}`} onRetry={() => void scan()} />
      )}

      {hasRoot && scanning && !report && (
        <div aria-busy="true">
          <div className="ws-stats">
            {[0, 1, 2, 3].map((i) => (
              <div className="ws-stat glass" key={i}>
                <Skeleton width={40} height={40} radius={12} />
                <div className="ws-stat-text">
                  <Skeleton width={44} height={24} />
                  <Skeleton width={92} height={11} />
                </div>
              </div>
            ))}
          </div>
          <div className="glass panel-card">
            <SkeletonRows rows={5} />
          </div>
        </div>
      )}

      {hasRoot && error && report && (
        <InlineError message={`${t('workspace.scanFailed')}: ${error}`} onRetry={() => void scan()} />
      )}

      {hasRoot && report && (
        <>
          {cleaned && (
            <div className="result-banner glass result-banner-inline" role="status">
              <div className="result-banner-head">
                <span className="result-banner-icon" aria-hidden="true">
                  <CheckCircle2 size={18} />
                </span>
                <h2>{t('workspace.cleanedBanner', { count: cleaned.removedCount })}</h2>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => setCleaned(null)}
                  aria-label={t('common.dismiss')}
                >
                  <X size={16} aria-hidden="true" />
                </button>
              </div>
              {cleaned.removed.length > 0 && (
                <div className="result-banner-section">
                  <h3>{t('checkpoints.resultRemovedPaths')}</h3>
                  <ul className="path-list">
                    {cleaned.removed.map((p) => (
                      <li key={p}>
                        <code>{p}</code>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
              {cleaned.failed.length > 0 && (
                <div className="result-banner-section result-banner-errors">
                  <h3>{t('workspace.cleanErrors')}</h3>
                  <ul className="error-list">
                    {cleaned.failed.map((f, i) => (
                      <li key={i}>{truncate(f, 220)}</li>
                    ))}
                  </ul>
                </div>
              )}
            </div>
          )}

          <div className="ws-stats">
            <WsStat
              color="#3b82f6"
              icon={<FolderSearch size={18} aria-hidden="true" />}
              value={stats.scanned}
              label={t('workspace.stat.scanned')}
            />
            <WsStat
              color="#f59e0b"
              icon={<Trash2 size={18} aria-hidden="true" />}
              value={stats.junk}
              label={t('workspace.stat.junk')}
            />
            <WsStat
              color="#fb7185"
              icon={<ShieldAlert size={18} aria-hidden="true" />}
              value={stats.secrets}
              label={t('workspace.stat.secrets')}
              highlight={stats.secrets > 0}
            />
            <WsStat
              color="#22d3ee"
              icon={<FileText size={18} aria-hidden="true" />}
              value={stats.untracked}
              label={t('workspace.stat.untracked')}
            />
          </div>

          {report.truncated && (
            <div className="notice notice-warn" role="status">
              <TriangleAlert size={17} aria-hidden="true" />
              <div>
                <p>{t('workspace.truncated')}</p>
              </div>
            </div>
          )}

          <section className="glass panel-card ws-issues-card">
            <div className="truth-toolbar">
              <div className="tabs" role="tablist" aria-label={t('workspace.title')} onKeyDown={onTabListKey}>
                {tabs.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="tab"
                    aria-selected={tab === item.id}
                    tabIndex={tab === item.id ? 0 : -1}
                    className={cx('tab', tab === item.id && 'is-active')}
                    onClick={() => setTab(item.id)}
                  >
                    {item.label}
                    <span className="tab-count">{counts[item.id]}</span>
                  </button>
                ))}
              </div>
              <span className="ws-cleanable-summary">
                {report.cleanableCount > 0
                  ? t('workspace.cleanableSummary', { count: report.cleanableCount })
                  : t('workspace.noCleanable')}
              </span>
            </div>

            {issues.length === 0 ? (
              <EmptyState
                icon={<CheckCircle2 size={24} aria-hidden="true" />}
                title={t('workspace.emptyIssuesTitle')}
                desc={t('workspace.emptyIssuesDesc')}
              />
            ) : filtered.length === 0 ? (
              <EmptyState
                icon={<CheckCircle2 size={22} aria-hidden="true" />}
                title={t('workspace.emptyFiltered')}
              >
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => setTab('all')}>
                  {t('workspace.showAll')}
                </button>
              </EmptyState>
            ) : tab === 'all' ? (
              <div className="ws-groups">
                {groups.map((group) =>
                  group.items.length === 0 ? null : (
                    <div className="ws-group" key={group.id}>
                      <h3 className="ws-group-title">
                        <span className={`ws-group-icon tone-${group.id === 'secret' || group.id === 'risk' ? 'danger' : group.id === 'junk' ? 'warn' : 'info'}`}>
                          {group.id === 'secret' || group.id === 'risk' ? (
                            <ShieldAlert size={14} aria-hidden="true" />
                          ) : group.id === 'junk' ? (
                            <Trash2 size={14} aria-hidden="true" />
                          ) : (
                            <FileText size={14} aria-hidden="true" />
                          )}
                        </span>
                        {group.title}
                        <span className="link-group-count">{group.items.length}</span>
                      </h3>
                      <ul className="ws-issue-list">
                        {group.items.map((issue, idx) => (
                          <IssueRow key={`${issue.path}-${idx}`} issue={issue} />
                        ))}
                      </ul>
                    </div>
                  ),
                )}
              </div>
            ) : (
              <ul className="ws-issue-list ws-issue-list-flat">
                {filtered.map((issue, idx) => (
                  <IssueRow key={`${issue.path}-${idx}`} issue={issue} />
                ))}
              </ul>
            )}
          </section>
        </>
      )}

      <ConfirmModal
        open={cleanOpen}
        title={t('workspace.cleanTitle')}
        tone="danger"
        size="md"
        busy={cleaning}
        confirmLabel={t('workspace.cleanConfirm')}
        onCancel={() => {
          if (!cleaning) setCleanOpen(false);
        }}
        onConfirm={() => void handleClean()}
        error={cleanError}
      >
        <p className="confirm-text">{t('workspace.cleanBody', { count: report?.cleanableCount ?? cleanable.length })}</p>
        {cleanable.length > 0 && (
          <div className="confirm-paths">
            <h4>{t('workspace.cleanPaths')}</h4>
            <ul className="path-list">
              {cleanable.map((issue) => (
                <li key={issue.path}>
                  <code>{issue.path}</code>
                  <span>{issue.detail}</span>
                </li>
              ))}
            </ul>
          </div>
        )}
      </ConfirmModal>
    </div>
  );
}

function WsStat({
  color,
  icon,
  value,
  label,
  highlight,
}: {
  color: string;
  icon: React.ReactNode;
  value: number;
  label: string;
  highlight?: boolean;
}) {
  return (
    <div className={cx('ws-stat glass', highlight && 'is-alert')} style={{ ['--c' as string]: color }}>
      <span
        className="ws-stat-icon"
        style={{ background: `${color}22`, color, borderColor: `${color}44` }}
        aria-hidden="true"
      >
        {icon}
      </span>
      <div className="ws-stat-text">
        <span className="ws-stat-value">{value}</span>
        <span className="ws-stat-label">{label}</span>
      </div>
    </div>
  );
}

function IssueRow({ issue }: { issue: HygieneIssue }) {
  const { t } = useI18n();
  const severityKey = `workspace.severity.${issue.severity}` as TKey;
  const kindKey = KIND_KEY[issue.kind];
  return (
    <li className="ws-issue" data-kind={issue.kind}>
      <span className={cx('ws-issue-icon', `tone-${issueTone(issue)}`)} aria-hidden="true">
        {issueIcon(issue)}
      </span>
      <div className="ws-issue-body">
        <div className="ws-issue-top">
          <code className="ws-issue-path" title={issue.path}>
            {issue.path}
          </code>
          <span className={cx('badge', SEVERITY_TONE[issue.severity] ?? 'tone-muted')}>
            {t(severityKey)}
          </span>
          <span className="badge tone-neutral">{kindKey ? t(kindKey) : issue.kind}</span>
          {issue.cleanable && (
            <span className="badge tone-success">
              <Eraser size={11} aria-hidden="true" />
              {t('workspace.cleanable')}
            </span>
          )}
        </div>
        <p className="ws-issue-detail">{issue.detail}</p>
      </div>
    </li>
  );
}
