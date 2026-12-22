import { useEffect, useMemo, useState } from 'react';
import {
  ArrowDownLeft,
  ArrowUpRight,
  Brain,
  Code2,
  FileCode2,
  X,
} from 'lucide-react';
import { api } from '../api';
import { useI18n, kindNameKey, statusNameKey, type TKey } from '../i18n';
import { langColor, REGION_COLOR } from '../theme';
import type { CodeGraphData, CodeGraphFile, GraphNode } from '../types';
import { cx, formatNumber, normalizeError } from '../utils';
import { InlineError, Spinner } from './ui';

interface NeighborRow {
  file: CodeGraphFile;
  calls: number;
  imports: number;
}

function edgeCountLabel(calls: number, imports: number, t: (k: TKey, vars?: Record<string, string | number>) => string): string {
  const parts: string[] = [];
  if (calls > 0) parts.push(t('code.edgeCalls', { count: calls }));
  if (imports > 0) parts.push(t('code.edgeImports', { count: imports }));
  return parts.join(' · ');
}

export function CodeInspector({
  projectId,
  file,
  code,
  memoryNodes,
  onClose,
  onSelectFile,
  onSelectMemory,
  onOpenCode,
}: {
  projectId: string;
  file: CodeGraphFile;
  code: CodeGraphData;
  memoryNodes: GraphNode[];
  onClose: () => void;
  onSelectFile: (id: string) => void;
  onSelectMemory: (id: string) => void;
  onOpenCode: () => void;
}) {
  const { t, lang } = useI18n();
  const [outline, setOutline] = useState<string | null>(null);
  const [outlineLoading, setOutlineLoading] = useState(true);
  const [outlineError, setOutlineError] = useState<string | null>(null);
  const [outlineTick, setOutlineTick] = useState(0);
  const [expandedNeighbors, setExpandedNeighbors] = useState<{ out: boolean; in: boolean }>({
    out: false,
    in: false,
  });

  useEffect(() => {
    const onDocKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest('input, textarea, select, [role="dialog"], [role="menu"]')) return;
      onClose();
    };
    window.addEventListener('keydown', onDocKey);
    return () => window.removeEventListener('keydown', onDocKey);
  }, [onClose]);

  useEffect(() => {
    let cancelled = false;
    setOutline(null);
    setOutlineError(null);
    setOutlineLoading(true);
    api
      .codeOutline(projectId, file.path, 200)
      .then((text) => {
        if (cancelled) return;
        setOutline(text);
        setOutlineLoading(false);
      })
      .catch((err) => {
        if (cancelled) return;
        setOutlineError(normalizeError(err));
        setOutlineLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [projectId, file.path, outlineTick]);

  const byId = useMemo(() => new Map(code.files.map((f) => [f.id, f])), [code.files]);

  const { outgoing, incoming, outgoingTotal, incomingTotal } = useMemo(() => {
    const out = new Map<string, NeighborRow>();
    const inc = new Map<string, NeighborRow>();
    for (const edge of code.edges) {
      if (edge.source === file.id) {
        const target = byId.get(edge.target);
        if (!target) continue;
        const row = out.get(target.id) ?? { file: target, calls: 0, imports: 0 };
        row.calls += edge.calls;
        row.imports += edge.imports;
        out.set(target.id, row);
      } else if (edge.target === file.id) {
        const source = byId.get(edge.source);
        if (!source) continue;
        const row = inc.get(source.id) ?? { file: source, calls: 0, imports: 0 };
        row.calls += edge.calls;
        row.imports += edge.imports;
        inc.set(source.id, row);
      }
    }
    const sortRows = (m: Map<string, NeighborRow>) =>
      [...m.values()].sort(
        (a, b) =>
          b.calls + b.imports - (a.calls + a.imports) ||
          a.file.path.localeCompare(b.file.path),
      );
    const o = sortRows(out);
    const i = sortRows(inc);
    return { outgoing: o, incoming: i, outgoingTotal: o.length, incomingTotal: i.length };
  }, [byId, code.edges, file.id]);

  const linkedMemories = useMemo(
    () =>
      memoryNodes.filter((n) => {
        if (!n.filePath) return false;
        return n.filePath.replace(/^\.\//, '') === file.path.replace(/^\.\//, '');
      }),
    [memoryNodes, file.path],
  );

  const renderNeighbors = (
    key: 'out' | 'in',
    title: string,
    icon: React.ReactNode,
    rows: NeighborRow[],
    total: number,
  ) => {
    if (rows.length === 0) return null;
    const expanded = expandedNeighbors[key];
    const shown = expanded ? rows : rows.slice(0, 12);
    return (
      <section className="code-insp-section" key={key}>
        <h4 className="detail-section-title">
          {icon}
          {title}
          <span className="link-group-count">{total}</span>
        </h4>
        <ul className="code-insp-list">
          {shown.map((row) => (
            <li key={row.file.id}>
              <button
                type="button"
                className="code-insp-row"
                onClick={() => onSelectFile(row.file.id)}
              >
                <span
                  className="code-insp-dot"
                  style={{ background: langColor(row.file.lang) }}
                  aria-hidden="true"
                />
                <span className="code-insp-row-main">
                  <span className="code-insp-row-path">{row.file.path}</span>
                  <span className="code-insp-row-meta">
                    {edgeCountLabel(row.calls, row.imports, t)}
                  </span>
                </span>
              </button>
            </li>
          ))}
        </ul>
        {rows.length > 12 && (
          <button
            type="button"
            className="code-insp-more-btn"
            aria-expanded={expanded}
            onClick={() =>
              setExpandedNeighbors((prev) => ({ ...prev, [key]: !prev[key] }))
            }
          >
            {expanded
              ? t('code.showFewerNeighbors')
              : t('code.more', { count: rows.length - 12 })}
          </button>
        )}
      </section>
    );
  };

  const outlineLines = useMemo(() => {
    const text = outline?.trim() ?? '';
    if (!text) return [];
    const lines = text.split('\n');
    if (lines.length === 1 && /^no indexed symbols\b/i.test(lines[0])) return [];
    return lines;
  }, [outline]);

  return (
    <aside
      className="detail-panel glass brain-inspector code-inspector"
      aria-label={t('code.inspector')}
    >
      <header className="detail-head">
        <span className="detail-eyebrow">{t('code.inspector')}</span>
        <button type="button" className="icon-btn" onClick={onClose} aria-label={t('common.close')}>
          <X size={17} aria-hidden="true" />
        </button>
      </header>

      <div className="detail-scroll">
        <div className="detail-badges">
          <span className="code-insp-lang" style={{ color: langColor(file.lang), borderColor: `${langColor(file.lang)}55` }}>
            <FileCode2 size={12} aria-hidden="true" />
            {file.lang}
          </span>
          <span className="p3-stat-chip"><b>{formatNumber(file.lines, lang)}</b> {t('p3.code.statLines')}</span>
          <span className="p3-stat-chip"><b>{formatNumber(file.symbols, lang)}</b> {t('p3.code.statSymbols')}</span>
          <span className="p3-stat-chip"><b>{formatNumber(file.tokens, lang)}</b> {t('p3.code.statTokens')}</span>
        </div>

        <h2 className="detail-title code-insp-path">{file.path}</h2>
        <p className="detail-summary">
          {t('code.stats', {
            lines: formatNumber(file.lines, lang),
            symbols: formatNumber(file.symbols, lang),
            tokens: formatNumber(file.tokens, lang),
          })}
        </p>

        <div className="code-insp-actions">
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            onClick={onOpenCode}
          >
            <Code2 size={14} aria-hidden="true" />
            {t('code.openInCode')}
          </button>
        </div>

        <section className="code-insp-section">
          <h4 className="detail-section-title">
            <Code2 size={13} aria-hidden="true" />
            {t('code.outline')}
            <span className="link-group-count">{file.symbols}</span>
          </h4>
          {outlineLoading && (
            <div className="code-insp-loading" role="status">
              <Spinner size={14} />
              <span>{t('code.outlineLoading')}</span>
            </div>
          )}
          {outlineError && (
            <InlineError
              message={`${t('code.outlineError')} ${outlineError}`}
              onRetry={() => setOutlineTick((n) => n + 1)}
            />
          )}
          {!outlineLoading && !outlineError && outlineLines.length > 0 && (
            <ul className="code-insp-outline">
              {outlineLines.map((line, i) => (
                <li key={`${i}-${line}`} className="code-insp-outline-row">
                  {line}
                </li>
              ))}
            </ul>
          )}
          {!outlineLoading && !outlineError && outlineLines.length === 0 && (
            <p className="detail-no-links">{t('code.noSymbols')}</p>
          )}
        </section>

        {renderNeighbors(
          'out',
          t('code.outgoing'),
          <ArrowUpRight size={13} aria-hidden="true" />,
          outgoing,
          outgoingTotal,
        )}
        {renderNeighbors(
          'in',
          t('code.incoming'),
          <ArrowDownLeft size={13} aria-hidden="true" />,
          incoming,
          incomingTotal,
        )}
        {outgoingTotal === 0 && incomingTotal === 0 && (
          <p className="detail-no-links">{t('code.noDeps')}</p>
        )}

        <section className="code-insp-section">
          <h4 className="detail-section-title">
            <Brain size={13} aria-hidden="true" />
            {t('code.memories')}
            <span className="link-group-count">{linkedMemories.length}</span>
          </h4>
          {linkedMemories.length === 0 ? (
            <p className="detail-no-links">{t('code.noMemories')}</p>
          ) : (
            <ul className="code-insp-list">
              {linkedMemories.map((n) => (
                <li key={n.id}>
                  <button
                    type="button"
                    className={cx('code-insp-row')}
                    onClick={() => onSelectMemory(n.id)}
                  >
                    <span
                      className="code-insp-dot"
                      style={{ background: n.color ?? REGION_COLOR[n.region] ?? 'var(--accent)' }}
                      aria-hidden="true"
                    />
                    <span className="code-insp-row-main">
                      <span className="code-insp-row-path">{n.title}</span>
                      <span className="code-insp-row-meta">
                        {t(kindNameKey(n.kind))} · {t(statusNameKey(n.status))}
                      </span>
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>
      </div>
    </aside>
  );
}
