import { Suspense, lazy, useCallback, useEffect, useMemo, useState } from 'react';
import {
  History,
  Keyboard,
  Layers,
  LayoutDashboard,
  Network,
  Plug,
  RefreshCw,
  ScanLine,
  Scale,
  Settings as SettingsIcon,
  TriangleAlert,
  type LucideIcon,
} from 'lucide-react';
import { api, isTauri } from './api';
import { AddMemoryModal } from './components/AddMemoryModal';
import { ErrorBoundary } from './components/ErrorBoundary';
import { CommandPalette } from './components/CommandPalette';
import { ProjectSwitcher } from './components/ProjectSwitcher';
import { BrandMark, Spinner } from './components/ui';
import { ShortcutsDialog } from './components/ShortcutsDialog';
import { REVIEW_CHANGED, laterIds } from './reviewLater';
import { useI18n, type TKey } from './i18n';
import { useToast } from './toast';
import type { BootState, Project, ViewId } from './types';
import { cx, normalizeError } from './utils';
import type { BrainSelection } from './views/BrainMap';
import { OverviewView } from './views/Overview';

const NAV_MAIN: Array<{ view: ViewId; labelKey: TKey; icon: LucideIcon }> = [
  { view: 'overview', labelKey: 'nav.overview', icon: LayoutDashboard },
  { view: 'brain', labelKey: 'nav.brain', icon: Network },
  { view: 'context', labelKey: 'nav.context', icon: Layers },
  { view: 'truth', labelKey: 'nav.truth', icon: Scale },
  { view: 'checkpoints', labelKey: 'nav.checkpoints', icon: History },
  { view: 'workspace', labelKey: 'nav.workspace', icon: ScanLine },
];

// Three.js is only needed on the Brain Map; keeping it out of the initial
// chunk cuts startup parse/eval work for every other view (including boot).
const BrainMapView = lazy(() =>
  import('./views/BrainMap').then((m) => ({ default: m.BrainMapView })),
);

// Every non-default view loads on demand; Overview (the landing view) stays
// eager. This keeps their code out of the initial chunk until first visit.
const SettingsView = lazy(() =>
  import('./views/Settings').then((m) => ({ default: m.SettingsView })),
);
const ConnectView = lazy(() =>
  import('./views/Connect').then((m) => ({ default: m.ConnectView })),
);
const TruthLedgerView = lazy(() =>
  import('./views/TruthLedger').then((m) => ({ default: m.TruthLedgerView })),
);
const CheckpointsView = lazy(() =>
  import('./views/Checkpoints').then((m) => ({ default: m.CheckpointsView })),
);
const WorkspaceView = lazy(() =>
  import('./views/Workspace').then((m) => ({ default: m.WorkspaceView })),
);
const ContextLabView = lazy(() =>
  import('./views/ContextLab').then((m) => ({ default: m.ContextLabView })),
);
const OnboardingView = lazy(() =>
  import('./views/Onboarding').then((m) => ({ default: m.OnboardingView })),
);

const WAITING_LIMIT = 100;
const LAST_PROJECT_KEY = 'cortex.lastProject';
const LAST_VIEW_KEY = 'cortex.lastView';
const VALID_VIEWS: ViewId[] = [
  'overview', 'brain', 'context', 'truth', 'checkpoints', 'workspace', 'connect', 'settings',
];

function readLastProject(): string | null {
  try {
    return localStorage.getItem(LAST_PROJECT_KEY);
  } catch {
    return null;
  }
}

function readLastView(): ViewId {
  try {
    const saved = localStorage.getItem(LAST_VIEW_KEY) as ViewId | null;
    return saved && VALID_VIEWS.includes(saved) ? saved : 'overview';
  } catch {
    return 'overview';
  }
}

