import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  ArrowRight,
  Boxes,
  Code2,
  History,
  Layers,
  LayoutDashboard,
  Library,
  Network,
  Plug,
  ScanLine,
  Scale,
  Search,
  Settings,
  SlidersHorizontal,
  type LucideIcon,
} from 'lucide-react';
import { api } from '../api';
import { useI18n, type TKey } from '../i18n';
import type { Project, SearchLite, ViewId } from '../types';
import { cx, normalizeError } from '../utils';
import { KindPill, Spinner, holdBackground } from './ui';

interface NavItem {
  view: ViewId;
  labelKey: TKey;
  icon: LucideIcon;
}

const NAV_ITEMS: NavItem[] = [
  { view: 'overview', labelKey: 'nav.overview', icon: LayoutDashboard },
  { view: 'brain', labelKey: 'nav.brain', icon: Network },
  { view: 'context', labelKey: 'nav.context', icon: Layers },
  { view: 'truth', labelKey: 'nav.truth', icon: Scale },
  { view: 'checkpoints', labelKey: 'nav.checkpoints', icon: History },
  { view: 'workspace', labelKey: 'nav.workspace', icon: ScanLine },
  { view: 'connect', labelKey: 'nav.connect', icon: Plug },
  { view: 'settings', labelKey: 'nav.settings', icon: Settings },
];

type SettingsTabId = 'general' | 'features' | 'skills' | 'code' | 'extensions' | 'rolling';

const SETTINGS_COMMANDS: Array<{
  tab: SettingsTabId;
  labelKey: TKey;
  icon: LucideIcon;
}> = [
  { tab: 'general', labelKey: 'palette.settingsGeneral', icon: Settings },
  { tab: 'features', labelKey: 'palette.settingsFeatures', icon: SlidersHorizontal },
  { tab: 'skills', labelKey: 'palette.settingsSkills', icon: Library },
  { tab: 'code', labelKey: 'palette.settingsCode', icon: Code2 },
  { tab: 'extensions', labelKey: 'palette.settingsExtensions', icon: Boxes },
  { tab: 'rolling', labelKey: 'palette.settingsRolling', icon: Layers },
];

type PaletteItem =
  | {
      kind: 'nav';
      id: string;
      view: ViewId;
      label: string;
      icon: LucideIcon;
      hint: string;
      settingsTab?: SettingsTabId;
    }
  | { kind: 'memory'; id: string; hit: SearchLite };

