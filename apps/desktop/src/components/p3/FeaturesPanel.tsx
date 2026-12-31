import { useCallback, useEffect, useMemo, useState } from 'react';
import { Check, RotateCcw, SlidersHorizontal } from 'lucide-react';
import { api } from '../../api';
import { SETTING_TR } from '../../settingText';
import { useI18n, type TKey } from '../../i18n';
import { useToast } from '../../toast';
import type { SettingItem } from '../../types';
import { cx, formatNumber, normalizeError, userError } from '../../utils';
import { InlineError, Spinner, Switch } from '../ui';

const CATEGORY_ORDER = ['context', 'code', 'skills', 'savings', 'capture', 'policy', 'tools', 'extensions', 'rolling', 'hooks', 'cache'];

const CATEGORY_KEYS: Record<string, TKey> = {
  context: 'p3.cat.context',
  code: 'p3.cat.code',
  skills: 'p3.cat.skills',
  savings: 'p3.cat.savings',
  capture: 'p3.cat.capture',
  policy: 'p3.cat.policy',
  tools: 'p3.cat.tools',
  extensions: 'p3.cat.extensions',
  rolling: 'p3.cat.rolling',
  hooks: 'p3.cat.hooks',
  cache: 'p3.cat.cache',
};

const SETTING_TEXT: Record<string, { label: TKey; desc: TKey }> = {
  'code.dependents_note': { label: 'p3.setting.code.dependents_note.label', desc: 'p3.setting.code.dependents_note.desc' },
  'hooks.file_notes': { label: 'p3.setting.hooks.file_notes.label', desc: 'p3.setting.hooks.file_notes.desc' },
  'hooks.related_tests': { label: 'p3.setting.hooks.related_tests.label', desc: 'p3.setting.hooks.related_tests.desc' },
  'rolling.enabled': { label: 'p3.setting.rolling.enabled.label', desc: 'p3.setting.rolling.enabled.desc' },
  'rolling.keep_tail_tokens': { label: 'p3.setting.rolling.keep_tail_tokens.label', desc: 'p3.setting.rolling.keep_tail_tokens.desc' },
  'rolling.max_summary_tokens': { label: 'p3.setting.rolling.max_summary_tokens.label', desc: 'p3.setting.rolling.max_summary_tokens.desc' },
  'rolling.rebase_after_blocks': { label: 'p3.setting.rolling.rebase_after_blocks.label', desc: 'p3.setting.rolling.rebase_after_blocks.desc' },
  'skills.include_project': { label: 'p3.setting.skills.include_project.label', desc: 'p3.setting.skills.include_project.desc' },
  'capture.review': { label: 'p3.setting.capture.review.label', desc: 'p3.setting.capture.review.desc' },
  'policy.write_globs': { label: 'p3.setting.policy.write_globs.label', desc: 'p3.setting.policy.write_globs.desc' },
  'policy.rollback_dry_run': { label: 'p3.setting.policy.rollback_dry_run.label', desc: 'p3.setting.policy.rollback_dry_run.desc' },
  'policy.require_preview': { label: 'p3.setting.policy.require_preview.label', desc: 'p3.setting.policy.require_preview.desc' },
};

function dependencyOf(key: string): string | null {
  switch (key) {
    case 'context.include_code':
    case 'code.auto_index':
    case 'code.auto_checkpoint':
    case 'code.max_file_kb':
      return 'code.enabled';
    case 'context.include_skills':
    case 'skills.suggest':
    case 'skills.max_suggestions':
    case 'skills.auto_scan':
    case 'skills.include_project':
      return 'skills.enabled';
    case 'rolling.keep_tail_tokens':
    case 'rolling.max_summary_tokens':
    case 'rolling.rebase_after_blocks':
      return 'rolling.enabled';
    default:
      return null;
  }
}

