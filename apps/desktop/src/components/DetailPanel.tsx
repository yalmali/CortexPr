import { useCallback, useEffect, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowDownLeft,
  ArrowUpRight,
  CheckCircle2,
  Crosshair,
  FileCode2,
  Globe,
  Link2,
  Sparkles,
  Tag,
  X,
} from 'lucide-react';
import { api } from '../api';
import { useI18n, kindNameKey, relationNameKey, statusNameKey } from '../i18n';
import { relationColor } from '../theme';
import type { LinkView, NodeDetail } from '../types';
import {
  cx,
  formatDateTime,
  formatPercent,
  formatRelative,
  hexToRgba,
  isEmptyMeta,
  normalizeError,
  prettyJson,
  shortId,
} from '../utils';
import {
  ConfidenceBar,
  CopyButton,
  ExternalLink,
  InlineError,
  KindPill,
  Skeleton,
  StatusBadge,
} from './ui';

export function DetailPanel({
  projectId,
  nodeId,
  refreshKey = 0,
  onClose,
  onSelectNode,
  onLocate,
  why,
  className,
}: {
  projectId: string;
  nodeId: string | null;
  refreshKey?: number;
  onClose: () => void;
  onSelectNode: (id: string) => void;
  /** Brain Map: frame this item in the 3D brain without changing layer. */
  onLocate?: () => void;
  /** Brain Map: "Why is this here?" provenance disclosure. */
  why?: React.ReactNode;
  className?: string;
}) {
  const { t, lang } = useI18n();
  const [detail, setDetail] = useState<NodeDetail | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const seqRef = useRef(0);
  const panelRef = useRef<HTMLElement>(null);

  useEffect(() => {
    if (!nodeId) {
      setDetail(null);
      setError(null);
      setLoading(false);
      return;
    }
    const seq = ++seqRef.current;
    setLoading(true);
    setError(null);
    setDetail((prev) => (prev && prev.node.id === nodeId ? prev : null));
    api
      .nodeDetail(projectId, nodeId)
      .then((res) => {
        if (seq !== seqRef.current) return;
        setDetail(res);
        setLoading(false);
      })
      .catch((err) => {
        if (seq !== seqRef.current) return;
        setError(normalizeError(err));
        setLoading(false);
      });
  }, [projectId, nodeId, refreshKey, reloadTick]);

  // Escape closes the inspector when focus is inside it.
  const onKeyDown = useCallback(
    (event: React.KeyboardEvent<HTMLElement>) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        onClose();
      }
    },
    [onClose],
  );

  // Only on opening: following a connection must not move the focus again.
  const isOpen = Boolean(nodeId);
  useEffect(() => {
    if (isOpen) panelRef.current?.focus({ preventScroll: true });
  }, [isOpen]);

  if (!nodeId) return null;

  const node = detail?.node ?? null;
  const links = detail?.links ?? [];
  const evidenceLinks = links.filter((l) => l.edge.relation === 'supports');
  const contradictionLinks = links.filter((l) => l.edge.relation === 'contradicts');
  const similarLinks = links.filter((l) => l.edge.relation === 'similar_to');
  const explicitLinks = links.filter(
    (l) => l.edge.relation !== 'supports' && l.edge.relation !== 'contradicts' && l.edge.relation !== 'similar_to',
  );

  const renderGroup = (
    key: string,
    title: string,
    icon: React.ReactNode,
    items: LinkView[],
  ) => {
    if (items.length === 0) return null;
    return (
      <section className={`link-group link-group-${key}`} key={key}>
        <h4 className="link-group-title">
          <span className="link-group-icon" aria-hidden="true">{icon}</span>
          {title}
          <span className="link-group-count">{items.length}</span>
        </h4>
        <ul className="link-list">
          {items.map((link) => (
            <li key={`${link.edge.id}-${link.other.id}`}>
              <LinkRow link={link} onSelectNode={onSelectNode} />
            </li>
          ))}
        </ul>
      </section>
    );
  };

  return (
    <aside
      ref={panelRef}
      className={cx('detail-panel glass', className)}
      aria-label={t('detail.inspector')}
      tabIndex={-1}
      onKeyDown={onKeyDown}
    >
      <header className="detail-head">
        <span className="detail-eyebrow">{t('detail.inspector')}</span>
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

      {error && (
        <div className="detail-state">
          <InlineError
            message={`${t('detail.loadError')} ${error}`}
            onRetry={() => setReloadTick((n) => n + 1)}
          />
        </div>
      )}

      {!detail && !error && (
        <div className="detail-state" aria-busy="true">
          <div className="detail-skeleton">
            <Skeleton width={130} height={24} radius={999} />
            <Skeleton width="82%" height={22} />
            <Skeleton width="96%" height={12} />
            <Skeleton width="90%" height={12} />
            <Skeleton width="64%" height={12} />
            <Skeleton width="100%" height={72} radius={12} />
          </div>
        </div>
      )}

      {detail && node && (
        <>
          <div className="detail-scroll">
            <div className="detail-badges">
              <KindPill kind={node.kind} />
              <StatusBadge status={node.status} />
              {loading && <span className="detail-refreshing" aria-hidden="true" />}
            </div>

            <div className="detail-confidence">
              <div className="detail-confidence-row">
                <span className="detail-label">{t('detail.confidence')}</span>
                <span className="detail-confidence-value">
                  {formatPercent(node.confidence ?? 0.5, lang)}
                </span>
              </div>
              <ConfidenceBar value={node.confidence ?? 0.5} height={6} color={relationColor('references')} />
            </div>

            <h2 className="detail-title">{node.title}</h2>

            {node.summary && node.summary.trim() && node.summary.trim() !== node.content.trim() && (
              <p className="detail-summary">{node.summary}</p>
            )}
            <div className="detail-content">{node.content}</div>

            {(detail.evidenceCount > 0 || detail.contradictionCount > 0) && (
              <div className="detail-counts">
                <span className="detail-count-chip tone-success" title={t('truth.evidenceTitle', { count: detail.evidenceCount })}>
                  <CheckCircle2 size={13} aria-hidden="true" />
                  {detail.evidenceCount} {t('truth.col.evidence').toLowerCase()}
                </span>
                {detail.contradictionCount > 0 && (
                  <span
                    className="detail-count-chip tone-danger"
                    title={t('truth.contradictionsTitle', { count: detail.contradictionCount })}
                  >
                    <AlertTriangle size={13} aria-hidden="true" />
                    {detail.contradictionCount} {t('truth.col.contradictions').toLowerCase()}
                  </span>
                )}
              </div>
            )}

            {node.tags.length > 0 && (
              <div className="detail-section">
                <h3 className="detail-section-title">
                  <Tag size={13} aria-hidden="true" /> {t('detail.tags')}
                </h3>
                <div className="tag-list">
                  {node.tags.map((tag) => (
                    <span className="tag" key={tag}>
                      #{tag}
                    </span>
                  ))}
                </div>
              </div>
            )}

            {(node.filePath || node.sourceUrl) && (
              <div className="detail-provenance">
                {node.filePath && (
                  <div className="provenance-row">
                    <span className="provenance-label">
                      <FileCode2 size={13} aria-hidden="true" /> {t('detail.file')}
                    </span>
                    <code className="provenance-code">{node.filePath}</code>
                  </div>
                )}
                {node.sourceUrl && (
                  <div className="provenance-row">
                    <span className="provenance-label">
                      <Globe size={13} aria-hidden="true" /> {t('detail.source')}
                    </span>
                    <ExternalLink url={node.sourceUrl} />
                  </div>
                )}
              </div>
            )}

            {!isEmptyMeta(node.meta) && (
              <details className="detail-meta">
                <summary>{t('detail.meta')}</summary>
                <pre>{prettyJson(node.meta)}</pre>
              </details>
            )}

            <section className="detail-connections">
              <h3 className="detail-section-title detail-connections-title">
                <Link2 size={14} aria-hidden="true" /> {t('detail.connections')}
                <span className="link-group-count">{links.length}</span>
              </h3>
              {links.length === 0 && <p className="detail-no-links">{t('detail.noConnections')}</p>}
              {renderGroup('evidence', t('detail.group.evidence'), <CheckCircle2 size={14} />, evidenceLinks)}
              {renderGroup('contradictions', t('detail.group.contradictions'), <AlertTriangle size={14} />, contradictionLinks)}
              {renderGroup('explicit', t('detail.group.explicit'), <Link2 size={14} />, explicitLinks)}
              {renderGroup('similar', t('detail.group.similar'), <Sparkles size={14} />, similarLinks)}
            </section>
          </div>

          <footer className="detail-foot">
            <div className="detail-foot-row">
              <span className="detail-foot-id" title={node.id}>
                <span className="detail-foot-label">{t('detail.id')}</span>
                <code>{shortId(node.id)}</code>
              </span>
              <CopyButton
                text={node.id}
                iconOnly
                title={t('detail.copyId')}
                successMessage={t('detail.idCopied')}
              />
            </div>
            <div className="detail-foot-grid">
              <span title={formatDateTime(node.createdAt, lang)}>
                {t('detail.created')}: {formatRelative(node.createdAt, lang)}
              </span>
              <span title={formatDateTime(node.updatedAt, lang)}>
                {t('detail.updated')}: {formatRelative(node.updatedAt, lang)}
              </span>
              <span>{t('detail.accessed', { count: node.accessCount })}</span>
            </div>
          </footer>
        </>
      )}
    </aside>
  );
}

