import { useCallback, useEffect, useState } from 'react';
import {
  Code2,
  FileCode2,
  Play,
  RefreshCw,
  Search,
  X,
} from 'lucide-react';
import { api } from '../../api';
import { useI18n, type Translate } from '../../i18n';
import { useToast } from '../../toast';
import type { CodeBlock, CodeHit, CodeIndexStats, Project } from '../../types';
import { formatNumber, normalizeError, userError } from '../../utils';
import { CopyButton, InlineError, Spinner } from '../ui';

const KINDS = ['', 'function', 'method', 'struct', 'class', 'interface', 'enum', 'type', 'module', 'trait', 'constant', 'macro'];

function qualified(hit: CodeHit): string {
  return hit.symbol.parent ? `${hit.symbol.parent}.${hit.symbol.name}` : hit.symbol.name;
}

/** The core gives the reason in English; an unknown one is shown as it is. */
function skipReason(reason: string, t: Translate): string {
  const limit = /^larger than (\d+) KB/.exec(reason)?.[1];
  if (limit) return t('p3.code.skip.large', { limit });
  if (reason === 'empty') return t('p3.code.skip.empty');
  if (reason === 'not UTF-8 text') return t('p3.code.skip.text');
  if (reason === 'cannot be read') return t('p3.code.skip.read');
  if (reason === "path contains '..'" || reason.startsWith('control character')) return t('p3.code.skip.name');
  if (reason === 'inside the Cortex data directory') return t('p3.code.skip.data');
  return reason;
}

