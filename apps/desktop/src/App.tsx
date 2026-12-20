import { Suspense, lazy, useCallback, useEffect, useMemo, useState } from 'react';
import {
  History,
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
import { CommandPalette } from './components/CommandPalette';
import { ProjectSwitcher } from './components/ProjectSwitcher';
import { BrandMark, Spinner } from './components/ui';
import { useI18n, type TKey } from './i18n';
import { useToast } from './toast';
import type { BootState, Project, ViewId } from './types';
import { cx, normalizeError } from './utils';
import type { BrainSelection } from './views/BrainMap';
import { CheckpointsView } from './views/Checkpoints';
import { ConnectView } from './views/Connect';
import { ContextLabView } from './views/ContextLab';
import { OnboardingView } from './views/Onboarding';
import { OverviewView } from './views/Overview';
import { SettingsView } from './views/Settings';
import { TruthLedgerView } from './views/TruthLedger';
import { WorkspaceView } from './views/Workspace';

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

const LAST_PROJECT_KEY = 'cortex.lastProject';

function readLastProject(): string | null {
  try {
    return localStorage.getItem(LAST_PROJECT_KEY);
  } catch {
    return null;
  }
}

export default function App() {
  const { t, lang, setLang } = useI18n();
  const { toast } = useToast();

  const [bootState, setBootState] = useState<BootState>({ status: 'loading' });
  const [view, setView] = useState<ViewId>('overview');
  const [activeProjectId, setActiveProjectId] = useState<string | null>(null);
  const [refreshKey, setRefreshKey] = useState(0);
  const [selection, setSelection] = useState<BrainSelection | null>(null);
  const [addMemoryOpen, setAddMemoryOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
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
    } catch {
      return null;
    }
  }, []);

  // ------------------------------------------------------------ actions
  const handleNavigate = useCallback((next: ViewId) => {
    setView(next);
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
            project={activeProject}
            boot={boot}
            refreshKey={refreshKey}
            onNavigate={handleNavigate}
            onOpenBrain={handleOpenBrain}
            onAddMemory={handleAddMemory}
            onSeedDemo={handleSeedDemo}
          />
        );
      case 'brain':
        return (
          <Suspense
            fallback={
              <div className="view">
                <div className="glass panel-card p3-loading">
                  <Spinner size={18} /> {t('common.loading')}
                </div>
              </div>
            }
          >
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
          </Suspense>
        );
      case 'context':
        return <ContextLabView project={activeProject} refreshKey={refreshKey} onRefresh={handleRefresh} />;
      case 'truth':
        return <TruthLedgerView project={activeProject} refreshKey={refreshKey} />;
      case 'checkpoints':
        return <CheckpointsView project={activeProject} refreshKey={refreshKey} onRefresh={handleRefresh} />;
      case 'workspace':
        return <WorkspaceView project={activeProject} refreshKey={refreshKey} onRefresh={handleRefresh} />;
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
        aria-label={t(item.labelKey)}
      >
        <Icon size={17} aria-hidden="true" />
        <span>{t(item.labelKey)}</span>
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

      <main className={cx('app-main', `view-${view}`)} id="main-content">
        {showOnboarding ? (
          <OnboardingView
            onOpenProject={handleOpenProjectByPath}
            onSeedDemo={handleSeedDemo}
            onNavigate={handleNavigate}
          />
        ) : (
          renderView()
        )}
      </main>

      {activeProject && (
        <AddMemoryModal
          open={addMemoryOpen}
          onClose={() => setAddMemoryOpen(false)}
          projectId={activeProject.id}
          onCreated={handleMemoryCreated}
        />
      )}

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