export function CommandPalette({
  open,
  onClose,
  activeProject,
  onNavigate,
  onOpenBrain,
}: {
  open: boolean;
  onClose: () => void;
  activeProject: Project | null;
  onNavigate: (view: ViewId) => void;
  onOpenBrain: (nodeId: string) => void;
}) {
  const { t, lang } = useI18n();
  const [query, setQuery] = useState('');
  const [hits, setHits] = useState<SearchLite[]>([]);
  const [searching, setSearching] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [active, setActive] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const seqRef = useRef(0);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setHits([]);
    setSearching(false);
    setActive(0);
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const release = holdBackground();
    // At once: a key pressed before the focus moves would reach nothing.
    inputRef.current?.focus();
    return () => {
      release();
      previous?.focus?.();
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const q = query.trim();
    const seq = ++seqRef.current;
    setError(null);
    if (!q || !activeProject) {
      setHits([]);
      setSearching(false);
      return;
    }
    setSearching(true);
    const timer = window.setTimeout(async () => {
      try {
        const res = await api.search(activeProject.id, q, undefined, 6);
        if (seq !== seqRef.current) return;
        setHits(res);
        setSearching(false);
      } catch (err) {
        if (seq !== seqRef.current) return;
        setError(normalizeError(err));
        setHits([]);
        setSearching(false);
      }
    }, 160);
    return () => window.clearTimeout(timer);
  }, [query, open, activeProject]);

  const items = useMemo<PaletteItem[]>(() => {
    const q = query.trim().toLocaleLowerCase(lang);
    const nav: PaletteItem[] = NAV_ITEMS.filter((n) => {
      if (!q) return true;
      return (
        t(n.labelKey).toLocaleLowerCase(lang).includes(q) ||
        n.view.toLowerCase().includes(q)
      );
    }).map((n) => ({
      kind: 'nav',
      id: `nav-${n.view}`,
      view: n.view,
      label: t(n.labelKey),
      icon: n.icon,
      hint: t('palette.nav'),
    }));
    const settingsNav: PaletteItem[] = SETTINGS_COMMANDS.filter((cmd) => {
      if (!q) return true;
      return t(cmd.labelKey).toLocaleLowerCase(lang).includes(q);
    }).map((cmd) => ({
      kind: 'nav',
      id: `settings-${cmd.tab}`,
      view: 'settings',
      label: t(cmd.labelKey),
      icon: cmd.icon,
      hint: t('palette.nav'),
      settingsTab: cmd.tab,
    }));
    const memory: PaletteItem[] = hits.map((hit) => ({
      kind: 'memory',
      id: `mem-${hit.node.id}`,
      hit,
    }));
    return [...nav, ...settingsNav, ...memory];
  }, [query, hits, t, lang]);

  // Clamp the active index whenever the list shrinks/changes.
  useEffect(() => {
    setActive((cur) => (items.length === 0 ? 0 : Math.min(cur, items.length - 1)));
  }, [items]);

  if (!open) return null;

  const run = (item: PaletteItem | undefined) => {
    if (!item) return;
    onClose();
    if (item.kind === 'nav') {
      if (item.settingsTab) {
        try {
          localStorage.setItem('cortex.settingsTab', item.settingsTab);
        } catch {
          /* storage unavailable */
        }
        window.dispatchEvent(new CustomEvent('cortex:settings-tab', { detail: item.settingsTab }));
      }
      onNavigate(item.view);
    } else {
      onOpenBrain(item.hit.node.id);
    }
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      onClose();
    } else if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (items.length > 0) setActive((i) => (i + 1) % items.length);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      if (items.length > 0) setActive((i) => (i - 1 + items.length) % items.length);
    } else if (event.key === 'Enter') {
      event.preventDefault();
      run(items[active]);
    } else if (event.key === 'Tab') {
      const node = cardRef.current;
      if (!node) return;
      const focusables = Array.from(node.querySelectorAll<HTMLElement>('input, button:not([disabled])'));
      if (focusables.length === 0) return;
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      } else if (!node.contains(document.activeElement)) {
        event.preventDefault();
        first.focus();
      }
    }
  };

  const navCount = items.filter((i) => i.kind === 'nav').length;
  const memoryItems = items.filter((i): i is Extract<PaletteItem, { kind: 'memory' }> => i.kind === 'memory');
  const q = query.trim();

  return createPortal(
    <div
      className="palette-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={cardRef}
        className="palette-card glass"
        role="dialog"
        aria-modal="true"
        aria-label={t('palette.title')}
        onKeyDown={onKeyDown}
      >
        <div className="palette-input-row">
          {searching ? (
            <Spinner size={17} className="palette-search-icon" />
          ) : (
            <Search size={17} className="palette-search-icon" aria-hidden="true" />
          )}
          <input
            ref={inputRef}
            className="palette-input"
            type="text"
            role="combobox"
            aria-expanded="true"
            aria-controls="palette-listbox"
            aria-activedescendant={items[active] ? `palette-item-${items[active].id}` : undefined}
            placeholder={t('palette.placeholder')}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setActive(0);
            }}
            autoComplete="off"
            spellCheck={false}
          />
          <kbd className="palette-esc">Esc</kbd>
        </div>

        <div className="palette-list" id="palette-listbox" role="listbox">
          {navCount > 0 && (
            <div role="group" aria-label={t('palette.nav')}>
              <div className="palette-group-label" aria-hidden="true">{t('palette.nav')}</div>
              {items.map((item, index) => {
                if (item.kind !== 'nav') return null;
                const Icon = item.icon;
                return (
                  <button
                    key={item.id}
                    id={`palette-item-${item.id}`}
                    type="button"
                    role="option"
                    aria-selected={active === index}
                    className={cx('palette-item', active === index && 'is-active')}
                    onMouseEnter={() => setActive(index)}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => run(item)}
                  >
                    <span className="palette-item-icon" aria-hidden="true">
                      <Icon size={16} />
                    </span>
                    <span className="palette-item-label">{item.label}</span>
                    <ArrowRight size={14} className="palette-item-go" aria-hidden="true" />
                  </button>
                );
              })}
            </div>
          )}

          {memoryItems.length > 0 && (
            <div role="group" aria-label={t('palette.memories')}>
              <div className="palette-group-label" aria-hidden="true">{t('palette.memories')}</div>
              {items.map((item, index) => {
                if (item.kind !== 'memory') return null;
                return (
                  <button
                    key={item.id}
                    id={`palette-item-${item.id}`}
                    type="button"
                    role="option"
                    aria-selected={active === index}
                    className={cx('palette-item', active === index && 'is-active')}
                    onMouseEnter={() => setActive(index)}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => run(item)}
                  >
                    <KindPill kind={item.hit.node.kind} />
                    <span className="palette-item-label palette-item-memory">
                      <span className="palette-memory-title">{item.hit.node.title}</span>
                      <span className="palette-memory-sub">{item.hit.node.summary}</span>
                    </span>
                    <span className="palette-item-hint">{t('palette.openInBrain')}</span>
                  </button>
                );
              })}
            </div>
          )}

          {error && (
            <div className="palette-empty" role="alert">
              {t('palette.searchFailed')} {error}
            </div>
          )}
          {q && items.length === 0 && !searching && !error && (
            <div className="palette-empty">{t('palette.noResults')}</div>
          )}
          {!q && activeProject && (
            <div className="palette-tip">
              {t('palette.memories')}: {activeProject.name}
            </div>
          )}
        </div>
        <div className="palette-foot">{t('palette.hint')}</div>
      </div>
    </div>,
    document.body,
  );
}