function LinkRow({
  link,
  onSelectNode,
}: {
  link: LinkView;
  onSelectNode: (id: string) => void;
}) {
  const { t, lang } = useI18n();
  const { edge, other, direction } = link;
  const color = relationColor(edge.relation);
  const pct = Math.round(Math.min(1, Math.max(0, edge.weight)) * 100);
  const OutIcon = direction === 'out' ? ArrowUpRight : ArrowDownLeft;
  return (
    <button
      type="button"
      className="link-row"
      onClick={() => onSelectNode(other.id)}
    >
      <span className="link-row-top">
        <span
          className="relation-chip"
          style={{ color, background: hexToRgba(color, 0.12), borderColor: hexToRgba(color, 0.32) }}
        >
          {t(relationNameKey(edge.relation))}
        </span>
        <span
          className={cx('link-dir', direction === 'in' && 'is-in')}
          title={direction === 'out' ? t('detail.outgoing') : t('detail.incoming')}
        >
          <OutIcon size={13} aria-hidden="true" />
          {direction === 'out' ? t('detail.outgoing') : t('detail.incoming')}
        </span>
        <span className="link-weight" title={t('detail.weight')}>{formatPercent(pct / 100, lang)}</span>
      </span>
      <span className="link-row-name">{other.title}</span>
      <span className="link-row-meta">
        {t(kindNameKey(other.kind))} · {t(statusNameKey(other.status))}
      </span>
      {edge.note && <span className="link-row-note">{edge.note}</span>}
    </button>
  );
}
