import { useState } from 'react';
import type { FormEvent } from 'react';
import { ArrowRight, FolderOpen, Plug, ShieldCheck, Sparkles } from 'lucide-react';
import { BrandMark, Spinner } from '../components/ui';
import { useI18n } from '../i18n';
import { useToast } from '../toast';
import type { Project, ViewId } from '../types';
import { readRecentPaths, rememberRecentPath, userError } from '../utils';

export function OnboardingView({
  onOpenProject,
  onSeedDemo,
  onNavigate,
}: {
  onOpenProject: (path: string) => Promise<Project>;
  onSeedDemo: () => Promise<void>;
  onNavigate: (view: ViewId) => void;
}) {
  const { t } = useI18n();
  const { toast } = useToast();
  const [path, setPath] = useState('');
  const [opening, setOpening] = useState(false);
  const [openError, setOpenError] = useState<string | null>(null);
  const [demoBusy, setDemoBusy] = useState(false);
  // UX-3A (Stage A only, no dialog capability): recents from localStorage.
  const [recents, setRecents] = useState<string[]>(() => readRecentPaths(5));

  const openPath = async (raw: string) => {
    if (opening) return;
    const trimmed = raw.trim();
    if (!trimmed) {
      setOpenError(t('error.pathEmpty'));
      return;
    }
    // Inline validation mirroring backend limits; backend remains authoritative.
    const looksAbsolute = trimmed.startsWith('/') || trimmed.startsWith('~/') || /^[A-Za-z]:[\\/]/.test(trimmed);
    if (!looksAbsolute || trimmed.length > 4096 || /[\r\n]/.test(trimmed)) {
      setOpenError(t('onboarding.pathInvalid'));
      return;
    }
    setOpening(true);
    setOpenError(null);
    try {
      await onOpenProject(trimmed);
      setRecents(rememberRecentPath(trimmed, 5));
    } catch (err) {
      setOpenError(userError(err, t));
    } finally {
      setOpening(false);
    }
  };

  const handleOpen = (event: FormEvent) => {
    event.preventDefault();
    void openPath(path);
  };

  const handleDemo = async () => {
    if (demoBusy) return;
    setDemoBusy(true);
    try {
      await onSeedDemo();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setDemoBusy(false);
    }
  };

  return (
    <div className="onboarding">
      <div className="onboarding-glow" aria-hidden="true" />
      <div className="onboarding-inner">
        <div className="onboarding-brand">
          <BrandMark size={64} />
        </div>
        <p className="onboarding-eyebrow">{t('onboarding.eyebrow')}</p>
        <h1 className="onboarding-title">{t('onboarding.title')}</h1>
        <p className="onboarding-subtitle">{t('onboarding.subtitle')}</p>

        <div className="onboarding-grid">
          <article className="onboarding-card glass onboarding-card-primary">
            <span className="onboarding-icon" style={{ color: '#a78bfa', background: '#8b5cf61f', borderColor: '#8b5cf644' }} aria-hidden="true">
              <FolderOpen size={20} />
            </span>
            <h2>{t('onboarding.openTitle')}</h2>
            <p>{t('onboarding.openDesc')}</p>
            <form className="onboarding-form" onSubmit={handleOpen}>
              <label className="sr-only" htmlFor="onboarding-path">
                {t('project.pathLabel')}
              </label>
              <input
                id="onboarding-path"
                className="input mono-input"
                type="text"
                value={path}
                onChange={(e) => {
                  setPath(e.target.value);
                  if (openError) setOpenError(null);
                }}
                placeholder={t('project.pathPlaceholder')}
                autoComplete="off"
                spellCheck={false}
              />
              <button type="submit" className="btn btn-primary" disabled={opening}>
                {opening ? <Spinner size={15} /> : <FolderOpen size={15} aria-hidden="true" />}
                {opening ? t('project.opening') : t('onboarding.openBtn')}
              </button>
            </form>
            <p className="onboarding-desc">{t('onboarding.pathHint')}</p>
            {recents.length > 0 && (
              <div className="onboarding-recents">
                <p className="onboarding-desc">{t('onboarding.recentTitle')}</p>
                {recents.map((r) => (
                  <button
                    key={r}
                    type="button"
                    className="btn btn-ghost onboarding-action"
                    disabled={opening}
                    onClick={() => {
                      setPath(r);
                      setOpenError(null);
                      void openPath(r);
                    }}
                  >
                    {r}
                  </button>
                ))}
              </div>
            )}
            {openError && (
              <div className="inline-error" role="alert">
                {openError}
              </div>
            )}
          </article>

          <article className="onboarding-card glass">
            <span className="onboarding-icon" style={{ color: '#22d3ee', background: '#22d3ee1f', borderColor: '#22d3ee44' }} aria-hidden="true">
              <Plug size={20} />
            </span>
            <h2>{t('onboarding.connectTitle')}</h2>
            <p>{t('onboarding.connectDesc')}</p>
            <button type="button" className="btn btn-ghost onboarding-action" onClick={() => onNavigate('connect')}>
              {t('onboarding.connectBtn')}
              <ArrowRight size={15} aria-hidden="true" />
            </button>
          </article>

          <article className="onboarding-card glass">
            <span className="onboarding-icon" style={{ color: '#f59e0b', background: '#f59e0b1f', borderColor: '#f59e0b44' }} aria-hidden="true">
              <Sparkles size={20} />
            </span>
            <h2>{t('onboarding.demoTitle')}</h2>
            <p>{t('onboarding.demoDesc')}</p>
            <button
              type="button"
              className="btn btn-ghost onboarding-action"
              onClick={() => void handleDemo()}
              disabled={demoBusy}
            >
              {demoBusy ? <Spinner size={15} /> : <Sparkles size={15} aria-hidden="true" />}
              {demoBusy ? t('onboarding.demoLoading') : t('onboarding.demoBtn')}
            </button>
          </article>
        </div>

        <p className="onboarding-note">
          <ShieldCheck size={15} aria-hidden="true" />
          <span>{t('onboarding.localNote')}</span>
        </p>
      </div>
    </div>
  );
}
