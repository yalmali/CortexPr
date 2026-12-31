import { useCallback, useEffect, useState } from 'react';
import {
  Boxes,
  Check,
  Code2,
  Command,
  Cpu,
  Database,
  Download,
  FolderOpen,
  Globe,
  Info,
  Keyboard,
  Library,
  Layers,
  RotateCcw,
  ShieldCheck,
  SlidersHorizontal,
  Wrench,
} from 'lucide-react';
import { api } from '../api';
import { CopyButton, PageHeader } from '../components/ui';
import { ConfirmModal } from '../components/ConfirmModal';
import { CodePanel } from '../components/p3/CodePanel';
import { ExtensionsPanel } from '../components/p3/ExtensionsPanel';
import { FeaturesPanel } from '../components/p3/FeaturesPanel';
import { SkillsPanel } from '../components/p3/SkillsPanel';
import { RollingPanel } from '../components/p3/RollingPanel';
import { useI18n, type Lang } from '../i18n';
import { useToast } from '../toast';
import type { Boot, DiagnosticsExportOutcome, Project, StorageOptimizeReport } from '../types';
import { cx, formatBytes, formatNumber, userError } from '../utils';

// The licence asks for this credit where people can see it (see NOTICE).
const BRAIN_CREDIT =
  'Kristen Browne; Heidi Schlehlein. 2023. 3D Reference Organ for Brain, Male v1.3. https://doi.org/10.48539/HBM929.XKCL.339.';

export type SettingsTab = 'general' | 'features' | 'skills' | 'code' | 'extensions' | 'rolling';
const SETTINGS_TAB_KEY = 'cortex.settingsTab';

const LANG_OPTIONS: Array<{ id: Lang; label: string; code: string }> = [
  { id: 'en', label: 'English', code: 'EN' },
  { id: 'tr', label: 'Türkçe', code: 'TR' },
];

