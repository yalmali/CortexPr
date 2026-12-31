import { useEffect, useState } from 'react';
import { api } from '../api';
import { useI18n, type TKey } from '../i18n';
import { formatRelative, normalizeError } from '../utils';
import { InlineError } from './ui';

const FETCH_LIMIT = 50;
const SHOWN = 12;

type Kind = 'memory' | 'check' | 'checkpoint';

interface Event {
  key: string;
  kind: Kind;
  at: number;
  label: TKey;
  title: string;
  bad?: boolean;
}

const FILTERS: Array<{ id: Kind | 'all'; label: TKey }> = [
  { id: 'all', label: 'activity.all' },
  { id: 'memory', label: 'activity.memories' },
  { id: 'check', label: 'activity.checks' },
  { id: 'checkpoint', label: 'activity.checkpoints' },
];

async function loadEvents(projectId: string): Promise<Event[]> {
  const [reviews, checks, checkpoints] = await Promise.all([
    api.reviewQueue(projectId, 'all', undefined, FETCH_LIMIT),
    api.verifications(projectId, FETCH_LIMIT),
    api.checkpoints(projectId, FETCH_LIMIT),
  ]);
  const events: Event[] = [];
  for (const item of reviews) {
    const base = { kind: 'memory' as const, title: item.node.title };
    events.push({ ...base, key: `c:${item.node.id}`, at: item.capturedAt, label: 'activity.captured' });
    if (item.reviewedAt) {
      events.push({
        ...base,
        key: `r:${item.node.id}`,
        at: item.reviewedAt,
        label: item.state === 'approved' ? 'activity.approved' : 'activity.rejected',
      });
    }
  }
  for (const check of checks) {
    const passed = check.result === 'pass';
    events.push({
      key: `v:${check.id}`,
      kind: 'check',
      at: check.createdAt,
      label: passed ? 'activity.checkPassed' : 'activity.checkFailed',
      title: check.name,
      bad: !passed,
    });
  }
  for (const checkpoint of checkpoints) {
    events.push({
      key: `k:${checkpoint.id}`,
      kind: 'checkpoint',
      at: checkpoint.createdAt,
      label: 'activity.checkpoint',
      title: checkpoint.label,
    });
  }
  return events.sort((a, b) => b.at - a.at);
}

/** What happened in this project, newest first, from records that exist anyway. */
export function ActivityList({ projectId, refreshKey }: { projectId: string; refreshKey: number }) {
  const { t, lang } = useI18n();
  const [events, setEvents] = useState<Event[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<Kind | 'all'>('all');
  const [retry, setRetry] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setError(null);
    loadEvents(projectId)
      .then((list) => {
        if (!cancelled) setEvents(list);
      })
      .catch((err) => {
        if (!cancelled) setError(normalizeError(err));
      });
    return () => {
      cancelled = true;
    };
  }, [projectId, refreshKey, retry]);

  if (error) {
    return <InlineError message={`${t('activity.title')}: ${error}`} onRetry={() => setRetry((n) => n + 1)} />;
  }
  // Nothing has happened yet: the start steps above say what to do.
  if (!events || events.length === 0) return null;
  const shown = events.filter((event) => filter === 'all' || event.kind === filter).slice(0, SHOWN);
  return (
    <section className="glass panel-card activity" aria-labelledby="activity-title">
      <div className="section-head">
        <div>
          <h2 className="section-title" id="activity-title">
            {t('activity.title')}
          </h2>
          <p className="section-subtitle">{t('activity.subtitle')}</p>
        </div>
        <div className="activity-filters" role="group" aria-label={t('activity.filter')}>
          {FILTERS.map((item) => (
            <button
              key={item.id}
              type="button"
              className={filter === item.id ? 'btn btn-sm btn-primary' : 'btn btn-sm btn-ghost'}
              aria-pressed={filter === item.id}
              onClick={() => setFilter(item.id)}
            >
              {t(item.label)}
            </button>
          ))}
        </div>
      </div>
      {shown.length === 0 ? (
        <p className="truth-meta-note">{t('activity.none')}</p>
      ) : (
        <ul>
          {shown.map((event) => (
            <li key={event.key}>
              <span className={event.bad ? 'activity-label is-bad' : 'activity-label'}>{t(event.label)}</span>
              <span className="activity-title">{event.title}</span>
              <span className="activity-time">{formatRelative(event.at, lang)}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
