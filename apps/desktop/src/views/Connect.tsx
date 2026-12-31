import { useCallback, useEffect, useRef, useState } from 'react';
import {
  AppWindow,
  BookOpen,
  CheckCircle2,
  ChevronDown,
  Cpu,
  Eye,
  FileDiff,
  Plug,
  ShieldCheck,
  Sparkles,
  Wrench,
  X,
} from 'lucide-react';
import { api } from '../api';
import { ConfirmModal } from '../components/ConfirmModal';
import {
  Badge,
  CopyButton,
  InlineError,
  PageHeader,
  Skeleton,
  Spinner,
} from '../components/ui';
import { useI18n, type TKey } from '../i18n';
import { useToast } from '../toast';
import type {
  ApplyOutcome,
  Boot,
  IntegrationInfo,
  IntegrationPreview,
  Project,
} from '../types';
import { cx, normalizeError, userError } from '../utils';

const TOOLS = [
  'task',
  'context_pack',
  'remember',
  'search',
  'link',
  'checkpoint',
  'verify',
  'workspace',
  'code',
  'skill',
  'hygiene',
  'settings',
  'ext',
  'roll',
] as const;

const TARGET_STYLE: Record<string, { mark: string; from: string; to: string }> = {
  opencode: { mark: 'OC', from: '#8b5cf6', to: '#22d3ee' },
  'claude-code': { mark: 'CC', from: '#f59e0b', to: '#f472b6' },
  cursor: { mark: 'Cu', from: '#3b82f6', to: '#22d3ee' },
  codex: { mark: 'Cx', from: '#10b981', to: '#34d399' },
};