export function CodePanel({ project }: { project: Project | null }) {
  const { t, lang } = useI18n();
  const { toast } = useToast();
  const [stats, setStats] = useState<CodeIndexStats | null>(null);
  const [query, setQuery] = useState('');
  const [kind, setKind] = useState('');
  const [path, setPath] = useState('');
  const [hits, setHits] = useState<CodeHit[] | null>(null);
  const [block, setBlock] = useState<CodeBlock | null>(null);
  const [textPanel, setTextPanel] = useState<{ title: string; text: string } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [report, setReport] = useState<string | null>(null);
  const [skipped, setSkipped] = useState<{ total: number; files: { path: string; reason: string }[] } | null>(null);

  const loadStats = useCallback(async () => {
    if (!project) return;
    setError(null);
    try {
      setStats(await api.codeStats(project.id));
    } catch (err) {
      setError(normalizeError(err));
    }
  }, [project]);

  useEffect(() => {
    setStats(null);
    setHits(null);
    setBlock(null);
    setTextPanel(null);
    setReport(null);
    setSkipped(null);
    void loadStats();
  }, [loadStats]);

  const runIndex = async () => {
    if (!project) return;
    setBusy('index');
    try {
      const rep = await api.codeIndex(project.id);
      const msg = t('p3.code.indexDone', {
        indexed: rep.indexedFiles,
        unchanged: rep.unchangedFiles,
        removed: rep.removedFiles,
        symbols: rep.symbols,
        edges: rep.edges,
        ms: rep.durationMs,
      });
      setSkipped(rep.skippedFiles > 0 ? { total: rep.skippedFiles, files: rep.skipped ?? [] } : null);
      setReport(rep.truncated ? `${msg} ${t('p3.code.truncated')}` : msg);
      toast('success', msg);
      await loadStats();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const runSearch = async (e?: React.FormEvent) => {
    e?.preventDefault();
    if (!project || !query.trim()) return;
    setBusy('search');
    setError(null);
    setBlock(null);
    setTextPanel(null);
    try {
      const res = await api.codeSearch(
        project.id,
        query.trim(),
        kind || undefined,
        path.trim() || undefined,
        24,
      );
      setHits(res);
      await loadStats();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const readSymbol = async (hit: CodeHit) => {
    if (!project) return;
    setBusy(hit.symbol.id);
    try {
      setTextPanel(null);
      setBlock(await api.codeRead(project.id, { id: hit.symbol.id }));
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const showRefs = async (hit: CodeHit) => {
    if (!project) return;
    setBusy(`refs:${hit.symbol.id}`);
    try {
      setBlock(null);
      const text = await api.codeRefs(project.id, hit.symbol.id, 40);
      setTextPanel({ title: `${t('p3.code.refsTitle')}: ${qualified(hit)}`, text });
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const showOutline = async () => {
    if (!project) return;
    setBusy('outline');
    try {
      setBlock(null);
      const text = await api.codeOutline(project.id, path.trim() || undefined, 80);
      setTextPanel({ title: t('p3.code.outlineTitle'), text });
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  if (!project) {
    return (
      <div className="glass panel-card p3-loading">
        {t('p3.code.needProject')}
      </div>
    );
  }

  return (
    <div className="p3-panel">
      <section className="glass panel-card settings-card">
        <div className="p3-toolbar">
          <div className="p3-stat-row">
            <span className="p3-stat-chip"><b>{formatNumber(stats?.files ?? 0, lang)}</b> {t('p3.code.statFiles')}</span>
            <span className="p3-stat-chip"><b>{formatNumber(stats?.symbols ?? 0, lang)}</b> {t('p3.code.statSymbols')}</span>
            <span className="p3-stat-chip"><b>{formatNumber(stats?.edges ?? 0, lang)}</b> {t('p3.code.statEdges')}</span>
            <span className="p3-stat-chip"><b>{formatNumber(stats?.lines ?? 0, lang)}</b> {t('p3.code.statLines')}</span>
            <span className="p3-stat-chip"><b>~{formatNumber(stats?.tokens ?? 0, lang)}</b> {t('p3.code.statTokens')}</span>
            <span className="p3-stat-chip"><b>{stats?.languages.length ? stats.languages.join(', ') : '—'}</b></span>
          </div>
          <button type="button" className="btn btn-ghost btn-sm" disabled={busy !== null} onClick={() => void runIndex()}>
            {busy === 'index' ? <Spinner size={13} /> : <RefreshCw size={13} aria-hidden="true" />}
            {t('p3.code.indexNow')}
          </button>
        </div>
        <p className="p3-setting-desc">{t('p3.code.desc')}</p>
        {report && <p className="p3-report">{report}</p>}
        {skipped && (
          <details className="p3-report p3-skipped">
            <summary>{t('p3.code.skipped', { count: skipped.total })}</summary>
            <ul>
              {skipped.files.map((f) => (
                <li key={f.path}>
                  <code>{f.path}</code> {skipReason(f.reason, t)}
                </li>
              ))}
            </ul>
          </details>
        )}
      </section>

      {error &&
        (error.includes('disabled in settings') ? (
          <div className="glass panel-card p3-loading">{t('p3.code.disabled')}</div>
        ) : (
          <InlineError message={`${t('p3.loadError')} ${error}`} onRetry={() => void loadStats()} />
        ))}

      <section className="glass panel-card p3-search-card">
        <form className="p3-code-form" onSubmit={(e) => void runSearch(e)}>
          <div className="p3-searchbox p3-grow">
            <Search size={15} aria-hidden="true" />
            <input
              className="input"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t('p3.code.searchPlaceholder')}
              aria-label={t('p3.code.searchPlaceholder')}
            />
          </div>
          <select className="input select p3-kind-select" value={kind} onChange={(e) => setKind(e.target.value)} aria-label={t('p3.code.kind')}>
            {KINDS.map((k) => (
              <option key={k || 'any'} value={k}>{k || t('p3.code.anyKind')}</option>
            ))}
          </select>
          <input
            className="input mono-input p3-path-input"
            value={path}
            onChange={(e) => setPath(e.target.value)}
            placeholder={t('p3.code.pathPlaceholder')}
            aria-label={t('p3.code.pathPlaceholder')}
          />
          <button type="submit" className="btn btn-primary btn-sm" disabled={busy !== null || !query.trim()}>
            {busy === 'search' ? <Spinner size={13} /> : <Play size={13} aria-hidden="true" />}
            {t('p3.code.searchBtn')}
          </button>
          <button type="button" className="btn btn-ghost btn-sm" disabled={busy !== null} onClick={() => void showOutline()}>
            <FileCode2 size={13} aria-hidden="true" />
            {t('p3.code.outlineBtn')}
          </button>
        </form>
      </section>

      {(block || textPanel) && (
        <section className="glass panel-card p3-code-panel">
          <div className="p3-body-head">
            <div>
              {block ? (
                <>
                  <h3 className="section-title section-title-sm">
                    {block.kind} {block.name || block.filePath}
                  </h3>
                  <p className="p3-setting-desc">
                    {block.filePath}:{block.startLine}-{block.endLine} · {block.lang} · sha {block.fileSha.slice(0, 8)}
                  </p>
                </>
              ) : (
                <h3 className="section-title section-title-sm">{textPanel?.title}</h3>
              )}
            </div>
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              onClick={() => {
                setBlock(null);
                setTextPanel(null);
              }}
            >
              <X size={14} aria-hidden="true" />
              {t('common.close')}
            </button>
          </div>
          <pre className="p3-code" tabIndex={0}>{block ? block.body : textPanel?.text}</pre>
        </section>
      )}

      {hits && (
        <section className="glass panel-card p3-results-card">
          <h3 className="p3-subhead"><Code2 size={14} aria-hidden="true" /> {t('p3.code.results', { count: hits.length })}</h3>
          {hits.length === 0 ? (
            <p className="p3-muted">{t('p3.code.noResults')}</p>
          ) : (
            <div className="p3-code-results">
              {hits.map((hit) => (
                <article key={hit.symbol.id} className="p3-code-row">
                  <div className="p3-code-row-main">
                    <div className="p3-skill-title">
                      <span className="p3-badge p3-badge-cyan">{hit.symbol.kind}</span>
                      <h4>{qualified(hit)}</h4>
                      <code className="p3-id">{hit.symbol.id}</code>
                    </div>
                    <p className="p3-code-loc">
                      {hit.symbol.filePath}:{hit.symbol.startLine}-{hit.symbol.endLine} · sha {hit.fileSha.slice(0, 8)} · ~{formatNumber(hit.fileTokens, lang)} tok
                    </p>
                    <code className="p3-signature">{hit.symbol.signature}</code>
                    {hit.why && <p className="p3-code-loc">{t('p3.code.why', { comment: hit.why })}</p>}
                  </div>
                  <div className="p3-actions">
                    <CopyButton text={hit.symbol.id} iconOnly title={t('p3.code.copyId')} />
                    <button type="button" className="btn btn-primary btn-sm" disabled={busy !== null} onClick={() => void readSymbol(hit)}>
                      {t('p3.code.read')}
                    </button>
                    <button type="button" className="btn btn-ghost btn-sm" disabled={busy !== null} onClick={() => void showRefs(hit)}>
                      {t('p3.code.refs')}
                    </button>
                  </div>
                </article>
              ))}
            </div>
          )}
        </section>
      )}

      {!hits && (
        <p className="p3-muted p3-hint">{t('p3.code.hint')}</p>
      )}
    </div>
  );
}
