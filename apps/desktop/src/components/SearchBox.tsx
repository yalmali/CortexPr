import { useEffect, useRef, useState } from 'react';
import { Search, X } from 'lucide-react';
import { api } from '../api';
import { useI18n } from '../i18n';
import type { SearchLite } from '../types';
import { cx, normalizeError } from '../utils';
import { KindPill, Spinner } from './ui';

export function SearchBox({
  projectId,
  onSelect,
  onResults,
}: {
  projectId: string;
  onSelect: (nodeId: string) => void;
  onResults: (ids: string[] | null) => void;
}) {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const [results, setResults] = useState<SearchLite[]>([]);
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [active, setActive] = useState(0);
  const rootRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const reqSeq = useRef(0);
  const onResultsRef = useRef(onResults);
  onResultsRef.current = onResults;

  // Reset whenever the project changes.
  useEffect(() => {
    setQuery('');
    setResults([]);
    setOpen(false);
    setError(null);
    setLoading(false);
    onResultsRef.current(null);
    reqSeq.current++;
  }, [projectId]);

  useEffect(() => {
    const q = query.trim();
    const seq = ++reqSeq.current;
    if (!q) {
      setResults([]);
      setLoading(false);
      setError(null);
      setOpen(false);
      onResultsRef.current(null);
      return;
    }
    setLoading(true);
    setError(null);
    const timer = window.setTimeout(async () => {
      try {
        const hits = await api.search(projectId, q, undefined, 8);
        if (seq !== reqSeq.current) return;
        setResults(hits);
        setActive(0);
        setOpen(true);
        setLoading(false);
        onResultsRef.current(hits.map((h) => h.node.id));
      } catch (err) {
        if (seq !== reqSeq.current) return;
        setLoading(false);
        setError(normalizeError(err));
        setResults([]);
        setOpen(true);
        onResultsRef.current(null);
      }
    }, 180);
    return () => window.clearTimeout(timer);
  }, [query, projectId]);

  useEffect(() => {
    if (!open) return;
    const onDocDown = (event: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener('mousedown', onDocDown);
    return () => document.removeEventListener('mousedown', onDocDown);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const el = document.getElementById(`brain-search-opt-${active}`);
    el?.scrollIntoView({ block: 'nearest' });
  }, [active, open]);

  const pick = (nodeId: string) => {
    setOpen(false);
    inputRef.current?.blur();
    onSelect(nodeId);
  };

  const clear = () => {
    setQuery('');
    setResults([]);
    setOpen(false);
    onResultsRef.current(null);
    inputRef.current?.focus();
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (!open) setOpen(true);
      else if (results.length > 0) setActive((i) => (i + 1) % results.length);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      if (open && results.length > 0) setActive((i) => (i - 1 + results.length) % results.length);
    } else if (event.key === 'Enter') {
      if (open && results[active]) {
        event.preventDefault();
        pick(results[active].node.id);
      }
    } else if (event.key === 'Escape') {
      if (open) {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
      }
    }
  };

  const showDropdown = open && query.trim().length > 0;

  return (
    <div className="searchbox" ref={rootRef}>
      <div className={cx('searchbox-field', showDropdown && 'is-open')}>
        {loading ? (
          <Spinner size={16} className="searchbox-icon" />
        ) : (
          <Search size={16} className="searchbox-icon" aria-hidden="true" />
        )}
        <input
          ref={inputRef}
          className="searchbox-input"
          type="text"
          role="combobox"
          aria-label={t('brain.searchAria')}
          aria-expanded={showDropdown}
          aria-controls="brain-search-listbox"
          aria-autocomplete="list"
          aria-activedescendant={showDropdown && results[active] ? `brain-search-opt-${active}` : undefined}
          placeholder={t('brain.searchPlaceholder')}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onFocus={() => {
            if (query.trim()) setOpen(true);
          }}
          onKeyDown={handleKeyDown}
          autoComplete="off"
          spellCheck={false}
        />
        {query && (
          <button type="button" className="searchbox-clear" onClick={clear} aria-label={t('common.close')}>
            <X size={14} aria-hidden="true" />
          </button>
        )}
      </div>

      {showDropdown && (
        <div className="searchbox-panel" id="brain-search-listbox" role="listbox" aria-label={t('brain.searchAria')}>
          {error && <div className="searchbox-msg searchbox-error">{t('brain.searchError')}: {error}</div>}
          {!error && !loading && results.length === 0 && (
            <div className="searchbox-msg">
              <span>{t('brain.searchEmpty', { query: query.trim() })}</span>
              <span className="searchbox-hint">{t('brain.searchHint')}</span>
            </div>
          )}
          {results.map((hit, index) => (
            <button
              key={hit.node.id}
              id={`brain-search-opt-${index}`}
              type="button"
              role="option"
              aria-selected={index === active}
              className={cx('search-result', index === active && 'is-active')}
              onMouseEnter={() => setActive(index)}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => pick(hit.node.id)}
            >
              <KindPill kind={hit.node.kind} />
              <span className="search-result-body">
                <span className="search-result-title">{hit.node.title}</span>
                <span className="search-result-summary">{hit.node.summary}</span>
              </span>
              <span className="search-result-score" title={`${Math.round(hit.score * 100)}%`}>
                {(hit.score * 100).toFixed(0)}
                <span className="search-result-score-unit">%</span>
              </span>
            </button>
          ))}
          {!error && results.length > 0 && (
            <div className="searchbox-foot">
              <span>{t('brain.searchResults', { count: results.length })}</span>
              <span className="searchbox-foot-hint">↑↓ ↵</span>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
