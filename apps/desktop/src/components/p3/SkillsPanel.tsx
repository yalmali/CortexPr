import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  BookOpen,
  FolderTree,
  Pencil,
  RefreshCw,
  Archive,
  RotateCcw,
  Search,
  X,
} from 'lucide-react';
import { api } from '../../api';
import { useI18n } from '../../i18n';
import { useToast } from '../../toast';
import type {
  Project,
  SkillCategoryNode,
  SkillHit,
  SkillLoadResult,
  SkillStats,
  SkillSyncReport,
} from '../../types';
import { cx, formatNumber, normalizeError, userError } from '../../utils';
import { EmptyState, InlineError, Modal, Spinner, Switch } from '../ui';

function flattenTree(nodes: SkillCategoryNode[], depth = 0): Array<{ node: SkillCategoryNode; depth: number }> {
  const out: Array<{ node: SkillCategoryNode; depth: number }> = [];
  for (const n of nodes) {
    out.push({ node: n, depth });
    if (n.children.length) out.push(...flattenTree(n.children, depth + 1));
  }
  return out;
}

export function SkillsPanel({ project }: { project: Project | null }) {
  const { t, lang } = useI18n();
  const { toast } = useToast();
  const [stats, setStats] = useState<SkillStats | null>(null);
  const [tree, setTree] = useState<SkillCategoryNode[]>([]);
  const [hits, setHits] = useState<SkillHit[]>([]);
  const [query, setQuery] = useState('');
  const [search, setSearch] = useState('');
  const [category, setCategory] = useState('');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [bodyView, setBodyView] = useState<SkillLoadResult | null>(null);
  const [editing, setEditing] = useState<{ id: string; value: string } | null>(null);
  const [confirm, setConfirm] = useState<'adopt' | 'restore' | null>(null);
  const [report, setReport] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [s, tr, hs] = await Promise.all([
        api.skillsStats(),
        api.skillsTree(),
        api.skillsList(search || undefined, category || undefined, 200),
      ]);
      setStats(s);
      setTree(tr);
      setHits(hs);
    } catch (err) {
      setError(normalizeError(err));
    } finally {
      setLoading(false);
    }
  }, [search, category]);

  // Ask once the typing pauses, not on every key.
  useEffect(() => {
    const timer = window.setTimeout(() => setSearch(query.trim()), 200);
    return () => window.clearTimeout(timer);
  }, [query]);

  useEffect(() => {
    void load();
  }, [load]);

  const flatTree = useMemo(() => flattenTree(tree), [tree]);

  const handleSync = async () => {
    setBusy('sync');
    try {
      const rep: SkillSyncReport = await api.skillsSync(project?.id);
      const msg = t('p3.skills.syncDone', {
        scanned: rep.scannedFiles,
        added: rep.added,
        updated: rep.updated,
        unchanged: rep.unchanged,
        removed: rep.removed,
        ms: rep.durationMs,
      });
      setReport(msg);
      toast('success', msg);
      await load();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const handleMutation = async (kind: 'adopt' | 'restore') => {
    setBusy(kind);
    try {
      const rep = kind === 'adopt' ? await api.skillsAdopt('global') : await api.skillsRestore();
      const msg = t(kind === 'adopt' ? 'p3.skills.adoptDone' : 'p3.skills.restoreDone', {
        changed: rep.changed,
        skipped: rep.skipped,
      });
      setReport(rep.errors.length ? `${msg} (${rep.errors.slice(0, 2).join('; ')})` : msg);
      toast('success', msg);
      setBodyView(null);
      setConfirm(null);
      await load();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const toggleEnabled = async (hit: SkillHit, next: boolean) => {
    setBusy(hit.skill.id);
    try {
      await api.skillsSetEnabled(hit.skill.id, next);
      await load();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const saveCategory = async () => {
    if (!editing) return;
    setBusy(editing.id);
    try {
      await api.skillsSetCategory(editing.id, editing.value);
      toast('success', t('p3.skills.categorySaved'));
      setEditing(null);
      await load();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const inspect = async (id: string) => {
    setBusy(id);
    try {
      setBodyView(await api.skillsLoad(id));
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="p3-panel">
      <section className="glass panel-card settings-card">
        <div className="p3-toolbar">
          <div className="p3-stat-row">
            <span className="p3-stat-chip"><b>{formatNumber(stats?.total ?? 0, lang)}</b> {t('p3.skills.statTotal')}</span>
            <span className="p3-stat-chip"><b>{formatNumber(stats?.enabled ?? 0, lang)}</b> {t('p3.skills.statEnabled')}</span>
            <span className="p3-stat-chip"><b>{formatNumber(stats?.managed ?? 0, lang)}</b> {t('p3.skills.statManaged')}</span>
            <span className="p3-stat-chip"><b>{formatNumber(stats?.hostVisible ?? 0, lang)}</b> {t('p3.skills.statHost')}</span>
            <span className="p3-stat-chip"><b>~{formatNumber(stats?.catalogTokensAll ?? 0, lang)}</b> {t('p3.skills.statCatalogTok')}</span>
            <span className="p3-stat-chip"><b>~{formatNumber(stats?.bodyTokensTotal ?? 0, lang)}</b> {t('p3.skills.statBodyTok')}</span>
          </div>
          <div className="p3-actions">
            <button type="button" className="btn btn-ghost btn-sm" disabled={busy !== null} onClick={() => void handleSync()}>
              {busy === 'sync' ? <Spinner size={13} /> : <RefreshCw size={13} aria-hidden="true" />}
              {t('p3.skills.sync')}
            </button>
            <button type="button" className="btn btn-ghost btn-sm" disabled={busy !== null || (stats?.hostVisible ?? 0) === 0} onClick={() => setConfirm('adopt')}>
              <Archive size={13} aria-hidden="true" />
              {t('p3.skills.adopt')}
            </button>
            <button type="button" className="btn btn-ghost btn-sm" disabled={busy !== null || (stats?.managed ?? 0) === 0} onClick={() => setConfirm('restore')}>
              <RotateCcw size={13} aria-hidden="true" />
              {t('p3.skills.restore')}
            </button>
          </div>
        </div>
        <p className="p3-setting-desc">{t('p3.skills.desc')}</p>
        {report && <p className="p3-report">{report}</p>}
        {confirm && (
          <div className="p3-confirm" role="group" aria-live="polite">
            <span>{t(confirm === 'adopt' ? 'p3.skills.adoptConfirm' : 'p3.skills.restoreConfirm')}</span>
            <div className="p3-actions">
              <button type="button" className="btn btn-primary btn-sm" disabled={busy !== null} onClick={() => void handleMutation(confirm)}>
                {t('p3.confirm')}
              </button>
              <button type="button" className="btn btn-ghost btn-sm" disabled={busy !== null} onClick={() => setConfirm(null)}>
                {t('common.cancel')}
              </button>
            </div>
          </div>
        )}
      </section>

      {error && <InlineError message={`${t('p3.loadError')} ${error}`} onRetry={() => void load()} />}

      <div className="p3-skills-layout">
        <aside className="glass panel-card p3-tree-card">
          <h3 className="p3-subhead"><FolderTree size={14} aria-hidden="true" /> {t('p3.skills.categories')}</h3>
          <button
            type="button"
            className={cx('p3-tree-item', category === '' && 'is-active')}
            onClick={() => setCategory('')}
          >
            <span>{t('p3.skills.allCategories')}</span>
            <span className="p3-tree-count">{stats?.total ?? 0}</span>
          </button>
          {flatTree.map(({ node, depth }) => (
            <button
              key={node.path}
              type="button"
              className={cx('p3-tree-item', category === node.path && 'is-active')}
              style={{ paddingLeft: 10 + depth * 14 }}
              onClick={() => setCategory(node.path === category ? '' : node.path)}
              title={node.description}
            >
              <span className="p3-tree-name">
                {node.name}
                <code>{node.path}</code>
              </span>
              <span className="p3-tree-count">{node.subtreeCount}</span>
            </button>
          ))}
        </aside>

        <div className="p3-skills-main">
          <div className="glass panel-card p3-search-card">
            <div className="p3-searchbox">
              <Search size={15} aria-hidden="true" />
              <input
                className="input"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t('p3.skills.searchPlaceholder')}
                aria-label={t('p3.skills.searchPlaceholder')}
              />
              {query && (
                <button type="button" className="p3-icon-btn" onClick={() => setQuery('')} aria-label={t('common.cancel')}>
                  <X size={14} aria-hidden="true" />
                </button>
              )}
            </div>
            <span className="p3-muted">{t('p3.skills.count', { count: hits.length })}</span>
          </div>

          {loading && hits.length === 0 && (
            <div className="glass panel-card p3-loading"><Spinner size={17} /> {t('common.loading')}</div>
          )}

          {!loading && hits.length === 0 && (
            <div className="glass panel-card">
              <EmptyState
                icon={<BookOpen size={22} aria-hidden="true" />}
                title={t(search || category ? 'p3.skills.noMatch' : 'p3.skills.emptyTitle')}
                desc={search || category ? undefined : t('p3.skills.emptyBody')}
              >
                {search || category ? (
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    onClick={() => {
                      setQuery('');
                      setCategory('');
                    }}
                  >
                    {t('p3.skills.showAll')}
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    disabled={busy !== null}
                    onClick={() => void handleSync()}
                  >
                    {t('p3.skills.sync')}
                  </button>
                )}
              </EmptyState>
            </div>
          )}

          {hits.map((hit) => {
            const s = hit.skill;
            const isEditing = editing?.id === s.id;
            return (
              <article key={s.id} className={cx('glass panel-card p3-skill-card', !s.enabled && 'is-disabled')}>
                <div className="p3-skill-head">
                  <div className="p3-skill-title">
                    <h4>{s.name}</h4>
                    <span className="p3-badge">{s.categoryPath}</span>
                    {s.managed && <span className="p3-badge p3-badge-violet">{t('p3.skills.managed')}</span>}
                    <code className="p3-id">{s.id}</code>
                  </div>
                  <Switch
                    checked={s.enabled}
                    disabled={busy === s.id}
                    ariaLabel={`${t('p3.skills.enabled')}: ${s.name}`}
                    onChange={(next) => void toggleEnabled(hit, next)}
                  />
                </div>
                <p className="p3-skill-desc">{s.description || t('p3.skills.noDescription')}</p>
                <div className="p3-skill-meta">
                  <span>{t('p3.skills.bodyTokens', { tokens: formatNumber(s.bodyTokens, lang) })}</span>
                  <span>{t('p3.skills.used', { count: s.useCount })}</span>
                  <span className="p3-mono-ellipsis" title={s.sourcePath}>{s.sourcePath}</span>
                </div>
                {isEditing ? (
                  <div className="p3-inline-edit">
                    <input
                      className="input mono-input"
                      value={editing.value}
                      onChange={(e) => setEditing({ id: s.id, value: e.target.value })}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          void saveCategory();
                        } else if (e.key === 'Escape') {
                          e.preventDefault();
                          setEditing(null);
                        }
                      }}
                      placeholder="coding/backend"
                      aria-label={t('p3.skills.categoryInput')}
                    />
                    <button type="button" className="btn btn-primary btn-sm" disabled={busy === s.id} onClick={() => void saveCategory()}>
                      {t('p3.save')}
                    </button>
                    <button type="button" className="btn btn-ghost btn-sm" onClick={() => setEditing(null)}>
                      {t('common.cancel')}
                    </button>
                  </div>
                ) : (
                  <div className="p3-actions">
                    <button type="button" className="btn btn-ghost btn-sm" disabled={busy === s.id} onClick={() => void inspect(s.id)}>
                      <BookOpen size={13} aria-hidden="true" />
                      {t('p3.skills.inspect')}
                    </button>
                    <button
                      type="button"
                      className="btn btn-ghost btn-sm"
                      disabled={busy === s.id}
                      onClick={() => setEditing({ id: s.id, value: s.categoryPath })}
                    >
                      <Pencil size={13} aria-hidden="true" />
                      {t('p3.skills.changeCategory')}
                    </button>
                  </div>
                )}
              </article>
            );
          })}
        </div>
      </div>

      {bodyView && (
        <Modal
          open={Boolean(bodyView)}
          onClose={() => setBodyView(null)}
          title={bodyView.skill.name}
          subtitle={`${bodyView.skill.categoryPath} · ${t('p3.skills.bodyTokens', { tokens: formatNumber(bodyView.skill.bodyTokens, lang) })}`}
          size="lg"
          footer={
            <button type="button" className="btn btn-ghost" onClick={() => setBodyView(null)}>
              {t('common.close')}
            </button>
          }
        >
          <pre className="p3-code" tabIndex={0}>{bodyView.body}</pre>
        </Modal>
      )}
    </div>
  );
}
