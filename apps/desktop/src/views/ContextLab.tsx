import { useCallback, useEffect, useRef, useState } from 'react';
import {
  CheckCircle2,
  Clock,
  FileCode2,
  Layers,
  ListFilter,
  ShieldAlert,
  Sparkles,
  Zap,
} from 'lucide-react';
import { api } from '../api';
import {
  CopyButton,
  EmptyState,
  InlineError,
  PageHeader,
  Skeleton,
  Spinner,
} from '../components/ui';
import { useI18n, sectionNameKey } from '../i18n';
import { useToast } from '../toast';
import { SECTION_COLOR, SECTION_ORDER } from '../theme';
import type { ContextHistoryItem, ContextPack, Project } from '../types';
import {
  cx,
  formatDateTime,
  formatNumber,
  formatPercent,
  formatRelative,
  formatTime,
  hexToRgba,
  parseFiles,
  percent,
  shortId,
  truncate,
  userError,
} from '../utils';

const PRESETS = [400, 800, 1200, 2000, 4000];
const MIN_BUDGET = 200;
const MAX_BUDGET = 4000;
const DEFAULT_BUDGET = 1200;

export function ContextLabView({
  project,
  refreshKey,
}: {
  project: Project;
  refreshKey: number;
}) {
  const { t, lang } = useI18n();
  const { toast } = useToast();

  const [task, setTask] = useState('');
  const [budget, setBudget] = useState(DEFAULT_BUDGET);
  const [focus, setFocus] = useState('');
  const [pack, setPack] = useState<ContextPack | null>(null);
  const [building, setBuilding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);

  const [history, setHistory] = useState<ContextHistoryItem[]>([]);
  const [historyLoading, setHistoryLoading] = useState(true);
  const [historyError, setHistoryError] = useState<string | null>(null);

  const cacheRef = useRef<Map<string, ContextPack>>(new Map());
  const seqRef = useRef(0);
  const histSeqRef = useRef(0);
  const prevProjectRef = useRef(project.id);

  const loadHistory = useCallback(async () => {
    const seq = ++histSeqRef.current;
    setHistoryLoading(true);
    setHistoryError(null);
    try {
      const res = await api.contextHistory(project.id, 8);
      if (seq !== histSeqRef.current) return;
      setHistory(res);
      setHistoryLoading(false);
    } catch (err) {
      if (seq !== histSeqRef.current) return;
      setHistoryError(userError(err, t));
      setHistoryLoading(false);
    }
  }, [project.id]);

  useEffect(() => {
    if (prevProjectRef.current !== project.id) {
      prevProjectRef.current = project.id;
      cacheRef.current = new Map();
      seqRef.current++;
      setTask('');
      setBudget(DEFAULT_BUDGET);
      setFocus('');
      setPack(null);
      setError(null);
      setFormError(null);
      setBuilding(false);
    }
    void loadHistory();
  }, [project.id, loadHistory]);

  // Reload history when the app bumps refreshKey (other views may have created packs).
  const firstRefresh = useRef(true);
  useEffect(() => {
    if (firstRefresh.current) {
      firstRefresh.current = false;
      return;
    }
    void loadHistory();
  }, [refreshKey, loadHistory]);

  const handleBuild = async () => {
    if (building) return;
    if (!task.trim()) {
      setFormError(t('context.taskRequired'));
      return;
    }
    setFormError(null);
    setError(null);
    setBuilding(true);
    const seq = ++seqRef.current;
    try {
      const result = await api.contextPreview(project.id, task.trim(), budget, parseFiles(focus));
      if (seq !== seqRef.current) return;
      cacheRef.current.set(result.id, result);
      setPack(result);
      setBuilding(false);
      // A preview is not stored: nothing else on screen changes.
    } catch (err) {
      if (seq !== seqRef.current) return;
      setError(userError(err, t));
      setBuilding(false);
    }
  };

  const handleHistoryClick = (item: ContextHistoryItem) => {
    setTask(item.task);
    setBudget(Math.min(MAX_BUDGET, Math.max(MIN_BUDGET, item.budgetTokens)));
    setError(null);
    setFormError(null);
    const cached = cacheRef.current.get(item.id);
    if (cached) {
      setPack(cached);
    } else {
      setPack(null);
      toast('info', t('context.recentLoaded'));
    }
  };

  const budgetPct = percent(budget - MIN_BUDGET, MAX_BUDGET - MIN_BUDGET);
  const savedPct =
    pack && pack.naiveTokensEst > 0
      ? Math.max(0, Math.round(((pack.naiveTokensEst - pack.tokensEst) / pack.naiveTokensEst) * 100))
      : 0;

  const sections = pack
    ? [...pack.sections].sort(
        (a, b) => SECTION_ORDER.indexOf(a.name) - SECTION_ORDER.indexOf(b.name),
      )
    : [];
  const sectionTotal = sections.reduce((sum, s) => sum + s.tokensEst, 0) || 1;

  const exampleTasks = [t('context.example1'), t('context.example2'), t('context.example3')];

  return (
    <div className="view view-context">
      <PageHeader title={t('context.title')} subtitle={t('context.subtitle')} />

      <div className="context-grid">
        <div className="context-left">
          <section className="glass panel-card context-form-card">
            <div className="field">
              <label className="field-label" htmlFor="ctx-task">
                {t('context.task')}
              </label>
              <textarea
                id="ctx-task"
                className="input textarea"
                rows={4}
                maxLength={1000}
                placeholder={t('context.taskPlaceholder')}
                value={task}
                onChange={(e) => {
                  setTask(e.target.value);
                  if (formError) setFormError(null);
                }}
              />
            </div>

            <div className="field">
              <div className="field-label-row">
                <label className="field-label" htmlFor="ctx-budget">
                  {t('context.budget')}
                </label>
                <output className="field-output" htmlFor="ctx-budget">
                  {t('context.budgetEstimate', { tokens: formatNumber(budget, lang) })}
                </output>
              </div>
              <input
                id="ctx-budget"
                className="range"
                type="range"
                min={MIN_BUDGET}
                max={MAX_BUDGET}
                step={100}
                value={budget}
                onChange={(e) => setBudget(Number(e.target.value))}
                style={{ ['--fill' as string]: `${budgetPct}%` }}
              />
              <div className="preset-row" role="group" aria-label={t('context.budget')}>
                {PRESETS.map((p) => (
                  <button
                    key={p}
                    type="button"
                    className={cx('chip-btn', budget === p && 'is-active')}
                    onClick={() => setBudget(p)}
                    aria-pressed={budget === p}
                  >
                    {p}
                  </button>
                ))}
              </div>
            </div>

            <div className="field">
              <label className="field-label" htmlFor="ctx-files">
                {t('context.focus')}
              </label>
              <input
                id="ctx-files"
                className="input mono-input"
                type="text"
                placeholder={t('context.focusPlaceholder')}
                value={focus}
                onChange={(e) => setFocus(e.target.value)}
                autoComplete="off"
                spellCheck={false}
              />
              <span className="field-hint">{t('context.focusHint')}</span>
            </div>

            {formError && (
              <div className="inline-error" role="alert">
                {formError}
              </div>
            )}

            <button
              type="button"
              className="btn btn-primary btn-block btn-lg"
              onClick={() => void handleBuild()}
              disabled={building}
            >
              {building ? <Spinner size={16} /> : <Zap size={16} aria-hidden="true" />}
              {building ? t('context.building') : t('context.build')}
            </button>
          </section>

          <section className="glass panel-card context-how">
            <h2 className="section-title section-title-sm">{t('context.howTitle')}</h2>
            <ul className="how-list">
              <li><Sparkles size={14} aria-hidden="true" /><span>{t('context.how1')}</span></li>
              <li><ShieldAlert size={14} aria-hidden="true" /><span>{t('context.how2')}</span></li>
              <li><FileCode2 size={14} aria-hidden="true" /><span>{t('context.how3')}</span></li>
              <li><CheckCircle2 size={14} aria-hidden="true" /><span>{t('context.how4')}</span></li>
              <li><ListFilter size={14} aria-hidden="true" /><span>{t('context.how5')}</span></li>
            </ul>
          </section>

          <section className="glass panel-card context-history">
            <div className="section-head">
              <h2 className="section-title section-title-sm">{t('context.recentTitle')}</h2>
              {history.length > 0 && <span className="count-pill">{history.length}</span>}
            </div>
            {historyLoading && history.length === 0 && (
              <div className="history-skeleton" aria-hidden="true">
                {[0, 1, 2].map((i) => (
                  <div className="history-skel-row" key={i}>
                    <Skeleton width="82%" height={12} />
                    <Skeleton width="48%" height={10} />
                  </div>
                ))}
              </div>
            )}
            {historyError && !historyLoading && (
              <InlineError message={historyError} onRetry={() => void loadHistory()} />
            )}
            {!historyLoading && !historyError && history.length === 0 && (
              <p className="muted-note">{t('context.recentEmpty')}</p>
            )}
            {history.length > 0 && (
              <ul className="history-list">
                {history.map((item) => (
                  <li key={item.id}>
                    <button
                      type="button"
                      className={cx('history-item', pack?.id === item.id && 'is-active')}
                      onClick={() => handleHistoryClick(item)}
                      title={item.task}
                    >
                      <span className="history-task">{truncate(item.task, 96)}</span>
                      <span className="history-meta">
                        <span>{formatNumber(item.tokensEst, lang)} {t('common.tokens')}</span>
                        <span className="dot-sep" aria-hidden="true">•</span>
                        <span>{t('context.itemCount', { count: item.itemsCount })}</span>
                        <span className="dot-sep" aria-hidden="true">•</span>
                        <span title={formatDateTime(item.createdAt, lang)}>
                          {formatRelative(item.createdAt, lang)}
                        </span>
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </div>

        <section className="glass panel-card context-result">
          <p className="sr-only" role="status">
            {pack && !building
              ? `${t('context.result')}: ${formatNumber(pack.tokensEst, lang)} ${t('common.tokens')}, ${t('context.itemCount', { count: pack.itemsCount })}`
              : ''}
          </p>
          <div className="result-head">
            <div className="result-head-left">
              <h2 className="section-title">{t('context.result')}</h2>
              {pack && !building && (
                <span className="result-meta">
                  {t('context.builtAt', {
                    time: formatDateTime(pack.createdAt, lang),
                    id: shortId(pack.id),
                  })}
                </span>
              )}
            </div>
            {pack && !building && (
              <CopyButton
                text={pack.text}
                label={t('context.copy')}
                successMessage={t('context.copied')}
                className="btn btn-ghost btn-sm"
              />
            )}
          </div>

          {building && (
            <div className="result-building" role="status" aria-busy="true">
              <div className="result-building-head">
                <Spinner size={18} />
                <span>{t('context.building')}</span>
              </div>
              <div className="skeleton-rows">
                <div className="result-skel-grid">
                  {[0, 1, 2, 3, 4].map((i) => (
                    <Skeleton key={i} height={62} radius={12} />
                  ))}
                </div>
                <Skeleton height={10} radius={99} />
                <Skeleton height={260} radius={14} />
              </div>
            </div>
          )}

          {!building && error && (
            <div className="result-error">
              <InlineError message={error} onRetry={() => void handleBuild()} />
            </div>
          )}

          {!building && !error && !pack && (
            <div className="result-empty">
              <EmptyState
                icon={<Layers size={26} aria-hidden="true" />}
                title={t('context.emptyTitle')}
                desc={t('context.emptyDesc')}
              >
                <div className="example-list">
                  <span className="example-label">{t('context.exampleLabel')}</span>
                  {exampleTasks.map((ex) => (
                    <button
                      key={ex}
                      type="button"
                      className="example-chip"
                      onClick={() => {
                        setTask(ex);
                        setFormError(null);
                      }}
                    >
                      {ex}
                    </button>
                  ))}
                </div>
              </EmptyState>
            </div>
          )}

          {!building && !error && pack && (
            <div className="result-body">
              <div className="result-stats">
                <div className="result-stat">
                  <span className="result-stat-label">{t('context.stat.tokens')}</span>
                  <span className="result-stat-value">{formatNumber(pack.tokensEst, lang)}</span>
                  <span className="result-stat-sub">
                    {t('context.stat.ofBudget', { budget: formatNumber(pack.budgetTokens, lang) })}
                  </span>
                </div>
                <div className="result-stat">
                  <span className="result-stat-label">{t('context.stat.items')}</span>
                  <span className="result-stat-value">{pack.itemsCount}</span>
                </div>
                <div className="result-stat">
                  <span className="result-stat-label">{t('context.stat.omitted')}</span>
                  <span className="result-stat-value">{pack.omittedCount}</span>
                </div>
                <div className="result-stat">
                  <span className="result-stat-label">{t('context.stat.naive')}</span>
                  <span className="result-stat-value">{formatNumber(pack.naiveTokensEst, lang)}</span>
                </div>
                <div className={cx('result-stat result-stat-highlight', savedPct > 0 && 'is-good')}>
                  <span className="result-stat-label">{t('context.stat.saved')}</span>
                  <span className="result-stat-value">{formatPercent(-savedPct / 100, lang)}</span>
                  <span className="result-stat-sub">{t('context.savedPct', { pct: savedPct })}</span>
                </div>
              </div>

              <div className="composition">
                <div className="composition-head">
                  <span className="field-label">{t('context.composition')}</span>
                  {sections.length > 0 && (
                    <span className="composition-total">{sectionTotal} tok</span>
                  )}
                </div>
                {sections.length === 0 ? (
                  <p className="muted-note">{t('context.noSections')}</p>
                ) : (
                  <>
                    <div className="composition-bar" aria-hidden="true">
                      {sections.map((s) => (
                        <span
                          key={s.name}
                          className="composition-seg"
                          style={{
                            width: `${percent(s.tokensEst, sectionTotal)}%`,
                            background: SECTION_COLOR[s.name] ?? '#8b94b0',
                            boxShadow: `0 0 12px ${hexToRgba(SECTION_COLOR[s.name] ?? '#8b94b0', 0.45)}`,
                          }}
                        />
                      ))}
                    </div>
                    <ul className="composition-legend">
                      {sections.map((s) => (
                        <li key={s.name}>
                          <span
                            className="composition-dot"
                            style={{ background: SECTION_COLOR[s.name] ?? '#8b94b0' }}
                            aria-hidden="true"
                          />
                          <span className="composition-name">{t(sectionNameKey(s.name))}</span>
                          <span className="composition-val">
                            {s.tokensEst} tok · {s.items.length} items
                          </span>
                        </li>
                      ))}
                    </ul>
                  </>
                )}
              </div>

              {sections.some((section) => section.items.some((item) => item.selectionReasons?.length)) && (
                <details>
                  <summary>{t('context.whySelected')}</summary>
                  <ul>
                    {sections.flatMap((section) => section.items).map((item) => item.selectionReasons?.length ? (
                      <li key={item.nodeId}>
                        <strong>{item.title}</strong>
                        {' — '}
                        {item.selectionReasons.map((reason) => t(`context.reason.${reason}`)).join(' · ')}
                        {' · '}
                        {t('context.reason.budget', { tokens: item.tokensEst })}
                        {item.provenance?.grade === 'resolved' && ` · ${t('context.reason.reference')}`}
                        {item.stale && ` · ${t('context.reason.stale')}`}
                      </li>
                    ) : null)}
                  </ul>
                </details>
              )}
              <pre className="pack-text" tabIndex={0} aria-label={t('context.result')}>
                {pack.text}
              </pre>

              <div className="result-foot">
                <Clock size={13} aria-hidden="true" />
                <span>{formatTime(pack.createdAt, lang)}</span>
                <span className="dot-sep" aria-hidden="true">•</span>
                <code>{pack.id}</code>
              </div>
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
