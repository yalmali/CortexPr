import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import { Check, ChevronDown, FolderOpen, FolderPlus, Plus } from 'lucide-react';
import { api } from '../api';
import { useI18n } from '../i18n';
import { useToast } from '../toast';
import type { Project } from '../types';
import { readRecentPaths, rememberRecentPath, userError } from '../utils';
import { Modal, Spinner } from './ui';

export function ProjectSwitcher({
  projects,
  activeId,
  onSelect,
  onProjectOpened,
}: {
  projects: Project[];
  activeId: string | null;
  onSelect: (project: Project) => void;
  onProjectOpened: (project: Project) => void;
}) {
  const { t } = useI18n();
  const { toast } = useToast();
  const [open, setOpen] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  const [path, setPath] = useState('');
  const [recents, setRecents] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);

  const active = projects.find((p) => p.id === activeId) ?? null;

  useEffect(() => {
    if (!open) return;
    const onDocDown = (event: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', onDocDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDocDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  const openAddModal = () => {
    setOpen(false);
    setPath('');
    setRecents(readRecentPaths(5));
    setError(null);
    setBusy(false);
    setAddOpen(true);
  };

  const openPath = async (raw: string) => {
    if (busy) return;
    const trimmed = raw.trim();
    if (!trimmed) {
      setError(t('error.pathEmpty'));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const project = await api.openProject(trimmed);
      setRecents(rememberRecentPath(trimmed, 5));
      setAddOpen(false);
      setPath('');
      toast('success', t('project.added', { name: project.name }));
      onProjectOpened(project);
    } catch (err) {
      setError(userError(err, t));
      setBusy(false);
    }
  };

  const handleOpenProject = (event: FormEvent) => {
    event.preventDefault();
    void openPath(path);
  };

  return (
    <div className="project-switcher" ref={rootRef}>
      <button
        type="button"
        className="project-trigger"
        onClick={() => setOpen((v) => !v)}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={t('project.switch')}
      >
        {active ? (
          <>
            <span className="project-avatar" aria-hidden="true">
              {active.name.slice(0, 1).toUpperCase()}
            </span>
            <span className="project-trigger-text">
              <span className="project-name">{active.name}</span>
              <span className="project-path">
                {active.rootPath ?? t('project.noRoot')}
              </span>
            </span>
          </>
        ) : (
          <>
            <span className="project-avatar project-avatar-empty" aria-hidden="true">
              <FolderOpen size={15} />
            </span>
            <span className="project-trigger-text">
              <span className="project-name">{t('project.empty')}</span>
            </span>
          </>
        )}
        <ChevronDown size={15} className={open ? 'chev-open' : undefined} aria-hidden="true" />
      </button>

      {open && (
        <div className="project-menu" role="menu" aria-label={t('project.switch')}>
          <div className="project-menu-label">{t('project.current')}</div>
          <div className="project-menu-list">
            {projects.length === 0 && <div className="project-menu-empty">{t('project.empty')}</div>}
            {projects.map((p) => {
              const selected = p.id === activeId;
              return (
                <button
                  key={p.id}
                  type="button"
                  role="menuitemradio"
                  aria-checked={selected}
                  className={`project-option ${selected ? 'is-active' : ''}`}
                  onClick={() => {
                    setOpen(false);
                    onSelect(p);
                  }}
                >
                  <span className="project-avatar project-avatar-sm" aria-hidden="true">
                    {p.name.slice(0, 1).toUpperCase()}
                  </span>
                  <span className="project-option-text">
                    <span className="project-option-name">{p.name}</span>
                    <span className="project-option-path">{p.rootPath ?? t('project.noRoot')}</span>
                  </span>
                  {selected && <Check size={15} className="project-check" aria-hidden="true" />}
                </button>
              );
            })}
          </div>
          <div className="project-menu-foot">
            <button type="button" className="project-add-btn" onClick={openAddModal}>
              <Plus size={15} aria-hidden="true" />
              {t('project.add')}
            </button>
          </div>
        </div>
      )}

      <Modal
        open={addOpen}
        onClose={() => {
          if (!busy) setAddOpen(false);
        }}
        title={t('project.addTitle')}
        subtitle={t('project.addDesc')}
        size="sm"
        busy={busy}
        icon={<FolderPlus size={18} aria-hidden="true" />}
        footer={
          <>
            <button
              type="button"
              className="btn btn-ghost"
              onClick={() => setAddOpen(false)}
              disabled={busy}
            >
              {t('common.cancel')}
            </button>
            <button
              type="submit"
              form="add-project-form"
              className="btn btn-primary"
              disabled={busy}
            >
              {busy && <Spinner size={15} />}
              {busy ? t('project.opening') : t('project.open')}
            </button>
          </>
        }
      >
        <form id="add-project-form" onSubmit={handleOpenProject}>
          <div className="field">
            <label className="field-label" htmlFor="add-project-path">
              {t('project.pathLabel')}
            </label>
            <input
              id="add-project-path"
              className="input mono-input"
              type="text"
              value={path}
              onChange={(e) => setPath(e.target.value)}
              placeholder={t('project.pathPlaceholder')}
              autoComplete="off"
              spellCheck={false}
              data-autofocus
            />
          </div>
          {recents.length > 0 && (
            <div className="project-recents">
              <span className="field-label">{t('onboarding.recentTitle')}</span>
              {recents.map((recent) => (
                <button
                  key={recent}
                  type="button"
                  className="btn btn-ghost btn-sm project-recent"
                  disabled={busy}
                  onClick={() => {
                    setPath(recent);
                    setError(null);
                    void openPath(recent);
                  }}
                >
                  {recent}
                </button>
              ))}
            </div>
          )}
          {error && (
            <div className="inline-error" role="alert">
              {error}
            </div>
          )}
        </form>
      </Modal>
    </div>
  );
}