export function ConnectView({
  project,
  boot,
  refreshKey,
}: {
  project: Project | null;
  boot: Boot;
  refreshKey: number;
}) {
  const { t } = useI18n();
  const { toast } = useToast();

  const [infos, setInfos] = useState<IntegrationInfo[] | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);

  const [preview, setPreview] = useState<IntegrationPreview | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState<string | null>(null);

  const [applyOpen, setApplyOpen] = useState(false);
  const [applying, setApplying] = useState(false);
  const [applyError, setApplyError] = useState<string | null>(null);
  const [outcome, setOutcome] = useState<ApplyOutcome | null>(null);

  const [revokeOpen, setRevokeOpen] = useState(false);
  const [revoking, setRevoking] = useState(false);
  const [revokeError, setRevokeError] = useState<string | null>(null);

  const [skill, setSkill] = useState<string | null>(null);
  const [skillError, setSkillError] = useState<string | null>(null);

  const seqRef = useRef(0);
  const previewSeq = useRef(0);
  const projectIdRef = useRef(project?.id);
  projectIdRef.current = project?.id;

  const loadInfos = useCallback(async () => {
    const seq = ++seqRef.current;
    setLoading(true);
    setError(null);
    try {
      const res = await api.integrations(project?.id);
      if (seq !== seqRef.current) return;
      setInfos(res);
      setLoading(false);
    } catch (err) {
      if (seq !== seqRef.current) return;
      setError(normalizeError(err));
      setLoading(false);
    }
  }, [project?.id]);

  // Switching projects invalidates every preview/outcome from the old project
  // so Apply can never write to a project the user did not preview.
  useEffect(() => {
    previewSeq.current += 1;
    seqRef.current += 1;
    setInfos(null);
    setLoading(true);
    setError(null);
    setPreview(null);
    setPreviewError(null);
    setPreviewLoading(false);
    setApplyOpen(false);
    setApplyError(null);
    setOutcome(null);
    setRevokeOpen(false);
    setRevokeError(null);
  }, [project?.id]);

  useEffect(() => {
    void loadInfos();
  }, [loadInfos, refreshKey, reloadTick]);

  useEffect(() => {
    let cancelled = false;
    api
      .skillText()
      .then((text) => {
        if (!cancelled) setSkill(text);
      })
      .catch((err) => {
        if (!cancelled) setSkillError(normalizeError(err));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const opencode = infos?.find((i) => i.target === 'opencode') ?? null;
  const others = infos?.filter((i) => i.target !== 'opencode') ?? [];

  const handlePreview = async () => {
    if (previewLoading) return;
    const requestedProject = project?.id;
    const seq = ++previewSeq.current;
    setPreviewLoading(true);
    setPreviewError(null);
    setPreview(null);
    try {
      const res = await api.integrationPreview('opencode', requestedProject);
      if (seq !== previewSeq.current || projectIdRef.current !== requestedProject) return;
      setPreview(res);
      setPreviewLoading(false);
    } catch (err) {
      if (seq !== previewSeq.current || projectIdRef.current !== requestedProject) return;
      setPreviewError(userError(err, t));
      setPreviewLoading(false);
    }
  };

  const handleApply = async () => {
    if (applying) return;
    const requestedProject = project?.id;
    setApplying(true);
    setApplyError(null);
    try {
      const res = await api.integrationApply('opencode', requestedProject);
      if (projectIdRef.current !== requestedProject) return;
      setOutcome(res);
      setApplyOpen(false);
      setPreview(null);
      toast('success', t('connect.applied'));
      await loadInfos();
    } catch (err) {
      if (projectIdRef.current !== requestedProject) return;
      setApplyError(userError(err, t));
    } finally {
      setApplying(false);
    }
  };

  const handleRevoke = async () => {
    if (revoking) return;
    const requestedProject = project?.id;
    setRevoking(true);
    setRevokeError(null);
    try {
      await api.integrationRevoke('opencode', requestedProject);
      if (projectIdRef.current !== requestedProject) return;
      setRevokeOpen(false);
      setPreview(null);
      setOutcome(null);
      toast('success', t('connect.revoked'));
      await loadInfos();
    } catch (err) {
      if (projectIdRef.current !== requestedProject) return;
      setRevokeError(userError(err, t));
    } finally {
      setRevoking(false);
    }
  };

  const enabled = Boolean(opencode?.configured || opencode?.skillInstalled);

  return (
    <div className="view view-connect">
      <PageHeader title={t('connect.title')} subtitle={t('connect.subtitle')} />

      <div className="connect-intro-grid">
        <div className="glass intro-card">
          <span className="intro-icon" style={{ color: '#22d3ee', background: '#22d3ee1f', borderColor: '#22d3ee44' }} aria-hidden="true">
            <Cpu size={18} />
          </span>
          <div>
            <h2>{t('connect.coreTitle')}</h2>
            <p>{t('connect.coreDesc')}</p>
          </div>
        </div>
        <div className="glass intro-card">
          <span className="intro-icon" style={{ color: '#a78bfa', background: '#8b5cf61f', borderColor: '#8b5cf644' }} aria-hidden="true">
            <AppWindow size={18} />
          </span>
          <div>
            <h2>{t('connect.guiTitle')}</h2>
            <p>{t('connect.guiDesc')}</p>
          </div>
        </div>
      </div>

      {loading && !infos && (
        <div className="glass panel-card" aria-busy="true">
          <div className="oc-skeleton">
            <Skeleton width={48} height={48} radius={14} />
            <div className="oc-skeleton-lines">
              <Skeleton width={180} height={20} />
              <Skeleton width="70%" height={12} />
              <Skeleton width="52%" height={12} />
            </div>
          </div>
        </div>
      )}

      {error && !infos && (
        <InlineError
          message={`${t('connect.loadError')} ${error}`}
          onRetry={() => setReloadTick((n) => n + 1)}
        />
      )}

      {opencode && (
        <section className="glass panel-card oc-card">
          <div className="oc-head">
            <div className="oc-ident">
              <ToolMark target="opencode" large />
              <div className="oc-ident-text">
                <div className="oc-name-row">
                  <h2 className="oc-name">{opencode.name}</h2>
                  <Badge tone="violet">
                    <Sparkles size={11} aria-hidden="true" />
                    {t('connect.recommended')}
                  </Badge>
                </div>
                <p className="oc-desc">{t('connect.hostDesc', { name: opencode.name })}</p>
              </div>
            </div>
            <div className="oc-badges">
              <Badge tone={opencode.detected ? 'success' : 'muted'}>
                {opencode.detected ? t('connect.detected') : t('connect.notDetected')}
              </Badge>
              <Badge tone={opencode.configured ? 'success' : 'warn'}>
                {opencode.configured ? t('connect.mcpConfigured') : t('connect.mcpNotConfigured')}
              </Badge>
              <Badge tone={opencode.skillInstalled ? 'success' : 'warn'}>
                {opencode.skillInstalled ? t('connect.skillInstalled') : t('connect.skillNotInstalled')}
              </Badge>
            </div>
          </div>

          <div className="oc-paths">
            <div className="oc-path-row">
              <span className="oc-path-label">{t('connect.config')}</span>
              <code className="oc-path" title={opencode.configPath}>{opencode.configPath}</code>
              <span className={cx('path-state', opencode.configExists ? 'is-ok' : 'is-missing')}>
                {opencode.configExists ? t('connect.exists') : t('connect.missing')}
              </span>
            </div>
            {opencode.skillPath && (
              <div className="oc-path-row">
                <span className="oc-path-label">{t('connect.skill')}</span>
                <code className="oc-path" title={opencode.skillPath}>{opencode.skillPath}</code>
                <span className={cx('path-state', opencode.skillInstalled ? 'is-ok' : 'is-missing')}>
                  {opencode.skillInstalled ? t('connect.skillInstalled') : t('connect.skillNotInstalled')}
                </span>
              </div>
            )}
          </div>

          <div className="oc-actions">
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => void handlePreview()}
              disabled={previewLoading}
            >
              {previewLoading ? <Spinner size={15} /> : <Eye size={15} aria-hidden="true" />}
              {previewLoading ? t('connect.previewing') : t('connect.preview')}
            </button>
            {preview && (
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => {
                  setApplyError(null);
                  setApplyOpen(true);
                }}
              >
                <Plug size={15} aria-hidden="true" />
                {t('connect.apply')}
              </button>
            )}
            {enabled && (
              <button
                type="button"
                className="btn-text-danger"
                onClick={() => {
                  setRevokeError(null);
                  setRevokeOpen(true);
                }}
              >
                {t('connect.revoke')}
              </button>
            )}
            {opencode.applyHint && !preview && <span className="oc-hint">{t('connect.applyHint')}</span>}
          </div>

          {(previewLoading || previewError || preview) && (
            <div className="preview-panel">
              {previewError && (
                <InlineError
                  message={previewError}
                  onRetry={() => void handlePreview()}
                />
              )}
              {!previewError && !preview && previewLoading && (
                <div className="preview-loading" role="status">
                  <Spinner size={16} />
                  <span>{t('connect.previewing')}</span>
                </div>
              )}
              {preview && (
                <>
                  <div className="preview-head">
                    <h3 className="preview-title">
                      <FileDiff size={16} aria-hidden="true" />
                      {t('connect.previewTitle')}
                    </h3>
                    <button
                      type="button"
                      className="icon-btn"
                      onClick={() => setPreview(null)}
                      aria-label={t('common.close')}
                    >
                      <X size={16} aria-hidden="true" />
                    </button>
                  </div>

                  {preview.alreadyConfigured && (
                    <div className="preview-info">
                      <CheckCircle2 size={14} aria-hidden="true" />
                      {t('connect.alreadyConfigured')}
                    </div>
                  )}

                  <div className="preview-grid">
                    <div className="preview-summary-col">
                      <h4 className="preview-col-title">{t('connect.diffSummary')}</h4>
                      <ul className="preview-summary">
                        {preview.diffSummary.map((line, i) => (
                          <li key={i}>
                            <CheckCircle2 size={14} aria-hidden="true" />
                            <span>{line}</span>
                          </li>
                        ))}
                      </ul>
                      <p className="preview-note">
                        {preview.configExists ? t('connect.backupNote') : t('connect.newFileNote')}
                      </p>
                      {preview.skillInstalled && preview.skillPath && (
                        <p className="preview-note">
                          {t('connect.skillInstalledAt', { path: preview.skillPath })}
                        </p>
                      )}
                    </div>
                    <div className="preview-diff-col">
                      <h4 className="preview-col-title">{t('connect.diffPreview')}</h4>
                      <pre className="diff-block" tabIndex={0}>{renderDiff(preview.diffPreview ?? preview.snippet)}</pre>
                    </div>
                  </div>

                  <div className="preview-actions">
                    <button type="button" className="btn btn-ghost" onClick={() => setPreview(null)}>
                      {t('common.cancel')}
                    </button>
                    <button
                      type="button"
                      className="btn btn-primary"
                      onClick={() => {
                        setApplyError(null);
                        setApplyOpen(true);
                      }}
                    >
                      <Plug size={15} aria-hidden="true" />
                      {t('connect.apply')}
                    </button>
                  </div>
                </>
              )}
            </div>
          )}

          {outcome && (
            <div className="apply-outcome" role="status">
              <span className="apply-outcome-icon" aria-hidden="true">
                <CheckCircle2 size={18} />
              </span>
              <div className="apply-outcome-body">
                <h3>{t('connect.applyOutcome')}</h3>
                <p>{outcome.message}</p>
                <ul>
                  {outcome.diffSummary.map((line, i) => (
                    <li key={i}>{line}</li>
                  ))}
                </ul>
                {outcome.backupPath && (
                  <code className="apply-outcome-path">{t('connect.backupCreated', { path: outcome.backupPath })}</code>
                )}
                {outcome.skillPath && (
                  <code className="apply-outcome-path">{t('connect.skillWritten', { path: outcome.skillPath })}</code>
                )}
              </div>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setOutcome(null)}
                aria-label={t('common.dismiss')}
              >
                <X size={16} aria-hidden="true" />
              </button>
            </div>
          )}
        </section>
      )}

      {others.length > 0 && (
        <section className="connect-others">
          <div className="section-head section-head-tight">
            <div>
              <h2 className="section-title">{t('connect.otherTitle')}</h2>
              <p className="section-subtitle">{t('connect.otherSubtitle')}</p>
            </div>
          </div>
          <div className="int-grid">
            {others.map((info) => (
              <IntegrationCard key={info.target} info={info} />
            ))}
          </div>
        </section>
      )}

      <div className="connect-bottom-grid">
        <section className="glass panel-card tools-card">
          <div className="section-head">
            <div>
              <h2 className="section-title">{t('connect.toolsTitle')}</h2>
              <p className="section-subtitle">{t('connect.toolsSubtitle')}</p>
            </div>
            <div className="tools-chips">
              <span className="cost-chip">{t('connect.toolsCount', { count: boot.mcpToolCount })}</span>
              <span className="cost-chip cost-chip-cyan">
                {t('connect.toolsCost', { tokens: boot.mcpToolTokens })}
              </span>
            </div>
          </div>
          <ul className="tool-list">
            {TOOLS.map((name) => (
              <li key={name} className="tool-row">
                <span className="tool-icon" aria-hidden="true">
                  <Wrench size={14} />
                </span>
                <div className="tool-text">
                  <code className="tool-name">{name}</code>
                  <p>{t(`tool.${name}.desc` as TKey)}</p>
                </div>
              </li>
            ))}
          </ul>
        </section>

        <details className="glass panel-card skill-card">
          <summary className="skill-summary">
            <span className="skill-icon" aria-hidden="true">
              <BookOpen size={18} />
            </span>
            <span className="skill-summary-text">
              <span className="section-title section-title-sm">{t('connect.skillTitle')}</span>
              <span className="section-subtitle">{t('connect.skillSubtitle')}</span>
            </span>
            <ChevronDown size={18} className="skill-chevron" aria-hidden="true" />
          </summary>
          <div className="skill-body">
            <div className="skill-body-head">
              <span className="skill-file">skills/cortex/SKILL.md</span>
              {skill && (
                <CopyButton
                  text={skill}
                  label={t('connect.skillCopy')}
                  successMessage={t('connect.skillCopied')}
                  className="btn btn-ghost btn-sm"
                />
              )}
            </div>
            {skillError && (
              <InlineError message={`${t('connect.skillError')}: ${skillError}`} />
            )}
            {!skill && !skillError && (
              <div className="preview-loading" role="status">
                <Spinner size={16} />
                <span>{t('common.loading')}</span>
              </div>
            )}
            {skill && (
              <pre className="code-block skill-text" tabIndex={0}>
                {skill}
              </pre>
            )}
          </div>
        </details>
      </div>

      {/* -------------------------------------------------------- modals */}
      <ConfirmModal
        open={applyOpen}
        title={t('connect.applyModalTitle')}
        tone="primary"
        size="md"
        busy={applying}
        confirmLabel={t('connect.applyModalConfirm')}
        icon={<Plug size={18} aria-hidden="true" />}
        onCancel={() => {
          if (!applying) setApplyOpen(false);
        }}
        onConfirm={() => void handleApply()}
        error={applyError}
      >
        <p className="confirm-text">{t('connect.applyModalBody')}</p>
        <div className="confirm-note-block">
          <ShieldCheck size={15} aria-hidden="true" />
          <span>{t('connect.applyModalBackup')}</span>
        </div>
        {preview && (
          <div className="confirm-paths">
            <h4>{t('connect.diffSummary')}</h4>
            <ul className="preview-summary">
              {preview.diffSummary.map((line, i) => (
                <li key={i}>
                  <CheckCircle2 size={14} aria-hidden="true" />
                  <span>{line}</span>
                </li>
              ))}
            </ul>
          </div>
        )}
      </ConfirmModal>

      <ConfirmModal
        open={revokeOpen}
        title={t('connect.revokeModalTitle')}
        tone="danger"
        size="sm"
        busy={revoking}
        confirmLabel={t('connect.revokeModalConfirm')}
        onCancel={() => {
          if (!revoking) setRevokeOpen(false);
        }}
        onConfirm={() => void handleRevoke()}
        error={revokeError}
      >
        <p className="confirm-text">{t('connect.revokeModalBody')}</p>
        {opencode && (
          <div className="confirm-kv">
            <code className="oc-path">{opencode.configPath}</code>
          </div>
        )}
      </ConfirmModal>
    </div>
  );
}

