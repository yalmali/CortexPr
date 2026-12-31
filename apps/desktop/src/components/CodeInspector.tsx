import { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowDownLeft,
  ArrowUpRight,
  Brain,
  Code2,
  Crosshair,
  FileCode2,
  X,
} from 'lucide-react';
import { api } from '../api';
import { useI18n, kindNameKey, statusNameKey } from '../i18n';
import { linkCounts, linkNames } from '../linkReason';
import { langColor, REGION_COLOR } from '../theme';
import type { CodeGraphData, CodeGraphFile, GraphNode } from '../types';
import { cx, formatNumber, normalizeError, parseOutline } from '../utils';
import { InlineError, Spinner } from './ui';

interface NeighborRow {
  file: CodeGraphFile;
  calls: number;
  imports: number;
  names: string[];
  nameCount: number;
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
  onLocate,
  why,
}: {
  projectId: string;
  file: CodeGraphFile;
  code: CodeGraphData;
  memoryNodes: GraphNode[];
  onClose: () => void;
  onSelectFile: (id: string) => void;
  onSelectMemory: (id: string) => void;
  onOpenCode: () => void;
  /** Brain Map: frame this item in the 3D brain without changing layer. */
  onLocate?: () => void;
  /** Brain Map: "Why is this here?" provenance disclosure. */
  why?: React.ReactNode;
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

  // Like the memory inspector: opening moves the keyboard into the panel.
  const panelRef = useRef<HTMLElement>(null);
  useEffect(() => {
    panelRef.current?.focus({ preventScroll: true });
  }, []);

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
    const out: NeighborRow[] = [];
    const inc: NeighborRow[] = [];
    // One edge per pair of files and direction.
    for (const edge of code.edges) {
      if (edge.source !== file.id && edge.target !== file.id) continue;
      const own = edge.source === file.id;
      const other = byId.get(own ? edge.target : edge.source);
      if (other) (own ? out : inc).push({ ...edge, file: other });
    }
    const sortRows = (rows: NeighborRow[]) =>
      rows.sort(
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
                    {linkCounts(row.calls, row.imports, t, lang)}
                  </span>
                  {row.names.length > 0 && (
                    <span className="code-insp-row-why">
                      {linkNames(row.names, row.nameCount, t, lang)}
                    </span>
                  )}
                  {row.imports === 0 && (
                    <span className="code-insp-row-meta">{t('code.linkByName')}</span>
                  )}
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

  const { lines: outlineLines, omitted: outlineOmitted } = useMemo(
    () => parseOutline(outline ?? ''),
    [outline],
  );
  const lineText = t(file.lines === 1 ? 'code.lineCountOne' : 'code.lineCount', {
    count: formatNumber(file.lines, lang),
  });
  const symbolText = t(file.symbols === 1 ? 'code.symbolCountOne' : 'code.symbolCount', {
    count: formatNumber(file.symbols, lang),
  });
  const tokenText = t(file.tokens === 1 ? 'code.tokenCountOne' : 'code.tokenCount', {
    count: formatNumber(file.tokens, lang),
  });

  return (
    <aside
      ref={panelRef}
      tabIndex={-1}
      className="detail-panel glass brain-inspector code-inspector"
      aria-label={t('code.inspector')}
    >
      <header className="detail-head">
        <span className="detail-eyebrow">{t('code.inspector')}</span>
        <span className="detail-head-actions">
          {onLocate && (
            <button
              type="button"
              className="icon-btn"
              onClick={onLocate}
              aria-label={t('brain.locate')}
              title={t('brain.locate')}
            >
              <Crosshair size={16} aria-hidden="true" />
            </button>
          )}
          <button type="button" className="icon-btn" onClick={onClose} aria-label={t('common.close')}>
            <X size={17} aria-hidden="true" />
          </button>
        </span>
      </header>
      {why}

      <div className="detail-scroll">
        <div className="detail-badges">
          <span className="code-insp-lang" style={{ color: langColor(file.lang), borderColor: `${langColor(file.lang)}55` }}>
            <FileCode2 size={12} aria-hidden="true" />
            {file.lang}
          </span>
          <span className="p3-stat-chip">{lineText}</span>
          <span className="p3-stat-chip">{symbolText}</span>
          <span className="p3-stat-chip">{tokenText}</span>
        </div>

        <h2 className="detail-title code-insp-path">{file.path}</h2>
        <p className="detail-summary">
          {lineText} · {symbolText} · {tokenText}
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
          {!outlineLoading && !outlineError && outlineOmitted > 0 && (
            <p className="detail-no-links code-insp-omitted">
              {t(outlineOmitted === 1 ? 'code.outlineNotShownOne' : 'code.outlineNotShown', {
                count: formatNumber(outlineOmitted, lang),
              })}
            </p>
          )}
          {!outlineLoading && !outlineError && outlineLines.length === 0 && outlineOmitted === 0 && (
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
