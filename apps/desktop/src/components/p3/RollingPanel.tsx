import { useCallback, useEffect, useRef, useState } from 'react';
import {
  Archive,
  FileText,
  Plus,
  RefreshCw,
  RotateCcw,
  Trash2,
} from 'lucide-react';
import { api } from '../../api';
import { useI18n } from '../../i18n';
import { useToast } from '../../toast';
import type {
  Project,
  RollExpandReport,
  RollRenderReport,
  RollStreamSummary,
} from '../../types';
import { formatNumber, normalizeError, userError } from '../../utils';
import { InlineError, Spinner } from '../ui';

const normStream = (value: string): string => value.trim().toLowerCase() || 'default';

/**
 * Rolling context manager: append raw chunks, compact only the uncompacted
 * tail into a new immutable block (earlier blocks stay byte-identical for
 * prefix caching), inspect the stable prefix + tail, expand archived raw
 * chunks, rebase or reset. Gated by `rolling.enabled`.
 */
export function RollingPanel({ project }: { project: Project | null }) {
  const { t, lang } = useI18n();
  const { toast } = useToast();
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [streams, setStreams] = useState<RollStreamSummary[]>([]);
  const [stream, setStream] = useState('default');
  const [status, setStatus] = useState<RollStreamSummary | null>(null);
  const [render, setRender] = useState<RollRenderReport | null>(null);
  const [expand, setExpand] = useState<RollExpandReport | null>(null);
  const [appendText, setAppendText] = useState('');
  const [kind, setKind] = useState('text');
  const [summary, setSummary] = useState('');
  const [decisionKey, setDecisionKey] = useState('');
  const [decisionText, setDecisionText] = useState('');
  const [decisionSupersedes, setDecisionSupersedes] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [renderError, setRenderError] = useState<string | null>(null);
  const [confirmRebase, setConfirmRebase] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);

  // A stream that exists but cannot be shown must say why.
  const renderStream = useCallback(async (projectId: string, key: string) => {
    try {
      const rend = await api.rollRender(projectId, key);
      setRenderError(null);
      return rend;
    } catch (err) {
      setRenderError(userError(err, t));
      return null;
    }
  }, []);

  // Only the newest request may fill the panel; an older one can answer last.
  const seqRef = useRef(0);
  const refresh = useCallback(
    async (rawName: string) => {
      if (!project) return;
      const key = normStream(rawName);
      const seq = ++seqRef.current;
      try {
        const [list, rend] = await Promise.all([
          api.rollList(project.id),
          renderStream(project.id, key),
        ]);
        if (seq !== seqRef.current) return;
        setStreams(list);
        const found = list.find((s) => s.stream === key) ?? null;
        setStatus(found);
        setRender(found ? rend : null);
        setExpand(null);
      } catch (err) {
        if (seq !== seqRef.current) return;
        setStreams([]);
        setStatus(null);
        setRender(null);
        setError(`${t('p3.loadError')} ${normalizeError(err)}`);
      }
    },
    [project, renderStream, t],
  );

  useEffect(() => {
    if (!project) {
      setEnabled(null);
      setStreams([]);
      setStatus(null);
      setRender(null);
      setExpand(null);
      return;
    }
    let cancelled = false;
    seqRef.current++;
    setEnabled(null);
    setError(null);
    setNotice(null);
    setExpand(null);
    setConfirmRebase(false);
    setConfirmReset(false);
    // A draft written for one project must not be saved into another.
    setAppendText('');
    setSummary('');
    setDecisionKey('');
    setDecisionText('');
    setDecisionSupersedes('');
    (async () => {
      try {
        const settings = await api.settingsList();
        if (cancelled) return;
        const rollOn = settings.find((s) => s.key === 'rolling.enabled')?.value !== false;
        setEnabled(rollOn);
        if (!rollOn) {
          setStreams([]);
          setStatus(null);
          setRender(null);
          return;
        }
        const list = await api.rollList(project.id);
        if (cancelled) return;
        setStreams(list);
        const wanted = list.some((s) => s.stream === stream) ? stream : (list[0]?.stream ?? 'default');
        if (wanted !== stream) setStream(wanted);
        if (list.some((s) => s.stream === wanted)) {
          const rend = await renderStream(project.id, wanted);
          if (cancelled) return;
          setStatus(list.find((s) => s.stream === wanted) ?? null);
          setRender(rend);
        } else {
          setStatus(null);
          setRender(null);
        }
      } catch (err) {
        if (!cancelled) setError(`${t('p3.loadError')} ${normalizeError(err)}`);
      }
    })();
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [project?.id]);

  const selectStream = async (name: string) => {
    const key = normStream(name);
    setStream(key);
    setNotice(null);
    setConfirmRebase(false);
    setConfirmReset(false);
    setExpand(null);
    await refresh(key);
  };

  const run = async (
    action: string,
    label: string,
    fn: (key: string) => Promise<string | null>,
    after?: (key: string) => Promise<void>,
  ) => {
    if (!project) return;
    const key = normStream(stream);
    if (key !== stream) setStream(key);
    setBusy(action);
    setError(null);
    try {
      const message = await fn(key);
      if (message) {
        setNotice(message);
        toast('success', message);
      }
      if (after) {
        await after(key);
      } else {
        await refresh(key);
      }
    } catch (err) {
      const msg = t('p3.roll.actionFailed', { action: label, message: normalizeError(err) });
      setError(msg);
      toast('error', msg);
    } finally {
      setBusy(null);
    }
  };

  const handleExpand = async () => {
    if (!project) return;
    const key = normStream(stream);
    setBusy('expand');
    setError(null);
    try {
      setExpand(await api.rollExpand(project.id, key));
    } catch (err) {
      const msg = t('p3.roll.actionFailed', {
        action: t('p3.roll.expandBtn'),
        message: normalizeError(err),
      });
      setError(msg);
      toast('error', msg);
    } finally {
      setBusy(null);
    }
  };

  if (!project) {
    return <div className="glass panel-card p3-loading">{t('p3.roll.needProject')}</div>;
  }

  if (enabled === null) {
    return (
      <div className="glass panel-card p3-loading">
        <Spinner size={18} /> <span>{t('common.loading')}</span>
      </div>
    );
  }

  if (!enabled) {
    return (
      <section className="glass panel-card settings-card">
        <div className="settings-card-head">
          <span className="settings-icon" style={{ color: '#f59e0b', background: '#f59e0b1a', borderColor: '#f59e0b3a' }} aria-hidden="true">
            <Archive size={17} />
          </span>
          <div>
            <h2 className="section-title section-title-sm">{t('p3.roll.disabledTitle')}</h2>
            <p className="p3-setting-desc">{t('p3.roll.disabledDesc')}</p>
          </div>
        </div>
      </section>
    );
  }

  const hasStream = status !== null;
  const activeKey = normStream(stream);

  return (
    <div className="p3-panel">
      <section className="glass panel-card settings-card">
        <div className="p3-toolbar">
          <div className="settings-card-head">
            <span className="settings-icon" style={{ color: '#22d3ee', background: '#22d3ee1a', borderColor: '#22d3ee3a' }} aria-hidden="true">
              <Archive size={17} />
            </span>
            <div>
              <h2 className="section-title section-title-sm">{t('p3.roll.title')}</h2>
              <p className="section-subtitle">{t('p3.roll.subtitle')}</p>
            </div>
          </div>
          <div className="p3-actions">
            <input
              className="input mono-input p3-roll-stream-input"
              value={stream}
              onChange={(e) => setStream(e.target.value)}
              aria-label={t('p3.roll.streamName')}
              placeholder="default"
            />
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              disabled={busy !== null}
              onClick={() => {
                const key = normStream(stream);
                setStream(key);
                void refresh(key);
              }}
            >
              <RefreshCw size={13} aria-hidden="true" />
              {t('p3.roll.reload')}
            </button>
          </div>
        </div>
        {streams.length > 0 && (
          <div className="p3-roll-streams" role="group" aria-label={t('p3.roll.streams')}>
            {streams.map((s) => (
              <button
                key={s.stream}
                type="button"
                className={`p3-roll-chip ${s.stream === activeKey ? 'is-active' : ''}`}
                onClick={() => void selectStream(s.stream)}
              >
                {s.stream}
                <span>{s.blocks}b · {s.tailChunks}t</span>
              </button>
            ))}
          </div>
        )}
        {status && (
          <div className="p3-stat-row">
            <span className="p3-stat-chip"><b>{status.blocks}</b> {t('p3.roll.blocks')}</span>
            <span className="p3-stat-chip"><b>{status.tailChunks}</b> {t('p3.roll.tailChunks')}</span>
            <span className="p3-stat-chip"><b>~{formatNumber(status.tailTokens, lang)}</b> {t('p3.roll.tailTokens')}</span>
            <span className="p3-stat-chip"><b>{status.archivedChunks}</b> {t('p3.roll.archivedChunks')} · ~{formatNumber(status.archivedTokens, lang)}</span>
            <span className="p3-stat-chip"><b>~{formatNumber(status.compactedSourceTokens, lang)} → ~{formatNumber(status.compactedTokens, lang)}</b> {t('p3.roll.compacted')}</span>
            <span className="p3-stat-chip"><b>~{formatNumber(status.savedTokens, lang)}</b> {t('p3.roll.saved')}</span>
            {(status.activeDecisions > 0 || status.supersededDecisions > 0) && (
              <span className="p3-stat-chip">
                <b>{status.activeDecisions}</b> {t('p3.roll.activeDecisions')} · {status.supersededDecisions} {t('p3.roll.supersededDecisions')}
              </span>
            )}
            <span className="p3-stat-chip"><b>{status.prefixHash ? status.prefixHash.slice(0, 12) : '—'}</b> {t('p3.roll.prefixHash')}</span>
          </div>
        )}
        {status?.rebaseSuggested && (
          <p className="p3-dep-note">{t('p3.roll.rebaseHint')}</p>
        )}
        <p className="p3-setting-desc">{t('p3.roll.how')}</p>
        <p className="p3-dep-note">{t('p3.roll.cacheCaveat')}</p>
        {notice && <p className="p3-report">{notice}</p>}
      </section>

      {error && <InlineError message={error} />}

      <div className="p3-roll-grid">
        <section className="glass panel-card p3-roll-card">
          <h3 className="p3-subhead"><Plus size={14} aria-hidden="true" /> {t('p3.roll.appendTitle')}</h3>
          <label className="field">
            <span className="field-label">{t('p3.roll.kind')}</span>
            <select className="input select" value={kind} onChange={(e) => setKind(e.target.value)}>
              <option value="text">text</option>
              <option value="tool">tool</option>
              <option value="code">code</option>
              <option value="note">note</option>
            </select>
          </label>
          <label className="field">
            <span className="field-label">{t('p3.roll.appendLabel')}</span>
            <textarea
              className="input textarea"
              rows={5}
              value={appendText}
              onChange={(e) => setAppendText(e.target.value)}
              placeholder={t('p3.roll.appendPlaceholder')}
            />
          </label>
          <button
            type="button"
            className="btn btn-primary btn-sm"
            disabled={busy !== null || !appendText.trim()}
            onClick={() =>
              void run('append', t('p3.roll.appendBtn'), async (key) => {
                const rep = await api.rollAppend(project.id, key, appendText, kind);
                setAppendText('');
                return t('p3.roll.appended', {
                  appended: rep.appended,
                  first: rep.firstSeq,
                  last: rep.lastSeq,
                  redacted: rep.redacted,
                });
              })
            }
          >
            {busy === 'append' ? <Spinner size={13} /> : <Plus size={13} aria-hidden="true" />}
            {t('p3.roll.appendBtn')}
          </button>

          <h3 className="p3-subhead p3-roll-gap"><FileText size={14} aria-hidden="true" /> {t('p3.roll.compactTitle')}</h3>
          <label className="field">
            <span className="field-label">{t('p3.roll.summaryLabel')}</span>
            <textarea
              className="input textarea"
              rows={4}
              value={summary}
              onChange={(e) => setSummary(e.target.value)}
              placeholder={t('p3.roll.summaryPlaceholder')}
            />
            <span className="field-hint">{t('p3.roll.summaryHint')}</span>
          </label>
          <div className="p3-actions">
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={busy !== null || !hasStream || !summary.trim()}
              onClick={() =>
                void run('compact', t('p3.roll.compactSummaryBtn'), async (key) => {
                  const rep = await api.rollCompact(project.id, key, summary.trim());
                  setSummary('');
                  return t('p3.roll.compactedNotice', {
                    chunks: rep.chunksCompacted,
                    seq: rep.blockSeq,
                    source: rep.sourceTokens,
                    used: rep.summaryTokens,
                    saved: rep.savedTokens,
                  });
                })
              }
            >
              {busy === 'compact' ? <Spinner size={13} /> : <Archive size={13} aria-hidden="true" />}
              {t('p3.roll.compactSummaryBtn')}
            </button>
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              disabled={busy !== null || !hasStream || !status || status.tailChunks === 0}
              onClick={() =>
                void run('extractive', t('p3.roll.compactExtractiveBtn'), async (key) => {
                  const rep = await api.rollCompact(project.id, key);
                  return t('p3.roll.compactedNotice', {
                    chunks: rep.chunksCompacted,
                    seq: rep.blockSeq,
                    source: rep.sourceTokens,
                    used: rep.summaryTokens,
                    saved: rep.savedTokens,
                  });
                })
              }
            >
              {busy === 'extractive' ? <Spinner size={13} /> : <Archive size={13} aria-hidden="true" />}
              {t('p3.roll.compactExtractiveBtn')}
            </button>
          </div>

          <h3 className="p3-subhead p3-roll-gap"><FileText size={14} aria-hidden="true" /> {t('p3.roll.decisionTitle')}</h3>
          <p className="p3-setting-desc">{t('p3.roll.decisionDesc')}</p>
          <div className="p3-roll-decision-row">
            <label className="field">
              <span className="field-label">{t('p3.roll.decisionKey')}</span>
              <input
                className="input mono-input"
                value={decisionKey}
                onChange={(e) => setDecisionKey(e.target.value)}
                placeholder={t('p3.roll.decisionKeyPlaceholder')}
                spellCheck={false}
              />
            </label>
            <label className="field">
              <span className="field-label">{t('p3.roll.decisionSupersedes')}</span>
              <input
                className="input mono-input"
                value={decisionSupersedes}
                onChange={(e) => setDecisionSupersedes(e.target.value)}
                placeholder={t('p3.roll.decisionSupersedesPlaceholder')}
                spellCheck={false}
              />
            </label>
          </div>
          <label className="field">
            <span className="field-label">{t('p3.roll.decisionText')}</span>
            <textarea
              className="input textarea"
              rows={2}
              value={decisionText}
              onChange={(e) => setDecisionText(e.target.value)}
              placeholder={t('p3.roll.decisionTextPlaceholder')}
            />
          </label>
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={busy !== null || !hasStream || !decisionText.trim()}
            onClick={() =>
              void run('decide', t('p3.roll.decisionBtn'), async (key) => {
                const d = await api.rollDecide(project.id, key, {
                  key: decisionKey.trim() || undefined,
                  text: decisionText.trim(),
                  supersedes: decisionSupersedes
                    .split(',')
                    .map((s) => s.trim())
                    .filter(Boolean),
                });
                setDecisionKey('');
                setDecisionText('');
                setDecisionSupersedes('');
                return t('p3.roll.decisionRecorded', { id: d.id, text: d.text });
              })
            }
          >
            {busy === 'decide' ? <Spinner size={13} /> : <Plus size={13} aria-hidden="true" />}
            {t('p3.roll.decisionBtn')}
          </button>

          <h3 className="p3-subhead p3-roll-gap"><RotateCcw size={14} aria-hidden="true" /> {t('p3.roll.rebaseTitle')}</h3>
          <p className="p3-setting-desc">{t('p3.roll.rebaseDesc')}</p>
          {confirmRebase ? (
            <div className="p3-confirm" role="group" aria-live="polite">
              <span>{t('p3.roll.rebaseConfirm')}</span>
              <div className="p3-actions">
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={busy !== null}
                  onClick={() => {
                    setConfirmRebase(false);
                    void run('rebase', t('p3.roll.rebaseBtn'), async (key) => {
                      const rep = await api.rollRebase(project.id, key, summary.trim() || undefined);
                      setSummary('');
                      return t('p3.roll.rebasedNotice', {
                        merged: rep.blocksMerged,
                        seq: rep.blockSeq,
                        used: rep.summaryTokens,
                      });
                    });
                  }}
                >
                  {t('p3.confirm')}
                </button>
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => setConfirmRebase(false)}>
                  {t('common.cancel')}
                </button>
              </div>
            </div>
          ) : (
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              disabled={busy !== null || !hasStream || (status?.blocks ?? 0) < 2}
              onClick={() => setConfirmRebase(true)}
            >
              <RotateCcw size={13} aria-hidden="true" />
              {t('p3.roll.rebaseBtn')}
            </button>
          )}

          {confirmReset ? (
            <div className="p3-confirm" role="group" aria-live="polite">
              <span>{t('p3.roll.resetConfirm', { stream: activeKey })}</span>
              <div className="p3-actions">
                <button
                  type="button"
                  className="btn btn-danger btn-sm"
                  disabled={busy !== null}
                  onClick={() => {
                    setConfirmReset(false);
                    void run(
                      'reset',
                      t('p3.roll.resetBtn'),
                      async (key) => {
                        const rep = await api.rollReset(project.id, key);
                        return t('p3.roll.resetDone', {
                          blocks: rep.removedBlocks,
                          chunks: rep.removedChunks,
                        });
                      },
                      async () => {
                        setSummary('');
                        setAppendText('');
                        setDecisionKey('');
                        setDecisionText('');
                        setDecisionSupersedes('');
                        try {
                          const list = await api.rollList(project.id);
                          setStreams(list);
                          const next = list[0]?.stream ?? 'default';
                          setStream(next);
                          await refresh(next);
                        } catch (err) {
                          const msg = `${t('p3.loadError')} ${normalizeError(err)}`;
                          setError(msg);
                        }
                      },
                    );
                  }}
                >
                  {t('p3.confirm')}
                </button>
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => setConfirmReset(false)}>
                  {t('common.cancel')}
                </button>
              </div>
            </div>
          ) : (
            <button
              type="button"
              className="btn-text-danger p3-roll-reset"
              disabled={busy !== null || !hasStream}
              onClick={() => setConfirmReset(true)}
            >
              <Trash2 size={13} aria-hidden="true" />
              {t('p3.roll.resetBtn')}
            </button>
          )}
        </section>

        <section className="glass panel-card p3-roll-card p3-roll-preview">
          <div className="p3-body-head">
            <div>
              <h3 className="section-title section-title-sm">{t('p3.roll.previewTitle')}</h3>
              <p className="p3-setting-desc">
                {render
                  ? t('p3.roll.previewMeta', {
                      tokens: render.tokens,
                      prefix: render.prefixTokens,
                      tail: render.tailTokens,
                    })
                  : t('p3.roll.emptyPreview')}
              </p>
            </div>
            {status && status.blocks > 0 && (
              <button
                type="button"
                className="btn btn-ghost btn-sm"
                disabled={busy !== null}
                onClick={() => void handleExpand()}
              >
                {busy === 'expand' ? <Spinner size={13} /> : <FileText size={13} aria-hidden="true" />}
                {t('p3.roll.expandBtn')}
              </button>
            )}
          </div>
          {render && !render.hashVerified && (
            <p className="p3-dep-note">{t('p3.roll.hashWarning')}</p>
          )}
          {render ? (
            <pre className="p3-code p3-roll-code" tabIndex={0} aria-label={t('p3.roll.previewTitle')}>
              {render.text}
            </pre>
          ) : status && renderError ? (
            <InlineError message={renderError} onRetry={() => void refresh(status.stream)} />
          ) : (
            <p className="p3-muted">{t('p3.roll.emptyPreviewDetail')}</p>
          )}
          {expand && (
            <div className="p3-roll-gap">
              <p className="p3-setting-desc">
                {t('p3.roll.expandedMeta', {
                  block: expand.blockSeq,
                  tokens: expand.tokens,
                  chunks: expand.chunks.length,
                })}
              </p>
              {expand.chunks.length > 0 ? (
                <pre className="p3-code p3-roll-code" tabIndex={0}>
                  {expand.chunks
                    .map((c) => `- [seq ${c.seq} · ${c.kind} · ~${c.tokens} tok]\n${c.text}`)
                    .join('\n\n')}
                </pre>
              ) : (
                <p className="p3-muted">{expand.note}</p>
              )}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