function GeneralPanel({
  boot,
  onResetPreferences,
}: {
  boot: Boot;
  onResetPreferences: () => void;
}) {
  const { t, lang, setLang } = useI18n();
  const { toast } = useToast();
  const [storageBusy, setStorageBusy] = useState(false);
  const [storageReport, setStorageReport] = useState<StorageOptimizeReport | null>(null);
  const [diagBusy, setDiagBusy] = useState(false);
  const [diagOutcome, setDiagOutcome] = useState<DiagnosticsExportOutcome | null>(null);

  const [resetOpen, setResetOpen] = useState(false);

  const handleReset = () => {
    setResetOpen(false);
    onResetPreferences();
    toast('success', t('settings.resetDone'));
  };

  const handleOptimize = async () => {
    setStorageBusy(true);
    try {
      const rep = await api.optimizeStorage();
      setStorageReport(rep);
      toast('success', t('p3.storage.done', { saved: formatBytes(Math.max(0, rep.savedBytes), lang) }));
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setStorageBusy(false);
    }
  };

  const handleDiagnosticsExport = async () => {
    setDiagBusy(true);
    try {
      const outcome = await api.diagnosticsExport();
      setDiagOutcome(outcome);
      toast('success', t('settings.diagnosticsDone', { file: outcome.fileName, bytes: formatBytes(outcome.bytes, lang) }));
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setDiagBusy(false);
    }
  };

  return (
    <>
      <div className="settings-grid">
        <div className="settings-col">
          <section className="glass panel-card settings-card">
            <div className="settings-card-head">
              <span className="settings-icon" style={{ color: '#22d3ee', background: '#22d3ee1a', borderColor: '#22d3ee3a' }} aria-hidden="true">
                <Globe size={17} />
              </span>
              <div>
                <h2 className="section-title section-title-sm">{t('settings.language')}</h2>
                <p className="section-subtitle">{t('settings.languageDesc')}</p>
              </div>
            </div>
            <div className="lang-options" role="radiogroup" aria-label={t('settings.language')}>
              {LANG_OPTIONS.map((opt) => {
                const active = lang === opt.id;
                return (
                  <button
                    key={opt.id}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    className={cx('lang-option', active && 'is-active')}
                    onClick={() => setLang(opt.id)}
                  >
                    <span className="lang-code">{opt.code}</span>
                    <span className="lang-label">{opt.label}</span>
                    <span className="lang-check" aria-hidden="true">
                      {active && <Check size={14} />}
                    </span>
                  </button>
                );
              })}
            </div>
          </section>

          <section className="glass panel-card settings-card">
            <div className="settings-card-head">
              <span className="settings-icon" style={{ color: '#a78bfa', background: '#8b5cf61a', borderColor: '#8b5cf63a' }} aria-hidden="true">
                <Keyboard size={17} />
              </span>
              <div>
                <h2 className="section-title section-title-sm">{t('settings.shortcuts')}</h2>
                <p className="section-subtitle">{t('settings.shortcutsDesc')}</p>
              </div>
            </div>
            <ul className="shortcut-list">
              <li>
                <span>{t('settings.scPalette')}</span>
                <span className="kbd-group">
                  <kbd>Ctrl</kbd>
                  <span className="kbd-or">/</span>
                  <kbd>⌘</kbd>
                  <kbd>K</kbd>
                </span>
              </li>
              <li>
                <span>{t('settings.scClose')}</span>
                <span className="kbd-group">
                  <kbd>Esc</kbd>
                </span>
              </li>
              <li>
                <span>{t('settings.scSearch')}</span>
                <span className="kbd-group">
                  <kbd>↑</kbd>
                  <kbd>↓</kbd>
                  <kbd>↵</kbd>
                </span>
              </li>
              <li>
                <span>{t('settings.scPaletteNav')}</span>
                <span className="kbd-group">
                  <kbd>↑</kbd>
                  <kbd>↓</kbd>
                  <kbd>↵</kbd>
                </span>
              </li>
            </ul>
          </section>

          <section className="glass panel-card settings-card">
            <div className="settings-card-head">
              <span className="settings-icon" style={{ color: '#f59e0b', background: '#f59e0b1a', borderColor: '#f59e0b3a' }} aria-hidden="true">
                <RotateCcw size={17} />
              </span>
              <div>
                <h2 className="section-title section-title-sm">{t('settings.reset')}</h2>
                <p className="section-subtitle">{t('settings.resetDesc')}</p>
              </div>
            </div>
            <button type="button" className="btn btn-ghost" onClick={() => setResetOpen(true)}>
              <RotateCcw size={15} aria-hidden="true" />
              {t('settings.resetBtn')}
            </button>
            <ConfirmModal
              open={resetOpen}
              title={t('settings.resetBtn')}
              confirmLabel={t('settings.resetBtn')}
              onConfirm={handleReset}
              onCancel={() => setResetOpen(false)}
            >
              <p>{t('settings.resetDesc')}</p>
            </ConfirmModal>
          </section>
        </div>

        <div className="settings-col">
          <section className="glass panel-card settings-card">
            <div className="settings-card-head">
              <span className="settings-icon" style={{ color: '#34d399', background: '#34d3991a', borderColor: '#34d3993a' }} aria-hidden="true">
                <Database size={17} />
              </span>
              <div>
                <h2 className="section-title section-title-sm">{t('settings.data')}</h2>
                <p className="section-subtitle">{t('settings.dataDesc')}</p>
              </div>
            </div>

            <div className="setting-rows">
              <div className="setting-row">
                <span className="setting-key">
                  <FolderOpen size={14} aria-hidden="true" />
                  {t('settings.dataDir')}
                </span>
                <span className="setting-val setting-val-path">
                  <code>{boot.dataDir}</code>
                  <CopyButton text={boot.dataDir} iconOnly title={t('common.copy')} />
                </span>
              </div>
              <div className="setting-row">
                <span className="setting-key">
                  <Database size={14} aria-hidden="true" />
                  {t('settings.dbSize')}
                </span>
                <span className="setting-val">{formatBytes(boot.dbBytes, lang)}</span>
              </div>
              <div className="setting-row setting-row-block">
                <span className="setting-key">
                  <Cpu size={14} aria-hidden="true" />
                  {t('settings.embedding')}
                </span>
                <span className="setting-val">
                  {t('settings.embeddingValue', { model: boot.embeddingModel, dim: boot.embeddingDim })}
                </span>
                <p className="setting-hint">{t('settings.embeddingDesc')}</p>
              </div>
              <div className="setting-row setting-row-block">
                <span className="setting-key">
                  <Wrench size={14} aria-hidden="true" />
                  {t('settings.mcp')}
                </span>
                <span className="setting-val">
                  {t('settings.mcpTools', { count: boot.mcpToolCount })} •{' '}
                  {t('settings.mcpTokens', { tokens: formatNumber(boot.mcpToolTokens, lang) })}
                </span>
                <p className="setting-hint">{t('settings.mcpDesc')}</p>
              </div>
            </div>

            <div className="p3-storage-row">
              <button type="button" className="btn btn-ghost btn-sm" disabled={storageBusy} onClick={() => void handleOptimize()}>
                <Database size={14} aria-hidden="true" />
                {t('p3.storage.optimize')}
              </button>
              <span className="p3-muted">
                {storageReport
                  ? t('p3.storage.result', {
                      before: formatBytes(storageReport.dbBytesBefore, lang),
                      after: formatBytes(storageReport.dbBytesAfter, lang),
                      requantized: storageReport.embeddingsRequantized,
                    })
                  : t('p3.storage.desc')}
              </span>
            </div>

            <div className="security-note">
              <ShieldCheck size={15} aria-hidden="true" />
              <span>{t('settings.localNote')}</span>
            </div>
          </section>

          <section className="glass panel-card settings-card">
            <div className="settings-card-head">
              <span className="settings-icon" style={{ color: '#38bdf8', background: '#0ea5e91a', borderColor: '#0ea5e93a' }} aria-hidden="true">
                <Download size={17} />
              </span>
              <div>
                <h2 className="section-title section-title-sm">{t('settings.diagnostics')}</h2>
                <p className="section-subtitle">{t('settings.diagnosticsDesc')}</p>
              </div>
            </div>
            <div className="p3-storage-row">
              <button type="button" className="btn btn-ghost btn-sm" disabled={diagBusy} onClick={() => void handleDiagnosticsExport()}>
                <Download size={14} aria-hidden="true" />
                {t('settings.diagnosticsBtn')}
              </button>
              <span className="p3-muted">
                {diagOutcome
                  ? t('settings.diagnosticsDone', { file: diagOutcome.fileName, bytes: formatBytes(diagOutcome.bytes, lang) })
                  : t('settings.diagnosticsHint')}
              </span>
            </div>
            {diagOutcome && (
              <div className="setting-rows">
                <div className="setting-row">
                  <span className="setting-key">{t('settings.diagnosticsPath')}</span>
                  <span className="setting-val setting-val-path">
                    <code>{diagOutcome.path}</code>
                    <CopyButton text={diagOutcome.path} iconOnly title={t('common.copy')} />
                  </span>
                </div>
              </div>
            )}
            <div className="security-note">
              <ShieldCheck size={15} aria-hidden="true" />
              <span>{t('settings.diagnosticsPrivacy')}</span>
            </div>
          </section>

          <section className="glass panel-card settings-card">
            <div className="settings-card-head">
              <span className="settings-icon" style={{ color: '#8b5cf6', background: '#8b5cf61a', borderColor: '#8b5cf63a' }} aria-hidden="true">
                <Info size={17} />
              </span>
              <div>
                <h2 className="section-title section-title-sm">{t('settings.about')}</h2>
                <p className="section-subtitle">{t('settings.aboutDesc')}</p>
                <p className="section-subtitle">{t('settings.credits', { credit: BRAIN_CREDIT })}</p>
              </div>
            </div>
            <div className="about-rows">
              <div className="about-row">
                <span>{t('settings.version')}</span>
                <code>v{boot.version}</code>
              </div>
              <div className="about-row">
                <span>{t('settings.license')}</span>
                <span>{t('settings.licenseValue')}</span>
              </div>
              <div className="about-row">
                <span>{t('nav.brain')} / {t('nav.connect')}</span>
                <span className="about-brand">
                  <Command size={13} aria-hidden="true" /> Cortex Desktop
                </span>
              </div>
            </div>
          </section>
        </div>
      </div>
    </>
  );
}
const TABS: Array<{ id: SettingsTab; icon: typeof SlidersHorizontal; labelKey: 'p3.tab.general' | 'p3.tab.features' | 'p3.tab.skills' | 'p3.tab.code' | 'p3.tab.extensions' | 'p3.tab.rolling' }> = [
  { id: 'general', icon: Globe, labelKey: 'p3.tab.general' },
  { id: 'features', icon: SlidersHorizontal, labelKey: 'p3.tab.features' },
  { id: 'skills', icon: Library, labelKey: 'p3.tab.skills' },
  { id: 'code', icon: Code2, labelKey: 'p3.tab.code' },
  { id: 'extensions', icon: Boxes, labelKey: 'p3.tab.extensions' },
  { id: 'rolling', icon: Layers, labelKey: 'p3.tab.rolling' },
];

