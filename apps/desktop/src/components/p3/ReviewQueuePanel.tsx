import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Check, Clock, X } from 'lucide-react';
import { api } from '../../api';
import { useI18n } from '../../i18n';
import { useToast } from '../../toast';
import type { ReviewItem } from '../../types';
import { announceReviewChange, bringBack, laterIds, setLater } from '../../reviewLater';
import { cx, formatRelative, normalizeError, userError } from '../../utils';
import { InlineError, KindPill, Spinner, StatusBadge } from '../ui';

const EVIDENCE_KINDS = ['test', 'commit', 'file', 'user'] as const;

export function ReviewQueuePanel({
  projectId,
  refreshKey,
  onChanged,
}: {
  projectId: string;
  refreshKey: number;
  onChanged: () => void;
}) {
  const { t, lang } = useI18n();
  const { toast } = useToast();
  const [queue, setQueue] = useState<ReviewItem[] | null>(null);
  const [later, setLaterIds] = useState(() => laterIds(projectId));
  const [error, setError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [reason, setReason] = useState('');
  const [evidenceKind, setEvidenceKind] = useState<string>('');
  const [evidenceRef, setEvidenceRef] = useState('');
  const [busy, setBusy] = useState(false);
  const [tick, setTick] = useState(0);
  const itemRefs = useRef(new Map<string, HTMLButtonElement>());
  const evidenceKindRef = useRef<HTMLSelectElement>(null);

  const load = useCallback(async () => {
    setError(null);
    try {
      const list = await api.reviewQueue(projectId, 'pending', undefined, 50);
      setLaterIds(laterIds(projectId));
      setQueue(list);
      setSelectedId((cur) => (cur && list.some((i) => i.node.id === cur) ? cur : null));
    } catch (err) {
      setError(normalizeError(err));
      setQueue([]);
    }
  }, [projectId]);

  // Another project starts empty; a refresh keeps the list and the selection.
  useEffect(() => {
    setQueue(null);
    setSelectedId(null);
  }, [projectId]);

  useEffect(() => {
    void load();
  }, [load, refreshKey, tick]);

  const items = useMemo(() => queue?.filter((i) => !later.has(i.node.id)) ?? null, [queue, later]);
  const aside = (queue?.length ?? 0) - (items?.length ?? 0);
  const selected = items?.find((i) => i.node.id === selectedId) ?? null;

  const select = useCallback((id: string) => {
    setSelectedId(id);
    setReason('');
    setEvidenceKind('');
    setEvidenceRef('');
  }, []);

  const reload = useCallback(() => {
    setTick((n) => n + 1);
    onChanged();
    announceReviewChange();
  }, [onChanged]);

  const undo = useCallback(
    async (id: string) => {
      try {
        await api.reviewReopen(projectId, id);
        toast('info', t('truth.review.reopened'));
      } catch (err) {
        toast('error', userError(err, t));
      }
      reload();
    },
    [projectId, reload, t, toast],
  );

  const putAside = useCallback(() => {
    if (!selected) return;
    setLater(projectId, selected.node.id);
    setLaterIds(laterIds(projectId));
    setSelectedId(null);
    announceReviewChange();
  }, [projectId, selected]);

  const decide = useCallback(
    async (approve: boolean) => {
      if (!selected) return;
      const cleanReason = reason.trim();
      if (!cleanReason) {
        toast('error', t('truth.review.reasonRequired'));
        return;
      }
      if (approve && !evidenceKind) {
        toast('error', t('truth.review.kindRequired'));
        return;
      }
      if (approve && !evidenceRef.trim()) {
        toast('error', t('truth.review.refRequired'));
        return;
      }
      setBusy(true);
      try {
        if (approve) {
          await api.reviewApprove(projectId, selected.node.id, cleanReason, evidenceKind, evidenceRef.trim());
        } else {
          await api.reviewReject(projectId, selected.node.id, cleanReason);
        }
        const decided = selected.node.id;
        toast('success', t(approve ? 'truth.review.approved' : 'truth.review.rejected'), {
          label: t('truth.review.undo'),
          run: () => void undo(decided),
        });
        setSelectedId(null);
        setReason('');
        setEvidenceRef('');
        reload();
      } catch (err) {
        toast('error', userError(err, t));
      } finally {
        setBusy(false);
      }
    },
    [selected, reason, evidenceKind, evidenceRef, projectId, t, toast, reload, undo],
  );

  const moveSelection = useCallback(
    (delta: number) => {
      if (!items || items.length === 0) return;
      const current = items.findIndex((item) => item.node.id === selectedId);
      const nextIndex =
        current < 0
          ? delta > 0
            ? 0
            : items.length - 1
          : (current + delta + items.length) % items.length;
      const next = items[nextIndex];
      select(next.node.id);
      itemRefs.current.get(next.node.id)?.focus();
    },
    [items, selectedId, select],
  );

  // Layout effect: a key pressed right after a reload must see the new list.
  useLayoutEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest('input, textarea, select, [contenteditable="true"]')) return;
      if (document.querySelector('[role="dialog"]')) return;
      const key = event.key.toLowerCase();
      if (key === 'j' || key === 'k') {
        event.preventDefault();
        moveSelection(key === 'j' ? 1 : -1);
        return;
      }
      if (busy || !selected) return;
      if (key === 'a') {
        event.preventDefault();
        void decide(true);
      } else if (key === 'r') {
        event.preventDefault();
        void decide(false);
      } else if (key === 'l') {
        event.preventDefault();
        putAside();
      } else if (key === 'e') {
        event.preventDefault();
        evidenceKindRef.current?.focus();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [busy, selected, moveSelection, decide, putAside]);

  return (
    <section className="glass panel-card truth-review" aria-label={t('truth.review.title')}>
      <div className="settings-card-head">
        <span
          className="settings-icon"
          style={{ color: '#f59e0b', background: '#f59e0b1a', borderColor: '#f59e0b3a' }}
          aria-hidden="true"
        >
          <Clock size={17} />
        </span>
        <div>
          <h2 className="section-title section-title-sm">{t('truth.review.title')}</h2>
          <p className="section-subtitle">{t('truth.review.subtitle')}</p>
        </div>
      </div>

      {items && items.length > 0 && <p className="truth-review-keys">{t('truth.review.keys')}</p>}

      {error && <InlineError message={`${t('truth.review.loadError')} ${error}`} onRetry={() => setTick((n) => n + 1)} />}

      {!items && !error && (
        <div className="p3-loading">
          <Spinner size={16} /> <span>{t('common.loading')}</span>
        </div>
      )}

      {items && items.length === 0 && aside === 0 && <p className="truth-meta-note">{t('truth.review.empty')}</p>}

      {aside > 0 && (
        <p className="truth-meta-note">
          {t('truth.review.aside', { count: aside })}{' '}
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            onClick={() => {
              bringBack(projectId);
              setLaterIds(new Set());
              announceReviewChange();
            }}
          >
            {t('truth.review.bringBack')}
          </button>
        </p>
      )}

      {items && items.length > 0 && (
        <>
          <div className="truth-review-list">
            {items.map((item) => (
              <button
                key={item.node.id}
                ref={(el) => {
                  if (el) itemRefs.current.set(item.node.id, el);
                  else itemRefs.current.delete(item.node.id);
                }}
                type="button"
                className={cx('truth-review-item', selectedId === item.node.id && 'is-active')}
                onClick={() => select(item.node.id)}
                aria-pressed={selectedId === item.node.id}
              >
                <span className="truth-review-main">
                  <KindPill kind={item.node.kind} />
                  <StatusBadge status={item.node.status} />
                  <strong>{item.node.title}</strong>
                </span>
                <span className="truth-review-meta">
                  <Clock size={12} aria-hidden="true" />
                  {t('truth.review.captured', { time: formatRelative(item.capturedAt, lang) })}
                </span>
              </button>
            ))}
          </div>

          {selected ? (
            <div className="truth-review-form">
              <p className="truth-review-content">{selected.node.content}</p>
              <label className="field">
                <span className="field-label">{t('truth.review.reason')}</span>
                <input
                  className="input"
                  value={reason}
                  onChange={(e) => setReason(e.target.value)}
                  placeholder={t('truth.review.reason')}
                />
              </label>
              <div className="p3-form-row">
                <label className="field">
                  <span className="field-label">{t('truth.review.evidence')}</span>
                  <select
                    ref={evidenceKindRef}
                    className="input select"
                    value={evidenceKind}
                    onChange={(e) => setEvidenceKind(e.target.value)}
                  >
                    <option value="" disabled>
                      {t('truth.review.kindChoose')}
                    </option>
                    {EVIDENCE_KINDS.map((kind) => (
                      <option key={kind} value={kind}>
                        {t(`truth.review.kind.${kind}`)}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="field">
                  <span className="field-label">{t('truth.review.ref')}</span>
                  <input
                    className="input"
                    value={evidenceRef}
                    onChange={(e) => setEvidenceRef(e.target.value)}
                    placeholder={t('truth.review.ref')}
                  />
                </label>
              </div>
              <div className="p3-actions">
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={busy}
                  onClick={() => void decide(true)}
                >
                  <Check size={13} aria-hidden="true" />
                  {t('truth.review.approve')}
                </button>
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  disabled={busy}
                  onClick={() => void decide(false)}
                >
                  <X size={13} aria-hidden="true" />
                  {t('truth.review.reject')}
                </button>
                <button type="button" className="btn btn-ghost btn-sm" disabled={busy} onClick={putAside}>
                  <Clock size={13} aria-hidden="true" />
                  {t('truth.review.later')}
                </button>
              </div>
            </div>
          ) : (
            <p className="truth-meta-note">{t('truth.review.hint')}</p>
          )}
        </>
      )}
    </section>
  );
}