export default function App() {
  const { t, lang, setLang } = useI18n();
  const { toast } = useToast();

  const [bootState, setBootState] = useState<BootState>({ status: 'loading' });
  const [view, setView] = useState<ViewId>(readLastView);

  useEffect(() => {
    try {
      localStorage.setItem(LAST_VIEW_KEY, view);
    } catch {
      // Storage disabled; view simply won't be remembered.
    }
  }, [view]);
  const [activeProjectId, setActiveProjectId] = useState<string | null>(null);
  const [refreshKey, setRefreshKey] = useState(0);
  const [selection, setSelection] = useState<BrainSelection | null>(null);
  const [addMemoryOpen, setAddMemoryOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [bootAttempt, setBootAttempt] = useState(0);

  const boot = bootState.status === 'ready' ? bootState.boot : null;

  // ------------------------------------------------------------ boot
  useEffect(() => {
    let cancelled = false;
    setBootState({ status: 'loading' });
    api
      .bootstrap()
      .then((res) => {
        if (cancelled) return;
        setBootState({ status: 'ready', boot: res });
        setActiveProjectId((prev) => {
          const wanted = prev ?? readLastProject();
          if (wanted && res.projects.some((p) => p.id === wanted)) return wanted;
          return res.projects[0]?.id ?? null;
        });
      })
      .catch((err) => {
        if (cancelled) return;
        setBootState({ status: 'error', message: normalizeError(err) });
      });
    return () => {
      cancelled = true;
    };
  }, [bootAttempt]);

  // Remember the last opened project.
  useEffect(() => {
    if (!activeProjectId) return;
    try {
      localStorage.setItem(LAST_PROJECT_KEY, activeProjectId);
    } catch {
      /* storage unavailable */
    }
  }, [activeProjectId]);

  // Global Cmd/Ctrl+K → command palette.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        // One dialog at a time: Escape would close the one underneath.
        if (document.querySelector('[aria-modal="true"]:not(.palette-card)')) return;
        if (bootState.status === 'ready') setPaletteOpen((open) => !open);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [bootState.status]);

  const activeProject = useMemo<Project | null>(() => {
    if (!boot) return null;
    return boot.projects.find((p) => p.id === activeProjectId) ?? null;
  }, [boot, activeProjectId]);

  const refreshBoot = useCallback(async (selectId?: string) => {
    try {
      const res = await api.bootstrap();
      setBootState({ status: 'ready', boot: res });
      setActiveProjectId((prev) => {
        const wanted = selectId ?? prev;
        if (wanted && res.projects.some((p) => p.id === wanted)) return wanted;
        return res.projects[0]?.id ?? null;
      });
      return res;
    } catch (err) {
      toast('error', `${t('common.refreshFailed')} ${normalizeError(err)}`);
      return null;
    }
  }, [toast, t]);

  // How many captures wait for a decision, for the window title and the menu.
  const [waiting, setWaiting] = useState(0);
  // A full page may hide older ones, so the number is only a lower bound.
  const [moreWaiting, setMoreWaiting] = useState(false);
  useEffect(() => {
    setMoreWaiting(false);
    if (!activeProjectId) {
      setWaiting(0);
      return;
    }
    let seq = 0;
    const count = () => {
      const mine = ++seq;
      api
        .reviewQueue(activeProjectId, 'pending', undefined, WAITING_LIMIT)
        .then((items) => {
          if (mine !== seq) return;
          const later = laterIds(activeProjectId);
          setWaiting(items.filter((item) => !later.has(item.node.id)).length);
          setMoreWaiting(items.length >= WAITING_LIMIT);
        })
        .catch(() => {
          // The review page shows the error; a wrong number would mislead.
          if (mine === seq) setWaiting(0);
        });
    };
    count();
    window.addEventListener('focus', count);
    window.addEventListener(REVIEW_CHANGED, count);
    return () => {
      seq = -1;
      window.removeEventListener('focus', count);
      window.removeEventListener(REVIEW_CHANGED, count);
    };
  }, [activeProjectId, refreshKey, view]);
  const hasWaiting = waiting > 0 || moreWaiting;
  const waitingText = `${waiting}${moreWaiting ? '+' : ''}`;

  useEffect(() => {
    const count = hasWaiting ? `(${waitingText}) ` : '';
    document.title = `${count}${t(`nav.${view}`)} · Cortex`;
  }, [view, t, hasWaiting, waitingText]);

  // `?` lists the keys, on every page.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== '?' || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      if ((event.target as HTMLElement | null)?.closest('input, textarea, select, [contenteditable="true"]')) return;
      if (document.querySelector('[role="dialog"]')) return;
      event.preventDefault();
      setShortcutsOpen(true);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  // ------------------------------------------------------------ actions
  const handleNavigate = useCallback((next: ViewId) => {
    setView(next);
    // An item opened once must not be selected again on every later visit.
    if (next !== 'brain') setSelection(null);
    // Without this a screen reader stays on the old sidebar button.
    requestAnimationFrame(() => document.getElementById('main-content')?.focus({ preventScroll: true }));
  }, []);

  const handleOpenBrain = useCallback((nodeId: string) => {
    setSelection({ id: nodeId, nonce: Date.now() });
    setView('brain');
  }, []);

  const handleAddMemory = useCallback(() => {
    setAddMemoryOpen(true);
  }, []);

  const handleRefresh = useCallback(() => {
    setRefreshKey((k) => k + 1);
  }, []);

  const handleMemoryCreated = useCallback(
    (nodeId: string) => {
      setRefreshKey((k) => k + 1);
      setSelection({ id: nodeId, nonce: Date.now() });
      setView('brain');
      void refreshBoot();
    },
    [refreshBoot],
  );

  const mergeProject = useCallback((project: Project) => {
    setBootState((prev) => {
      if (prev.status !== 'ready') return prev;
      const exists = prev.boot.projects.some((p) => p.id === project.id);
      const projects = exists
        ? prev.boot.projects.map((p) => (p.id === project.id ? project : p))
        : [project, ...prev.boot.projects];
      return { status: 'ready', boot: { ...prev.boot, projects } };
    });
  }, []);

  const handleProjectOpened = useCallback(
    (project: Project) => {
      mergeProject(project);
      setActiveProjectId(project.id);
      setSelection(null);
      setAddMemoryOpen(false);
      setView('overview');
      setRefreshKey((k) => k + 1);
      void refreshBoot(project.id);
    },
    [mergeProject, refreshBoot],
  );

  const handleOpenProjectByPath = useCallback(
    async (path: string): Promise<Project> => {
      const project = await api.openProject(path);
      handleProjectOpened(project);
      toast('success', t('project.added', { name: project.name }));
      return project;
    },
    [handleProjectOpened, toast, t],
  );

  const handleSeedDemo = useCallback(async () => {
    const project = await api.seedDemo();
    mergeProject(project);
    setActiveProjectId(project.id);
    setSelection(null);
    setRefreshKey((k) => k + 1);
    const res = await refreshBoot(project.id);
    if (!res) {
      setBootState((prev) =>
        prev.status === 'ready'
          ? { status: 'ready', boot: { ...prev.boot, projects: prev.boot.projects.some((p) => p.id === project.id) ? prev.boot.projects : [project, ...prev.boot.projects] } }
          : prev,
      );
    }
    toast('success', t('project.demoLoaded'));
  }, [mergeProject, refreshBoot, toast, t]);

  const handleSelectProject = useCallback((project: Project) => {
    setActiveProjectId(project.id);
    setSelection(null);
    setAddMemoryOpen(false);
  }, []);

  const handleResetPreferences = useCallback(() => {
    try {
      const keys: string[] = [];
      for (let i = 0; i < localStorage.length; i++) {
        const key = localStorage.key(i);
        if (key && key.startsWith('cortex.')) keys.push(key);
      }
      keys.forEach((key) => localStorage.removeItem(key));
    } catch {
      /* storage unavailable */
    }
    setLang('en');
  }, [setLang]);

  // ------------------------------------------------------------ splash / fatal
  if (bootState.status === 'loading') {
    return (
      <div className="boot-screen">
        <div className="boot-glow" aria-hidden="true" />
        <div className="boot-content" role="status">
          <BrandMark size={64} />
          <h1 className="boot-title">Cortex</h1>
          <p className="boot-sub">
            <Spinner size={15} />
            {t('app.loading')}
          </p>
        </div>
      </div>
    );
  }

  if (bootState.status === 'error') {
    return (
      <div className="boot-screen">
        <div className="boot-glow" aria-hidden="true" />
        <div className="boot-content boot-error glass" role="alert">
          <span className="boot-error-icon" aria-hidden="true">
            <TriangleAlert size={24} />
          </span>
          <h1 className="boot-title boot-title-sm">{t('app.bootError')}</h1>
          <p className="boot-error-msg">{bootState.message}</p>
          <p className="boot-error-msg">
            {t('app.bootErrorHint')} <code>cortex doctor</code>
          </p>
          <button type="button" className="btn btn-primary" onClick={() => setBootAttempt((n) => n + 1)}>
            <RefreshCw size={15} aria-hidden="true" />
            {t('common.retry')}
          </button>
        </div>
      </div>
    );
  }

  if (!boot) return null;

  const requiresProject = view !== 'settings' && view !== 'connect';
  const showOnboarding = !activeProject && requiresProject;

  const renderView = () => {
    if (view === 'settings') {
      return <SettingsView boot={boot} project={activeProject} onResetPreferences={handleResetPreferences} />;
    }
    if (view === 'connect') {
      return <ConnectView project={activeProject} boot={boot} refreshKey={refreshKey} />;
    }
    if (!activeProject) return null;
    switch (view) {
      case 'overview':
        return (
          <OverviewView
            key={activeProject.id}
            project={activeProject}
            refreshKey={refreshKey}
            onNavigate={handleNavigate}
            onOpenBrain={handleOpenBrain}
            onAddMemory={handleAddMemory}
            onSeedDemo={handleSeedDemo}
          />
        );
      case 'brain':
        return (
          <BrainMapView
            project={activeProject}
            projects={boot.projects}
            selection={selection}
            refreshKey={refreshKey}
            onSelectProject={handleSelectProject}
            onAddMemory={handleAddMemory}
            onSeedDemo={handleSeedDemo}
            onNavigate={handleNavigate}
          />
        );
      case 'context':
        return <ContextLabView key={activeProject.id} project={activeProject} refreshKey={refreshKey} />;
      case 'truth':
        return <TruthLedgerView key={activeProject.id} project={activeProject} refreshKey={refreshKey} onAddMemory={handleAddMemory} />;
      case 'checkpoints':
        return <CheckpointsView key={activeProject.id} project={activeProject} refreshKey={refreshKey} onRefresh={handleRefresh} onNavigate={handleNavigate} />;
      case 'workspace':
        return <WorkspaceView key={activeProject.id} project={activeProject} refreshKey={refreshKey} onRefresh={handleRefresh} />;
      default:
        return null;
    }
  };

  const navButton = (
    item: { view: ViewId; labelKey: TKey; icon: LucideIcon },
    extraClass?: string,
  ) => {
    const Icon = item.icon;
    const active = view === item.view;
    return (
      <button
        key={item.view}
        type="button"
        className={cx('nav-item', active && 'is-active', extraClass)}
        onClick={() => handleNavigate(item.view)}
        aria-current={active ? 'page' : undefined}
        aria-label={
          item.view === 'truth' && hasWaiting
            ? `${t(item.labelKey)}, ${t('nav.waiting', { count: waitingText })}`
            : t(item.labelKey)
        }
      >
        <Icon size={17} aria-hidden="true" />
        <span>{t(item.labelKey)}</span>
        {item.view === 'truth' && hasWaiting && (
          <span className="nav-count" aria-hidden="true">
            {waitingText}
          </span>
        )}
        {active && <span className="nav-active-bar" aria-hidden="true" />}
      </button>
    );
  };

  return (
    <div className={cx('app-shell', view === 'brain' && 'is-brain')}>
      <a className="skip-link" href="#main-content">
        {t('app.skipToContent')}
      </a>
      <aside className="sidebar">
        <div className="brand">
          <BrandMark size={36} />
          <div className="brand-text">
            <span className="brand-name">Cortex</span>
            <span className="brand-tag">{t('app.tagline')}</span>
          </div>
        </div>

        <ProjectSwitcher
          projects={boot.projects}
          activeId={activeProjectId}
          onSelect={handleSelectProject}
          onProjectOpened={handleProjectOpened}
        />

        <nav className="sidebar-nav" aria-label={t('nav.primary')}>
          <div className="nav-group">
            <span className="nav-group-label">{t('nav.groupWorkspace')}</span>
            {NAV_MAIN.map((item) => navButton(item))}
          </div>
          <div className="nav-group">
            <span className="nav-group-label">{t('nav.groupIntegrations')}</span>
            {navButton({ view: 'connect', labelKey: 'nav.connect', icon: Plug })}
          </div>
        </nav>

        <div className="sidebar-foot">
          {!isTauri && (
            <div className="mock-chip" title={t('app.mockMode')}>
              <span className="mock-dot" aria-hidden="true" />
              <span>{t('app.mockMode')}</span>
            </div>
          )}
          {navButton({ view: 'settings', labelKey: 'nav.settings', icon: SettingsIcon }, 'nav-item-settings')}
          <button
            type="button"
            className="nav-item"
            onClick={() => setShortcutsOpen(true)}
            aria-label={t('shortcuts.title')}
            aria-keyshortcuts="?"
          >
            <Keyboard size={17} aria-hidden="true" />
            <span>{t('shortcuts.title')}</span>
          </button>
          <div className="lang-toggle" role="group" aria-label={t('settings.language')}>
            <button
              type="button"
              className={cx(lang === 'en' && 'is-active')}
              onClick={() => setLang('en')}
              aria-pressed={lang === 'en'}
            >
              EN
            </button>
            <button
              type="button"
              className={cx(lang === 'tr' && 'is-active')}
              onClick={() => setLang('tr')}
              aria-pressed={lang === 'tr'}
            >
              TR
            </button>
          </div>
        </div>
      </aside>

      <main className={cx('app-main', `view-${view}`)} id="main-content" tabIndex={-1}>
        <ErrorBoundary resetKey={`${view}:${activeProjectId}`} message={t('common.viewFailed')}>
        <Suspense
          fallback={
            <div className="view">
              <div className="glass panel-card p3-loading">
                <Spinner size={18} /> {t('common.loading')}
              </div>
            </div>
          }
        >
          {showOnboarding ? (
            <OnboardingView
              onOpenProject={handleOpenProjectByPath}
              onSeedDemo={handleSeedDemo}
              onNavigate={handleNavigate}
            />
          ) : (
            renderView()
          )}
        </Suspense>
        </ErrorBoundary>
      </main>

      {activeProject && (
        <AddMemoryModal
          open={addMemoryOpen}
          onClose={() => setAddMemoryOpen(false)}
          projectId={activeProject.id}
          onCreated={handleMemoryCreated}
        />
      )}

      <ShortcutsDialog open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />

      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        activeProject={activeProject}
        onNavigate={handleNavigate}
        onOpenBrain={handleOpenBrain}
      />
    </div>
  );
}
