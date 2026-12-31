import { useEffect, useState } from 'react';
import { api } from './api';

/**
 * True once it is known that OpenCode does not use Cortex yet. The connection
 * belongs to the computer, not to a project, so an empty project says nothing
 * about it. Unknown or failed counts as connected: the Connect page is still
 * in the menu, while a wrong offer looks like a lost connection.
 */
export function useOpenCodeMissing(projectId: string | undefined, ask = true): boolean {
  const [missing, setMissing] = useState(false);
  useEffect(() => {
    if (!ask) return;
    let current = true;
    api
      .integrations(projectId)
      .then((infos) => {
        if (current) setMissing(infos.some((i) => i.target === 'opencode' && !i.configured));
      })
      .catch(() => {
        if (current) setMissing(false);
      });
    return () => {
      current = false;
    };
  }, [projectId, ask]);
  return missing;
}
