import {
  Check,
  Command,
  Cpu,
  Database,
  FolderOpen,
  Globe,
  Info,
  Keyboard,
  RotateCcw,
  ShieldCheck,
  Wrench,
} from 'lucide-react';
import { CopyButton, PageHeader } from '../components/ui';
import { useI18n, type Lang } from '../i18n';
import { useToast } from '../toast';
import type { Boot } from '../types';
import { cx, formatBytes, formatNumber } from '../utils';

const LANG_OPTIONS: Array<{ id: Lang; label: string; code: string }> = [
  { id: 'en', label: 'English', code: 'EN' },
  { id: 'tr', label: 'Türkçe', code: 'TR' },
];

export function SettingsView({
  boot,
  onResetPreferences,
}: {
  boot: Boot;
  onResetPreferences: () => void;
}) {
  const { t, lang, setLang } = useI18n();
  const { toast } = useToast();

  const handleReset = () => {
    onResetPreferences();
    toast('success', t('settings.resetDone'));
  };

  return (
    <div className="view view-settings">
      <PageHeader title={t('settings.title')} subtitle={t('settings.subtitle')} />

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
            <button type="button" className="btn btn-ghost" onClick={handleReset}>
              <RotateCcw size={15} aria-hidden="true" />
              {t('settings.resetBtn')}
            </button>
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

            <div className="security-note">
              <ShieldCheck size={15} aria-hidden="true" />
              <span>{t('settings.localNote')}</span>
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
    </div>
  );
}