function ToolMark({ target, large }: { target: string; large?: boolean }) {
  const style = TARGET_STYLE[target] ?? { mark: target.slice(0, 2).toUpperCase(), from: '#8b94b0', to: '#e8ecf8' };
  return (
    <span
      className={cx('tool-mark', large && 'tool-mark-lg')}
      style={{ background: `linear-gradient(135deg, ${style.from}33, ${style.to}22)`, borderColor: `${style.from}55`, color: '#e8ecf8' }}
      aria-hidden="true"
    >
      <span style={{ background: `linear-gradient(135deg, ${style.from}, ${style.to})`, WebkitBackgroundClip: 'text', backgroundClip: 'text', color: 'transparent' }}>
        {style.mark}
      </span>
    </span>
  );
}

function IntegrationCard({ info }: { info: IntegrationInfo }) {
  const { t } = useI18n();
  return (
    <article className="glass int-card">
      <div className="int-head">
        <div className="int-ident">
          <ToolMark target={info.target} />
          <div>
            <h3 className="int-name">{info.name}</h3>
            <div className="int-badges">
              <Badge tone={info.detected ? 'success' : 'muted'}>
                {info.detected ? t('connect.detected') : t('connect.notDetected')}
              </Badge>
              <Badge tone={info.configured ? 'success' : 'muted'}>
                {info.configured ? t('connect.configured') : t('connect.notConfigured')}
              </Badge>
            </div>
          </div>
        </div>
      </div>

      <p className="int-desc">{t('connect.manualDesc', { name: info.name, target: info.target })}</p>

      <div className="int-path">
        <span className="oc-path-label">{t('connect.config')}</span>
        <code className="oc-path" title={info.configPath}>{info.configPath}</code>
        <span className={cx('path-state', info.configExists ? 'is-ok' : 'is-missing')}>
          {info.configExists ? t('connect.exists') : t('connect.missing')}
        </span>
      </div>

      <div className="int-snippet">
        <div className="int-snippet-head">
          <span className="preview-col-title" lang={info.preview ? 'en' : undefined}>{info.preview ?? t('connect.snippet')}</span>
          <CopyButton
            text={info.snippet}
            label={t('connect.copySnippet')}
            iconOnly
            title={t('connect.copySnippet')}
          />
        </div>
        <pre className="code-block code-block-sm" tabIndex={0}>{info.snippet}</pre>
      </div>

      {info.applyHint?.includes('\n') && (
        <pre className="code-block code-block-sm code-block-soft" tabIndex={0}>{info.applyHint}</pre>
      )}

      {info.skillPath && (
        <div className="int-skill-row">
          <span className="oc-path-label">{t('connect.skill')}</span>
          <code className="oc-path" title={info.skillPath}>{info.skillPath}</code>
        </div>
      )}
    </article>
  );
}

function renderDiff(text: string) {
  const lines = text.split('\n');
  return lines.map((line, i) => {
    let cls = 'diff-line';
    if (line.startsWith('+')) cls += ' diff-add';
    else if (line.startsWith('-')) cls += ' diff-del';
    else if (line.startsWith('(')) cls += ' diff-muted';
    return (
      <span key={i} className={cls}>
        {line || ' '}
        {'\n'}
      </span>
    );
  });
}
