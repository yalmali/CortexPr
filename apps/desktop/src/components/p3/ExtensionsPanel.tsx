import { useCallback, useEffect, useState } from 'react';
import {
  Boxes,
  Download,
  ExternalLink,
  PlugZap,
  Plus,
  Trash2,
  Unplug,
} from 'lucide-react';
import { api } from '../../api';
import { useI18n, type TKey } from '../../i18n';
import { useToast } from '../../toast';
import type { ExtensionActionReport, ExtensionInfo, JsonValue } from '../../types';
import { cx, normalizeError, userError } from '../../utils';
import { ConfirmModal, } from '../ConfirmModal';
import { ExternalLink as UiExternalLink, InlineError, Spinner, Switch } from '../ui';

const ENTRY_TEMPLATE = '{\n  "type": "local",\n  "command": ["my-mcp-server", "serve"]\n}';

const STATUS_KEYS: Record<string, TKey> = {
  not_installed: 'p3.ext.status.not_installed',
  installed: 'p3.ext.status.installed',
  integrated: 'p3.ext.status.integrated',
  ready: 'p3.ext.status.ready',
  error: 'p3.ext.status.error',
};

export function ExtensionsPanel() {
  const { t } = useI18n();
  const { toast } = useToast();
  const [items, setItems] = useState<ExtensionInfo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [plan, setPlan] = useState<{ id: string; text: string } | null>(null);
  const [report, setReport] = useState<ExtensionActionReport | null>(null);
  const [removeTarget, setRemoveTarget] = useState<ExtensionInfo | null>(null);
  const [addOpen, setAddOpen] = useState(false);
  const [form, setForm] = useState({ id: '', name: '', description: '', sourceUrl: '', entry: ENTRY_TEMPLATE });
  const [formError, setFormError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setError(null);
    try {
      setItems(await api.extensionsList());
    } catch (err) {
      setError(normalizeError(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const applyReport = (rep: ExtensionActionReport) => {
    setReport(rep);
    toast('success', rep.message);
    void load();
  };

  const askInstallPlan = async (ext: ExtensionInfo) => {
    setBusy(`plan:${ext.id}`);
    try {
      const text = await api.extensionInstallPlan(ext.id);
      setPlan({ id: ext.id, text });
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const confirmInstall = async (id: string) => {
    setBusy(`install:${id}`);
    try {
      const rep = await api.extensionInstall(id);
      setPlan(null);
      applyReport(rep);
    } catch (err) {
      const msg = normalizeError(err);
      toast('error', msg);
      setPlan(null);
      void load();
    } finally {
      setBusy(null);
    }
  };

  const run = async (id: string, label: string, fn: () => Promise<ExtensionActionReport>) => {
    setBusy(`${label}:${id}`);
    try {
      applyReport(await fn());
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const toggleEnabled = async (ext: ExtensionInfo, next: boolean) => {
    setBusy(`toggle:${ext.id}`);
    try {
      await api.extensionSetEnabled(ext.id, next);
      await load();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const confirmRemove = async () => {
    if (!removeTarget) return;
    const target = removeTarget;
    setBusy(`remove:${target.id}`);
    try {
      await api.extensionRemove(target.id);
      toast('success', t('p3.ext.removed'));
      setRemoveTarget(null);
      await load();
    } catch (err) {
      toast('error', userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const submitAdd = async (e: React.FormEvent) => {
    e.preventDefault();
    setFormError(null);
    let parsed: JsonValue;
    try {
      parsed = JSON.parse(form.entry) as JsonValue;
    } catch {
      setFormError(t('p3.ext.invalidJson'));
      return;
    }
    setBusy('add');
    try {
      await api.extensionAdd({
        id: form.id,
        name: form.name,
        description: form.description,
        sourceUrl: form.sourceUrl,
        mcpEntry: parsed,
      });
      toast('success', t('p3.ext.added'));
      setForm({ id: '', name: '', description: '', sourceUrl: '', entry: ENTRY_TEMPLATE });
      setAddOpen(false);
      await load();
    } catch (err) {
      setFormError(userError(err, t));
    } finally {
      setBusy(null);
    }
  };

  const statusKey = (ext: ExtensionInfo): TKey => STATUS_KEYS[ext.status] ?? 'p3.ext.status.ready';

  return (
    <div className="p3-panel">
      <section className="glass panel-card settings-card">
        <div className="p3-toolbar">
          <div className="settings-card-head">
            <span className="settings-icon" style={{ color: '#a78bfa', background: '#8b5cf61a', borderColor: '#8b5cf63a' }} aria-hidden="true">
              <Boxes size={17} />
            </span>
            <div>
              <h2 className="section-title section-title-sm">{t('p3.ext.title')}</h2>
              <p className="section-subtitle">{t('p3.ext.subtitle')}</p>
            </div>
          </div>
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            aria-expanded={addOpen}
            aria-controls="p3-ext-add-form"
            onClick={() => setAddOpen((v) => !v)}
          >
            <Plus size={14} aria-hidden="true" />
            {t('p3.ext.addBtn')}
          </button>
        </div>
        <p className="p3-setting-desc">{t('p3.ext.securityNote')}</p>
        <p className="p3-setting-desc">{t('p3.ext.enabledHint')}</p>
      </section>

      {addOpen && (
        <section className="glass panel-card settings-card">
          <h3 className="p3-subhead"><Plus size={14} aria-hidden="true" /> {t('p3.ext.addTitle')}</h3>
          <form id="p3-ext-add-form" className="p3-ext-form" onSubmit={(e) => void submitAdd(e)}>
            <div className="p3-form-row">
              <label className="field">
                <span className="field-label">{t('p3.ext.fieldId')}</span>
                <input className="input mono-input" value={form.id} onChange={(e) => setForm({ ...form, id: e.target.value })} placeholder="my-mcp" required autoFocus />
              </label>
              <label className="field">
                <span className="field-label">{t('p3.ext.fieldName')}</span>
                <input className="input" value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} placeholder="My MCP Server" required />
              </label>
              <label className="field">
                <span className="field-label">{t('p3.ext.fieldSource')}</span>
                <input className="input" value={form.sourceUrl} onChange={(e) => setForm({ ...form, sourceUrl: e.target.value })} placeholder="https://github.com/…" />
              </label>
            </div>
            <label className="field">
              <span className="field-label">{t('p3.ext.fieldDesc')}</span>
              <input className="input" value={form.description} onChange={(e) => setForm({ ...form, description: e.target.value })} />
            </label>
            <label className="field">
              <span className="field-label">{t('p3.ext.fieldEntry')}</span>
              <textarea className="input textarea mono-input" rows={6} value={form.entry} onChange={(e) => setForm({ ...form, entry: e.target.value })} spellCheck={false} />
              <span className="field-hint">{t('p3.ext.fieldEntryHint')}</span>
            </label>
            {formError && <p className="p3-form-error" role="alert">{formError}</p>}
            <div className="p3-actions">
              <button type="submit" className="btn btn-primary btn-sm" disabled={busy !== null}>
                {busy === 'add' && <Spinner size={13} />}
                {t('p3.ext.addSubmit')}
              </button>
              <button
                type="button"
                className="btn btn-ghost btn-sm"
                onClick={() => {
                  setFormError(null);
                  setAddOpen(false);
                }}
              >
                {t('common.cancel')}
              </button>
            </div>
          </form>
        </section>
      )}

      {error && <InlineError message={`${t('p3.loadError')} ${error}`} onRetry={() => void load()} />}
      {!items && !error && (
        <div className="glass panel-card p3-loading"><Spinner size={17} /> {t('common.loading')}</div>
      )}

      {items?.map((ext) => {
        const extBusy = busy?.endsWith(`:${ext.id}`) || busy === 'add';
        return (
          <article key={ext.id} className={cx('glass panel-card p3-ext-card', !ext.enabled && 'is-disabled')}>
            <div className="p3-skill-head">
              <div className="p3-skill-title">
                <h3>{ext.name}</h3>
                <span className={cx('p3-badge', ext.status === 'integrated' && 'p3-badge-green', ext.status === 'error' && 'p3-badge-rose')}>
                  {t(statusKey(ext))}
                </span>
                <span className="p3-badge p3-badge-violet">{ext.builtin ? t('p3.ext.builtin') : t('p3.ext.custom')}</span>
                <code className="p3-id">{ext.id}</code>
              </div>
              <span className="p3-switch-group">
                <span className="p3-switch-cap">{t('p3.ext.aiVisible')}</span>
                <Switch
                  checked={ext.enabled}
                  disabled={extBusy}
                  ariaLabel={`${t('p3.ext.aiVisible')}: ${ext.name}`}
                  onChange={(next) => void toggleEnabled(ext, next)}
                />
              </span>
            </div>
            <p className="p3-skill-desc">{ext.description}</p>
            <div className="p3-skill-meta">
              {ext.sourceUrl && (
                <UiExternalLink url={ext.sourceUrl}>
                  <ExternalLink size={12} aria-hidden="true" />
                  {t('p3.ext.source')}
                </UiExternalLink>
              )}
              {ext.binaryPath && <span className="p3-mono-ellipsis">{ext.binaryPath}</span>}
              {ext.detail && <span>{ext.detail}</span>}
            </div>
            {ext.installHint && ext.builtin && <p className="p3-setting-desc">{ext.installHint}</p>}
            {ext.mcpEntry && (
              <details className="p3-details">
                <summary>{t('p3.ext.entry')}</summary>
                <pre className="p3-code" tabIndex={0}>{JSON.stringify(ext.mcpEntry, null, 2)}</pre>
              </details>
            )}
            {plan?.id === ext.id && (
              <div className="p3-confirm p3-confirm-block" role="group" aria-live="polite">
                <strong>{t('p3.ext.confirmInstallTitle', { name: ext.name })}</strong>
                <pre className="p3-code" tabIndex={0}>{plan.text}</pre>
                <span>{t('p3.ext.confirmInstallHint')}</span>
                <div className="p3-actions">
                  <button type="button" className="btn btn-primary btn-sm" disabled={extBusy} onClick={() => void confirmInstall(ext.id)}>
                    {busy === `install:${ext.id}` ? <Spinner size={13} /> : <Download size={13} aria-hidden="true" />}
                    {t('p3.ext.confirmInstall')}
                  </button>
                  <button type="button" className="btn btn-ghost btn-sm" disabled={extBusy} onClick={() => setPlan(null)}>
                    {t('common.cancel')}
                  </button>
                </div>
              </div>
            )}
            <div className="p3-actions p3-ext-actions">
              {ext.canInstall && !plan && (
                <button type="button" className="btn btn-primary btn-sm" disabled={extBusy} onClick={() => void askInstallPlan(ext)}>
                  {busy === `plan:${ext.id}` ? <Spinner size={13} /> : <Download size={13} aria-hidden="true" />}
                  {t('p3.ext.install')}
                </button>
              )}
              {ext.installed && !ext.integrated && (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={extBusy}
                  onClick={() => void run(ext.id, 'integrate', () => api.extensionIntegrate(ext.id))}
                >
                  {busy === `integrate:${ext.id}` ? <Spinner size={13} /> : <PlugZap size={13} aria-hidden="true" />}
                  {t('p3.ext.integrate')}
                </button>
              )}
              {ext.integrated && (
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  disabled={extBusy}
                  onClick={() => void run(ext.id, 'unintegrate', () => api.extensionUnintegrate(ext.id))}
                >
                  {busy === `unintegrate:${ext.id}` ? <Spinner size={13} /> : <Unplug size={13} aria-hidden="true" />}
                  {t('p3.ext.unintegrate')}
                </button>
              )}
              {!ext.builtin && ext.canRemove && (
                <button type="button" className="btn-text-danger" disabled={extBusy} onClick={() => setRemoveTarget(ext)}>
                  <Trash2 size={13} aria-hidden="true" />
                  {t('p3.ext.remove')}
                </button>
              )}
              {ext.integrated && ext.mcpEntry === null && (
                <span className="p3-muted">{t('p3.ext.notInstalled')}</span>
              )}
            </div>
          </article>
        );
      })}

      <ConfirmModal
        open={removeTarget !== null}
        title={t('p3.ext.deleteTitle', { name: removeTarget?.name ?? '' })}
        confirmLabel={t('p3.ext.remove')}
        cancelLabel={t('common.cancel')}
        tone="danger"
        busy={busy !== null}
        onConfirm={() => void confirmRemove()}
        onCancel={() => {
          if (busy === null) setRemoveTarget(null);
        }}
      >
        <p>{t('p3.ext.deleteBody')}</p>
      </ConfirmModal>

      {report && (
        <section className="glass panel-card p3-report-card">
          <h3 className="p3-subhead">{t('p3.ext.lastAction')}</h3>
          <p className="p3-report">{report.message}</p>
          {report.backupPath && <p className="p3-muted">{t('p3.ext.backup')}: <code>{report.backupPath}</code></p>}
          {report.output && (
            <details className="p3-details">
              <summary>{t('p3.ext.output')}</summary>
              <pre className="p3-code" tabIndex={0}>{report.output}</pre>
            </details>
          )}
        </section>
      )}
    </div>
  );
}
