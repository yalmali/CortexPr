import { useCallback, useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import {
  AlertCircle,
  AlertTriangle,
  CheckCircle2,
  FolderGit2,
  HardDrive,
  History,
  Info,
  RotateCcw,
  ShieldCheck,
  Terminal,
  X,
  XCircle,
} from 'lucide-react';
import { api } from '../api';
import { ConfirmModal } from '../components/ConfirmModal';
import {
  Badge,
  CopyButton,
  EmptyState,
  InlineError,
  PageHeader,
  SkeletonRows,
  Spinner,
  Switch,
} from '../components/ui';
import { useI18n } from '../i18n';
import { useToast } from '../toast';
import type { CheckpointInfo, Project, RollbackOutcome, Verification, ViewId } from '../types';
import {
  cx,
  formatBytes,
  formatDateTime,
  formatRelative,
  normalizeError,
  shortId,
  userError,
} from '../utils';

const RESULT_TONE: Record<string, 'success' | 'danger' | 'warn'> = {
  pass: 'success',
  fail: 'danger',
  error: 'warn',
};

const RESULT_ICON: Record<string, React.ReactNode> = {
  pass: <CheckCircle2 size={14} aria-hidden="true" />,
  fail: <XCircle size={14} aria-hidden="true" />,
  error: <AlertCircle size={14} aria-hidden="true" />,
};

function cpKindInfo(kind: string): { labelKey: 'checkpoints.kind.manual' | 'checkpoints.kind.recovery' | 'checkpoints.kind.other'; color: string } {
  if (kind === 'manual') return { labelKey: 'checkpoints.kind.manual', color: '#8b5cf6' };
  if (kind.includes('recovery') || kind.includes('rollback')) {
    return { labelKey: 'checkpoints.kind.recovery', color: '#f59e0b' };
  }
  return { labelKey: 'checkpoints.kind.other', color: '#22d3ee' };
}

export function CheckpointsView({
  project,
  refreshKey,
  onRefresh,
  onNavigate,
}: {
  project: Project;
  refreshKey: number;
  onRefresh: () => void;
  onNavigate: (view: ViewId) => void;
}) {
  const { t, lang } = useI18n();
  const labelRef = useRef<HTMLInputElement>(null);
  const { toast } = useToast();

  const [checkpoints, setCheckpoints] = useState<CheckpointInfo[]>([]);
  const [verifications, setVerifications] = useState<Verification[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);

  const [label, setLabel] = useState('');
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);

  const [target, setTarget] = useState<CheckpointInfo | null>(null);
  const [removeCreated, setRemoveCreated] = useState(true);
  const [rolling, setRolling] = useState(false);
  const [rollbackError, setRollbackError] = useState<string | null>(null);

  const [outcome, setOutcome] = useState<{ result: RollbackOutcome; label: string } | null>(null);

  const seqRef = useRef(0);
  const prevProjectRef = useRef(project.id);
  const hasRoot = Boolean(project.rootPath);

  const load = useCallback(async () => {
    const seq = ++seqRef.current;
    setError(null);
    try {
      const [cps, vers] = await Promise.all([
        api.checkpoints(project.id, 100),
        api.verifications(project.id, 100),
      ]);
      if (seq !== seqRef.current) return;
      setCheckpoints(cps);
      setVerifications(vers);
      setLoading(false);
    } catch (err) {
      if (seq !== seqRef.current) return;
      setError(normalizeError(err));
      setLoading(false);
    }
  }, [project.id]);

  useEffect(() => {
    if (prevProjectRef.current !== project.id) {
      prevProjectRef.current = project.id;
      setLabel('');
      setCreateError(null);
      setTarget(null);
      setOutcome(null);
      setRollbackError(null);
      setCheckpoints([]);
      setVerifications([]);
      setLoading(true);
    }
  }, [project.id]);

  useEffect(() => {
    setLoading(true);
    void load();
  }, [refreshKey, reloadTick, load]);

  const handleCreate = async (event: FormEvent) => {
    event.preventDefault();
    if (creating || !hasRoot) return;
    setCreating(true);
    setCreateError(null);
    try {
      const cp = await api.createCheckpoint(project.id, label.trim() || undefined);
      setLabel('');
      toast('success', t('checkpoints.created', { label: cp.label }));
      await load();
      onRefresh();
    } catch (err) {
      setCreateError(userError(err, t));
    } finally {
      setCreating(false);
    }
  };

  const openRollbackModal = (cp: CheckpointInfo) => {
    setTarget(cp);
    setRemoveCreated(true);
    setRollbackError(null);
  };

  const handleRollback = async () => {
    if (!target || rolling) return;
    setRolling(true);
    setRollbackError(null);
    try {
      const res = await api.rollbackCheckpoint(project.id, target.id, removeCreated);
      setOutcome({ result: res, label: target.label });
      setTarget(null);
      if (res.status === 'complete') {
        toast('success', t('checkpoints.rollbackDone', { restored: res.restoredCount, removed: res.removedCreatedCount }));
      } else {
        toast('error', t(res.status === 'failed' ? 'checkpoints.resultFailed' : 'checkpoints.resultIncomplete'));
      }
      await load();
      onRefresh();
    } catch (err) {
      setRollbackError(userError(err, t));
    } finally {
      setRolling(false);
    }
  };

  return (
    <div className="view view-checkpoints">
      <PageHeader title={t('checkpoints.title')} subtitle={t('checkpoints.subtitle')} />

      {!hasRoot && (
        <div className="notice notice-warn" role="status">
          <FolderGit2 size={18} aria-hidden="true" />
          <div>
            <strong>{t('checkpoints.noRootTitle')}</strong>
            <p>{t('checkpoints.noRootDesc')}</p>
          </div>
        </div>
      )}

      {outcome && (
        <div className="result-banner glass" role="status">
          <div className="result-banner-head">
            <span className="result-banner-icon" aria-hidden="true">
              {outcome.result.status === 'complete' ? <CheckCircle2 size={18} /> : <AlertTriangle size={18} />}
            </span>
            <h2>{t(outcome.result.status === 'complete' ? 'checkpoints.resultTitle'
              : outcome.result.status === 'failed' ? 'checkpoints.resultFailed' : 'checkpoints.resultIncomplete')}</h2>
            <button
              type="button"
              className="icon-btn"
              onClick={() => setOutcome(null)}
              aria-label={t('common.dismiss')}
            >
              <X size={16} aria-hidden="true" />
            </button>
          </div>
          <div className="result-banner-stats">
            <Badge tone="success">{t('checkpoints.resultRestored', { count: outcome.result.restoredCount })}</Badge>
            <Badge tone="info">{t('checkpoints.resultUnchanged', { count: outcome.result.unchangedCount })}</Badge>
            <Badge tone="violet">{t('checkpoints.resultRemoved', { count: outcome.result.removedCreatedCount })}</Badge>
            {outcome.result.skippedCount > 0 && (
              <Badge tone="warn">{t('checkpoints.resultSkipped', { count: outcome.result.skippedCount })}</Badge>
            )}
          </div>
          <div className="result-banner-recovery">
            <span>{t('checkpoints.resultRecovery', { id: '' }).trim()}</span>
            <code>{outcome.result.recoveryCheckpointId}</code>
            <CopyButton text={outcome.result.recoveryCheckpointId} iconOnly title={t('detail.copyId')} />
          </div>
          {outcome.result.removedCreatedPaths.length > 0 && (
            <div className="result-banner-section">
              <h3>{t('checkpoints.resultRemovedPaths')}</h3>
              <ul className="path-list">
                {outcome.result.removedCreatedPaths.map((p) => (
                  <li key={p}>
                    <code>{p}</code>
                  </li>
                ))}
              </ul>
            </div>
          )}
          {outcome.result.errors.length > 0 && (
            <div className="result-banner-section result-banner-errors">
              <h3>{t('checkpoints.resultErrors')}</h3>
              <ul className="error-list">
                {outcome.result.errors.map((e, i) => (
                  <li key={i}>{e}</li>
                ))}
              </ul>
            </div>
          )}
          {outcome.result.warnings.length > 0 && (
            <div className="result-banner-section">
              <h3>{t('checkpoints.resultWarnings')}</h3>
              <ul className="error-list">
                {outcome.result.warnings.map((warning, index) => <li key={index}>{warning}</li>)}
              </ul>
            </div>
          )}
        </div>
      )}

      {error && !loading && (
        <InlineError
          message={`${t('checkpoints.loadError')} ${error}`}
          onRetry={() => setReloadTick((n) => n + 1)}
        />
      )}

      <div className="cp-grid">
        <div className="cp-col">
          <section className="glass panel-card cp-create">
            <div className="section-head">
              <div>
                <h2 className="section-title section-title-sm">{t('checkpoints.createTitle')}</h2>
              </div>
              <span className="section-icon" aria-hidden="true">
                <History size={17} />
              </span>
            </div>
            <form className="cp-form" onSubmit={(e) => void handleCreate(e)}>
              <div className="field cp-form-field">
                <label className="field-label" htmlFor="cp-label">
                  {t('checkpoints.label')}
                </label>
                <input
                  id="cp-label"
                  ref={labelRef}
                  className="input"
                  type="text"
                  value={label}
                  onChange={(e) => {
                    setLabel(e.target.value);
                    if (createError) setCreateError(null);
                  }}
                  placeholder={t('checkpoints.labelPlaceholder')}
                  maxLength={120}
                  autoComplete="off"
                  disabled={!hasRoot || creating}
                />
              </div>
              <button type="submit" className="btn btn-primary cp-create-btn" disabled={!hasRoot || creating}>
                {creating ? <Spinner size={15} /> : <History size={15} aria-hidden="true" />}
                {creating ? t('checkpoints.creating') : t('checkpoints.create')}
              </button>
            </form>
            {createError && (
              <div className="inline-error" role="alert">
                {createError}
              </div>
            )}
            <p className="cp-explainer">
              <Info size={15} aria-hidden="true" />
              <span>{t('checkpoints.explainer')}</span>
            </p>
          </section>

          <section className="cp-timeline-section">
            <div className="section-head section-head-tight">
              <div>
                <h2 className="section-title section-title-sm">{t('checkpoints.listTitle')}</h2>
              </div>
              <span className="count-pill">{t('checkpoints.listSubtitle')}</span>
            </div>

            {loading && checkpoints.length === 0 && (
              <div className="glass panel-card">
                <SkeletonRows rows={3} />
              </div>
            )}

            {!loading && checkpoints.length === 0 && !error && (
              <div className="glass panel-card">
                <EmptyState
                  compact
                  icon={<History size={22} aria-hidden="true" />}
                  title={t('checkpoints.empty')}
                  desc={t('checkpoints.emptyDesc')}
                >
                  <button type="button" className="btn btn-primary btn-sm" onClick={() => labelRef.current?.focus()}>
                    {t('checkpoints.nameFirst')}
                  </button>
                </EmptyState>
              </div>
            )}

            {checkpoints.length > 0 && (
              <ol className="timeline">
                {checkpoints.map((cp) => {
                  const kind = cpKindInfo(cp.kind);
                  const meta = cp.meta as Record<string, unknown> | null;
                  const skippedLarge = Number(meta?.skippedLarge ?? 0);
                  return (
                    <li className="timeline-item" key={cp.id}>
                      <span
                        className="timeline-dot"
                        style={{
                          background: kind.color,
                          boxShadow: `0 0 0 4px ${kind.color}22, 0 0 14px ${kind.color}88`,
                        }}
                        aria-hidden="true"
                      />
                      <article className="timeline-card glass">
                        <div className="cp-card-head">
                          <div className="cp-card-title-wrap">
                            <h3 className="cp-label">{cp.label}</h3>
                            <div className="cp-meta">
                              <span
                                className="badge"
                                style={{
                                  color: kind.color,
                                  background: `${kind.color}1f`,
                                  borderColor: `${kind.color}44`,
                                }}
                              >
                                {t(kind.labelKey)}
                              </span>
                              <code className="cp-id" title={cp.id}>
                                {shortId(cp.id)}
                              </code>
                              <span title={formatDateTime(cp.createdAt, lang)}>
                                {formatRelative(cp.createdAt, lang)}
                              </span>
                              <span className="cp-abs-time">{formatDateTime(cp.createdAt, lang)}</span>
                            </div>
                          </div>
                          <button
                            type="button"
                            className="btn btn-ghost btn-sm"
                            onClick={() => openRollbackModal(cp)}
                            disabled={!hasRoot}
                          >
                            <RotateCcw size={14} aria-hidden="true" />
                            {t('checkpoints.rollback')}
                          </button>
                        </div>
                        <div className="cp-card-stats">
                          <span className="cp-stat">
                            <History size={13} aria-hidden="true" />
                            {t('checkpoints.files', { count: cp.fileCount })}
                          </span>
                          <span className="cp-stat">
                            <HardDrive size={13} aria-hidden="true" />
                            {formatBytes(cp.byteCount, lang)}
                          </span>
                          {typeof meta?.newFiles === 'number' && (
                            <span className="cp-stat">
                              {t('checkpoints.newCopies', {
                                count: meta.newFiles,
                                size: formatBytes(Number(meta.newBytes ?? 0), lang),
                              })}
                            </span>
                          )}
                          {skippedLarge > 0 && (
                            <span className="cp-stat cp-stat-warn">
                              <AlertTriangle size={13} aria-hidden="true" />
                              {t('checkpoints.skippedLarge', { count: skippedLarge })}
                            </span>
                          )}
                        </div>
                      </article>
                    </li>
                  );
                })}
              </ol>
            )}
          </section>
        </div>

        <div className="cp-col">
          <section className="cp-verifications-section">
            <div className="section-head section-head-tight">
              <div>
                <h2 className="section-title section-title-sm">{t('checkpoints.verificationsTitle')}</h2>
                <p className="section-subtitle">{t('checkpoints.verificationsSubtitle')}</p>
              </div>
              <span className="section-icon" aria-hidden="true">
                <ShieldCheck size={17} />
              </span>
            </div>

            {loading && verifications.length === 0 && (
              <div className="glass panel-card">
                <SkeletonRows rows={3} />
              </div>
            )}

            {!loading && verifications.length === 0 && !error && (
              <div className="glass panel-card">
                <EmptyState
                  compact
                  icon={<ShieldCheck size={22} aria-hidden="true" />}
                  title={t('checkpoints.verificationsEmpty')}
                  desc={t('checkpoints.verificationsEmptyDesc')}
                >
                  <button type="button" className="btn btn-primary btn-sm" onClick={() => onNavigate('connect')}>
                    {t('checkpoints.connectTool')}
                  </button>
                </EmptyState>
              </div>
            )}

            {verifications.length > 0 && (
              <ul className="ver-list">
                {verifications.map((v) => {
                  const tone = RESULT_TONE[v.result] ?? 'warn';
                  return (
                    <li key={v.id} className={cx('ver-card glass', `ver-${v.result}`)}>
                      <div className="ver-head">
                        <Badge tone={tone}>
                          {RESULT_ICON[v.result] ?? <AlertCircle size={14} aria-hidden="true" />}
                          {t(`verifications.result.${v.result}` as 'verifications.result.pass')}
                        </Badge>
                        <h3 className="ver-name">{v.name}</h3>
                        <span className="ver-time" title={formatDateTime(v.createdAt, lang)}>
                          {formatRelative(v.createdAt, lang)}
                        </span>
                      </div>
                      {v.command && (
                        <div className="ver-cmd">
                          <Terminal size={13} aria-hidden="true" />
                          <code>{v.command}</code>
                        </div>
                      )}
                      {v.notes && <p className="ver-notes">{v.notes}</p>}
                      {(v.autoReverted || v.checkpointId) && (
                        <div className="ver-foot">
                          {v.autoReverted && (
                            <span className="auto-chip">
                              <RotateCcw size={12} aria-hidden="true" />
                              {t('verifications.autoReverted')}
                            </span>
                          )}
                          {v.checkpointId && (
                            <span className="ver-cp" title={v.checkpointId}>
                              {t('verifications.checkpoint', { id: shortId(v.checkpointId) })}
                            </span>
                          )}
                        </div>
                      )}
                      {v.rollbackSummary && (
                        <p className="ver-rollback">
                          <RotateCcw size={13} aria-hidden="true" />
                          <span>{v.rollbackSummary}</span>
                        </p>
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
          </section>
        </div>
      </div>

      <ConfirmModal
        open={target !== null}
        title={t('checkpoints.modalTitle')}
        tone="danger"
        size="md"
        busy={rolling}
        confirmLabel={t('checkpoints.modalConfirm')}
        cancelLabel={t('checkpoints.modalKeep')}
        onCancel={() => {
          if (!rolling) setTarget(null);
        }}
        onConfirm={() => void handleRollback()}
        error={rollbackError}
      >
        {target && (
          <>
            <p className="confirm-text">{t('checkpoints.modalBody', { label: target.label })}</p>
            <div className="confirm-kv">
              <code className="cp-id" title={target.id}>{shortId(target.id)}</code>
              <span>{t('checkpoints.files', { count: target.fileCount })}</span>
              <span>{formatDateTime(target.createdAt, lang)}</span>
            </div>
            <div className="confirm-switch">
              <Switch
                checked={removeCreated}
                onChange={setRemoveCreated}
                disabled={rolling}
                label={t('checkpoints.modalRemoveCreated')}
              />
              <p className="field-hint">{t('checkpoints.modalRemoveHint')}</p>
            </div>
            <p className="confirm-note">{t('checkpoints.modalRecovery')}</p>
          </>
        )}
      </ConfirmModal>
    </div>
  );
}