function sameValue(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

export function FeaturesPanel() {
  const { t, lang } = useI18n();
  const { toast } = useToast();
  const [items, setItems] = useState<SettingItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<Record<string, number | string>>({});
  const [filter, setFilter] = useState('');

  const load = useCallback(async () => {
    setError(null);
    try {
      const list = await api.settingsList();
      setItems(list);
    } catch (err) {
      setError(normalizeError(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const commit = useCallback(
    async (item: SettingItem, value: SettingItem['value']) => {
      setBusyKey(item.key);
      try {
        const list = await api.settingsSet(item.key, value);
        setItems(list);
        setDrafts((prev) => {
          const next = { ...prev };
          delete next[item.key];
          return next;
        });
        toast('success', t('p3.features.saved'));
      } catch (err) {
        toast('error', userError(err, t));
      } finally {
        setBusyKey(null);
      }
    },
    [t, toast],
  );

  const resetOne = useCallback(
    async (item: SettingItem) => {
      setBusyKey(item.key);
      try {
        const list = await api.settingsReset(item.key);
        setItems(list);
        setDrafts((prev) => {
          const next = { ...prev };
          delete next[item.key];
          return next;
        });
        toast('success', t('p3.features.resetDone'));
      } catch (err) {
        toast('error', userError(err, t));
      } finally {
        setBusyKey(null);
      }
    },
    [t, toast],
  );

  const textOf = useCallback(
    (item: SettingItem) => {
      const textKeys = SETTING_TEXT[item.key];
      const turkish = lang === 'tr' ? SETTING_TR[item.key] : undefined;
      return {
        label: textKeys ? t(textKeys.label) : (turkish?.label ?? item.label),
        description: textKeys ? t(textKeys.desc) : (turkish?.desc ?? item.description),
      };
    },
    [t, lang],
  );

  const grouped = useMemo(() => {
    const map = new Map<string, SettingItem[]>();
    const wanted = filter.trim().toLocaleLowerCase(lang);
    for (const item of items ?? []) {
      const { label, description } = textOf(item);
      if (!`${item.key} ${label} ${description}`.toLocaleLowerCase(lang).includes(wanted)) continue;
      const arr = map.get(item.category) ?? [];
      arr.push(item);
      map.set(item.category, arr);
    }
    const cats = Array.from(map.keys()).sort((a, b) => {
      const ia = CATEGORY_ORDER.indexOf(a);
      const ib = CATEGORY_ORDER.indexOf(b);
      return (ia === -1 ? 99 : ia) - (ib === -1 ? 99 : ib) || a.localeCompare(b);
    });
    return cats.map((cat) => ({ cat, rows: map.get(cat) ?? [] }));
  }, [items, filter, textOf, lang]);

  const catLabel = (cat: string) => {
    const key = CATEGORY_KEYS[cat];
    return key ? t(key) : cat.charAt(0).toUpperCase() + cat.slice(1);
  };

  return (
    <div className="p3-panel">
      <section className="glass panel-card p3-panel-intro">
        <div className="settings-card-head">
          <span className="settings-icon" style={{ color: '#22d3ee', background: '#22d3ee1a', borderColor: '#22d3ee3a' }} aria-hidden="true">
            <SlidersHorizontal size={17} />
          </span>
          <div>
            <h2 className="section-title section-title-sm">{t('p3.features.title')}</h2>
            <p className="section-subtitle">{t('p3.features.subtitle')}</p>
          </div>
        </div>
      </section>

      {error && <InlineError message={`${t('p3.loadError')} ${error}`} onRetry={() => void load()} />}

      {!items && !error && (
        <div className="glass panel-card p3-loading">
          <Spinner size={18} /> <span>{t('common.loading')}</span>
        </div>
      )}

      {items && (
        <input
          className="input"
          type="search"
          value={filter}
          placeholder={t('p3.features.search')}
          aria-label={t('p3.features.search')}
          onChange={(e) => setFilter(e.target.value)}
        />
      )}
      {items && grouped.length === 0 && (
        <p className="section-subtitle">{t('p3.features.noMatch')}</p>
      )}

      {items &&
        grouped.map(({ cat, rows }) => (
          <section key={cat} className="glass panel-card settings-card">
            <h3 className="section-title section-title-sm p3-group-title">{catLabel(cat)}</h3>
            <div className="p3-setting-list">
              {rows.map((item) => {
                const isDefault = sameValue(item.value, item.default);
                const busy = busyKey === item.key;
                const depKey = dependencyOf(item.key);
                const depOff =
                  depKey !== null && items.find((other) => other.key === depKey)?.value === false;
                const disabled = busy || depOff;
                const draft = drafts[item.key];
                const numericDraft = typeof draft === 'number' ? draft : undefined;
                const rangeValue = numericDraft ?? Number(item.value ?? item.defaultInt ?? 0);
                const secret = item.kind === 'secret';
                const saved = secret ? '' : String(item.value ?? '');
                const stringValue = draft !== undefined ? String(draft) : saved;
                const stringChanged = stringValue !== saved;
                const { label, description } = textOf(item);
                return (
                  <div key={item.key} className={cx('p3-setting-row', depOff && 'is-disabled')}>
                    <div className="p3-setting-info">
                      <div className="p3-setting-title">
                        <span>{label}</span>
                        <code className="p3-key">{item.key}</code>
                      </div>
                      <p className="p3-setting-desc">{description}</p>
                      {depOff && depKey && (
                        <p className="p3-dep-note">{t('p3.features.depends', { key: depKey })}</p>
                      )}
                    </div>
                    <div className="p3-setting-control">
                      {item.kind === 'bool' && (
                        <Switch
                          checked={Boolean(item.value)}
                          disabled={disabled}
                          ariaLabel={label}
                          onChange={(next) => void commit(item, next)}
                        />
                      )}
                      {item.kind === 'int' && (
                        <div className="p3-int-control">
                          <input
                            className="range p3-range"
                            type="range"
                            min={item.minInt}
                            max={item.maxInt}
                            step={1}
                            value={rangeValue}
                            disabled={disabled}
                            aria-label={label}
                            onChange={(e) =>
                              setDrafts((prev) => ({ ...prev, [item.key]: Number(e.target.value) }))
                            }
                          />
                          <span className="field-output">{formatNumber(rangeValue, lang)}</span>
                          {numericDraft !== undefined && numericDraft !== Number(item.value) && (
                            <button
                              type="button"
                              className="btn btn-primary btn-sm"
                              disabled={disabled}
                              onClick={() => void commit(item, numericDraft)}
                            >
                              <Check size={13} aria-hidden="true" />
                              {t('p3.apply')}
                            </button>
                          )}
                        </div>
                      )}
                      {(item.kind === 'string' || secret) && (
                        <div className="p3-int-control">
                          <input
                            className="input"
                            type={secret ? 'password' : 'text'}
                            autoComplete="off"
                            style={{ width: '220px' }}
                            value={stringValue}
                            disabled={disabled}
                            aria-label={label}
                            placeholder={secret ? t(item.value ? 'p3.features.keyKept' : 'p3.features.keyMissing') : String(item.default ?? '')}
                            onChange={(e) =>
                              setDrafts((prev) => ({ ...prev, [item.key]: e.target.value }))
                            }
                          />
                          {stringChanged && (
                            <button
                              type="button"
                              className="btn btn-primary btn-sm"
                              disabled={disabled}
                              onClick={() => void commit(item, stringValue)}
                            >
                              <Check size={13} aria-hidden="true" />
                              {t('p3.apply')}
                            </button>
                          )}
                        </div>
                      )}
                      {!isDefault && (
                        <button
                          type="button"
                          className="btn btn-ghost btn-sm p3-reset-btn"
                          disabled={disabled}
                          onClick={() => void resetOne(item)}
                          title={t('p3.features.resetOne')}
                          aria-label={`${t('p3.features.resetOne')}: ${label}`}
                        >
                          <RotateCcw size={13} aria-hidden="true" />
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          </section>
        ))}
    </div>
  );
}
