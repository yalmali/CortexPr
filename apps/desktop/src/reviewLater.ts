// Captures the user set aside. Kept on this device only: it changes what is
// shown, not what an agent may recall.

const PREFIX = 'cortex.later.';
const LATER_MS = 24 * 60 * 60 * 1000;
/** Sent on `window` when the number of waiting captures may have changed. */
export const REVIEW_CHANGED = 'cortex:review-changed';

type Until = Record<string, number>;

function read(projectId: string): Until {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(`${PREFIX}${projectId}`) ?? '{}');
    if (!raw || typeof raw !== 'object') return {};
    const now = Date.now();
    return Object.fromEntries(
      Object.entries(raw).filter(([, until]) => typeof until === 'number' && until > now),
    );
  } catch {
    return {};
  }
}

function write(projectId: string, until: Until): void {
  try {
    localStorage.setItem(`${PREFIX}${projectId}`, JSON.stringify(until));
  } catch {
    /* storage unavailable: the capture simply stays in the list */
  }
}

export function laterIds(projectId: string): Set<string> {
  return new Set(Object.keys(read(projectId)));
}

export function setLater(projectId: string, id: string): void {
  write(projectId, { ...read(projectId), [id]: Date.now() + LATER_MS });
}

export function bringBack(projectId: string): void {
  write(projectId, {});
}

export function announceReviewChange(): void {
  window.dispatchEvent(new Event(REVIEW_CHANGED));
}
