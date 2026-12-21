import { useCallback, useEffect, useState } from 'react';
import { Check, Clock, X } from 'lucide-react';
import { api } from '../../api';
import { useI18n } from '../../i18n';
import { useToast } from '../../toast';
import type { ReviewItem } from '../../types';
import { cx, formatRelative, normalizeError } from '../../utils';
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
  const [items, setItems] = useState<ReviewItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [reason, setReason] = useState('');
  const [evidenceKind, setEvidenceKind] = useState<string>('test');
  const [evidenceRef, setEvidenceRef] = useState('');
  const [busy, setBusy] = useState(false);
  const [tick, setTick] = useState(0);

  const load = useCallback(async () => {
    setError(null);
    try {
      const list = await api.reviewQueue(projectId, 'pending', undefined, 50);
      setItems(list);
      setSelectedId((cur) => (cur && list.some((i) => i.node.id === cur) ? cur : null));
    } catch (err) {
      setError(normalizeError(err));
      setItems([]);
    }
  }, [projectId]);

  useEffect(() => {
    setItems(null);
    setSelectedId(null);
    void load();
  }, [load, refreshKey, tick]);

  const selected = items?.find((i) => i.node.id === selectedId) ?? null;

  const select = (id: string) => {
    setSelectedId(id);
    setReason('');
    setEvidenceKind('test');
    setEvidenceRef('');
  };

  const decide = async (approve: boolean) => {
    if (!selected) return;
    const cleanReason = reason.trim();
    if (!cleanReason) {
      toast('error', t('truth.review.reasonRequired'));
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
      toast('success', t(approve ? 'truth.review.approved' : 'truth.review.rejected'));
      setSelectedId(null);
      setReason('');
      setEvidenceRef('');
      setTick((n) => n + 1);
      onChanged();
    } catch (err) {
      toast('error', normalizeError(err));
    } finally {
      setBusy(false);
    }
  };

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

      {error && <InlineError message={`${t('truth.review.loadError')} ${error}`} onRetry={() => setTick((n) => n + 1)} />}

      {!items && !error && (
        <div className="p3-loading">
          <Spinner size={16} /> <span>{t('common.loading')}</span>
        </div>
      )}

      {items && items.length === 0 && <p className="truth-meta-note">{t('truth.review.empty')}</p>}

      {items && items.length > 0 && (
        <>
          <div className="truth-review-list">
            {items.map((item) => (
              <button
                key={item.node.id}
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
                    className="select"
                    value={evidenceKind}
                    onChange={(e) => setEvidenceKind(e.target.value)}
                  >
                    {EVIDENCE_KINDS.map((kind) => (
                      <option key={kind} value={kind}>
                        {kind}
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
