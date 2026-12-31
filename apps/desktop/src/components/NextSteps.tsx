import { useEffect, useState } from 'react';
import { ArrowRight, Check } from 'lucide-react';
import { api } from '../api';
import { useI18n } from '../i18n';
import { laterIds } from '../reviewLater';
import type { CheckpointInfo, NodeLite, Verification, ViewId } from '../types';
import { formatNumber, normalizeError } from '../utils';
import { InlineError } from './ui';

const REVIEW_LIMIT = 100;
const SINCE_LIMIT = 100;
const MAX_TITLES = 3;
// `recent` holds at most this many memories.
const RECENT_LIMIT = 8;
const SEEN_PREFIX = 'cortex.seen.';

function readSeenAt(projectId: string): number {
  try {
    const raw = Number(localStorage.getItem(`${SEEN_PREFIX}${projectId}`));
    if (Number.isFinite(raw) && raw > 0) return raw;
    // The first visit is the baseline: nothing is "new" yet.
    localStorage.setItem(`${SEEN_PREFIX}${projectId}`, String(Date.now()));
  } catch {
    /* storage unavailable */
  }
  return Date.now();
}

interface Found {
  failedCheck: string | null;
  pending: number;
  /** The page of reviews was full, so older ones may wait too. */
  morePending: boolean;
  checks: Verification[];
  checkpoints: CheckpointInfo[];
}

interface ChangeRow {
  key: string;
  label: string;
  titles: string[];
}

/** What waits for the user in this project. Draws nothing when nothing waits. */
export function NextSteps({
  projectId,
  recent,
  refreshKey,
  onNavigate,
  onOpenBrain,
}: {
  projectId: string;
  recent: NodeLite[];
  refreshKey: number;
  onNavigate: (view: ViewId) => void;
  onOpenBrain: (nodeId: string) => void;
}) {
  const { t, lang } = useI18n();
  const [found, setFound] = useState<Found | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  const [seenAt, setSeenAt] = useState(() => readSeenAt(projectId));

  useEffect(() => {
    setSeenAt(readSeenAt(projectId));
    setFound(null);
  }, [projectId]);

  useEffect(() => {
    let cancelled = false;
    setError(null);
    Promise.all([
      api.verifications(projectId, SINCE_LIMIT),
      api.reviewQueue(projectId, 'pending', undefined, REVIEW_LIMIT),
      api.checkpoints(projectId, SINCE_LIMIT),
    ])
      .then(([checks, reviews, checkpoints]) => {
        const last = checks[0];
        const later = laterIds(projectId);
        const failed = last && (last.result === 'fail' || last.result === 'error');
        if (!cancelled) {
          setFound({
            failedCheck: failed ? last.name : null,
            pending: reviews.filter((item) => !later.has(item.node.id)).length,
            morePending: reviews.length >= REVIEW_LIMIT,
            checks,
            checkpoints,
          });
        }
      })
      .catch((err) => {
        if (!cancelled) setError(normalizeError(err));
      });
    return () => {
      cancelled = true;
    };
  }, [projectId, refreshKey, retry]);

  const markSeen = () => {
    const now = Date.now();
    setSeenAt(now);
    try {
      localStorage.setItem(`${SEEN_PREFIX}${projectId}`, String(now));
    } catch {
      /* storage unavailable */
    }
  };

  const task = recent.find((node) => node.kind === 'task' && node.status === 'open');
  const steps: Array<{ key: string; text: string; open: () => void }> = [];
  if (found?.failedCheck) {
    steps.push({
      key: 'check',
      text: t('next.failedCheck', { name: found.failedCheck }),
      open: () => onNavigate('checkpoints'),
    });
  }
  if (found && (found.pending > 0 || found.morePending)) {
    steps.push({
      key: 'review',
      text: t('next.reviews', { count: `${found.pending}${found.morePending ? '+' : ''}` }),
      open: () => onNavigate('truth'),
    });
  }
  if (task) {
    steps.push({ key: 'task', text: t('next.task', { title: task.title }), open: () => onOpenBrain(task.id) });
  }

  // A full page may hide older ones, so its size is only a lower bound.
  const countOf = (n: number, limit: number) => `${formatNumber(n, lang)}${n >= limit ? '+' : ''}`;
  const changes: ChangeRow[] = [];
  if (found) {
    const newMemories = recent.filter((node) => node.updatedAt > seenAt);
    const newFailed = found.checks
      .filter((check) => (check.result === 'fail' || check.result === 'error') && check.createdAt > seenAt)
      .sort((a, b) => b.createdAt - a.createdAt);
    const newCheckpoints = found.checkpoints
      .filter((checkpoint) => checkpoint.createdAt > seenAt)
      .sort((a, b) => b.createdAt - a.createdAt);
    if (newMemories.length > 0) {
      changes.push({
        key: 'memories',
        label: t('next.newMemories', { count: countOf(newMemories.length, RECENT_LIMIT) }),
        titles: newMemories.slice(0, MAX_TITLES).map((node) => node.title),
      });
    }
    if (newFailed.length > 0) {
      changes.push({
        key: 'checks',
        label: t('next.newFailedChecks', { count: countOf(newFailed.length, SINCE_LIMIT) }),
        titles: newFailed.slice(0, MAX_TITLES).map((check) => check.name),
      });
    }
    if (newCheckpoints.length > 0) {
      changes.push({
        key: 'checkpoints',
        label: t('next.newCheckpoints', { count: countOf(newCheckpoints.length, SINCE_LIMIT) }),
        titles: newCheckpoints.slice(0, MAX_TITLES).map((checkpoint) => checkpoint.label),
      });
    }
  }

  if (error) return <InlineError message={`${t('next.title')}: ${error}`} onRetry={() => setRetry((n) => n + 1)} />;
  if (steps.length === 0 && changes.length === 0) return null;
  return (
    <section className="glass panel-card next-steps" aria-labelledby="next-steps-title">
      <div className="section-head section-head-tight">
        <h2 className="section-title" id="next-steps-title">
          {t('next.title')}
        </h2>
        {changes.length > 0 && (
  <button
            type="button"
            className="btn btn-ghost btn-sm"
            onClick={markSeen}
            title={t('next.seenHint')}
          >
            <Check size={13} aria-hidden="true" />
            {t('next.seen')}
          </button>
        )}
      </div>
      {steps.length > 0 && (
        <ul>
          {steps.map((step) => (
            <li key={step.key}>
              <button type="button" className="next-step" onClick={step.open}>
                <span>{step.text}</span>
                <ArrowRight size={15} aria-hidden="true" />
              </button>
            </li>
          ))}
        </ul>
      )}
      {changes.length > 0 && (
        <div className="next-changes">
          <p className="next-changes-title">{t('next.sinceSeen')}</p>
          <ul>
            {changes.map((change) => (
              <li key={change.key} className="next-change">
                <span className="next-change-head">{change.label}</span>
                <span className="next-change-titles">{change.titles.join(' · ')}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  );
}