const TAB_IDS: SettingsTab[] = ['general', 'features', 'skills', 'code', 'extensions', 'rolling'];

function readStoredTab(): SettingsTab {
  try {
    const stored = localStorage.getItem(SETTINGS_TAB_KEY);
    if (stored && (TAB_IDS as string[]).includes(stored)) return stored as SettingsTab;
  } catch {
    /* storage unavailable */
  }
  return 'general';
}

export function SettingsView({
  boot,
  project,
  onResetPreferences,
}: {
  boot: Boot;
  project: Project | null;
  onResetPreferences: () => void;
}) {
  const { t } = useI18n();
  const [tab, setTabState] = useState<SettingsTab>(readStoredTab);

  const selectTab = useCallback((next: SettingsTab) => {
    setTabState(next);
    try {
      localStorage.setItem(SETTINGS_TAB_KEY, next);
    } catch {
      /* storage unavailable */
    }
  }, []);

  // Allow the command palette / Overview shortcuts to open a specific tab.
  useEffect(() => {
    const onOpenTab = (event: Event) => {
      const detail = (event as CustomEvent<string>).detail;
      if (detail && (TAB_IDS as string[]).includes(detail)) selectTab(detail as SettingsTab);
    };
    window.addEventListener('cortex:settings-tab', onOpenTab);
    return () => window.removeEventListener('cortex:settings-tab', onOpenTab);
  }, [selectTab]);

  const moveTab = (index: number, delta: number | 'home' | 'end') => {
    const nextIndex =
      delta === 'home'
        ? 0
        : delta === 'end'
          ? TABS.length - 1
          : (index + delta + TABS.length) % TABS.length;
    const next = TABS[nextIndex];
    selectTab(next.id);
    window.requestAnimationFrame(() => document.getElementById(`p3-tab-${next.id}`)?.focus());
  };

  return (
    <div className="view view-settings">
      <PageHeader title={t('settings.title')} subtitle={t('p3.settings.subtitle')} />

      <div className="p3-tabs" role="tablist" aria-label={t('p3.tabsLabel')}>
        {TABS.map(({ id, icon: Icon, labelKey }, index) => (
          <button
            key={id}
            id={`p3-tab-${id}`}
            type="button"
            role="tab"
            aria-selected={tab === id}
            aria-controls={`p3-panel-${id}`}
            tabIndex={tab === id ? 0 : -1}
            className={cx('p3-tab', tab === id && 'is-active')}
            onClick={() => selectTab(id)}
            onKeyDown={(event) => {
              if (event.key === 'ArrowRight') {
                event.preventDefault();
                moveTab(index, 1);
              } else if (event.key === 'ArrowLeft') {
                event.preventDefault();
                moveTab(index, -1);
              } else if (event.key === 'Home') {
                event.preventDefault();
                moveTab(index, 'home');
              } else if (event.key === 'End') {
                event.preventDefault();
                moveTab(index, 'end');
              }
            }}
          >
            <Icon size={15} aria-hidden="true" />
            {t(labelKey)}
          </button>
        ))}
      </div>

      <div
        className="p3-tabpanel"
        role="tabpanel"
        id={`p3-panel-${tab}`}
        aria-labelledby={`p3-tab-${tab}`}
        tabIndex={0}
      >
        {tab === 'general' && <GeneralPanel boot={boot} onResetPreferences={onResetPreferences} />}
        {tab === 'features' && <FeaturesPanel />}
        {tab === 'skills' && <SkillsPanel project={project} />}
        {tab === 'code' && <CodePanel project={project} />}
        {tab === 'extensions' && <ExtensionsPanel />}
        {tab === 'rolling' && <RollingPanel project={project} />}
      </div>
    </div>
  );
}
