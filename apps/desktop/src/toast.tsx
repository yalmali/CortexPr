import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { AlertCircle, CheckCircle2, Info, X } from 'lucide-react';
import { useI18n } from './i18n';

export type ToastKind = 'success' | 'error' | 'info';

export interface ToastItem {
  id: number;
  kind: ToastKind;
  message: string;
  action?: ToastAction;
}

export interface ToastAction {
  label: string;
  run: () => void;
}

interface ToastContextValue {
  toast: (kind: ToastKind, message: string, action?: ToastAction) => void;
}

const SHOW_MS = 8_000;
// An error to read, or something to press.
const SHOW_LONG_MS = 15_000;

const ToastContext = createContext<ToastContextValue | null>(null);

export function ToastProvider({ children }: { children: ReactNode }) {
  const { t } = useI18n();
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const nextId = useRef(1);
  // While someone points at or tabs into the messages, none of them goes away.
  const [held, setHeld] = useState(false);

  const viewport = useRef<HTMLDivElement>(null);
  // A closed message sends no leave or blur event, so look again.
  useEffect(() => {
    const el = viewport.current;
    if (el) setHeld(el.matches(':hover') || el.contains(document.activeElement));
  }, [toasts]);

  const dismiss = useCallback((id: number) => {
    setToasts((list) => list.filter((t) => t.id !== id));
  }, []);

  const toast = useCallback(
    (kind: ToastKind, message: string, action?: ToastAction) => {
      const id = nextId.current++;
      setToasts((list) => [...list.slice(-3), { id, kind, message, action }]);
    },
    [],
  );

  const value = useMemo(() => ({ toast }), [toast]);

  return (
    <ToastContext.Provider value={value}>
      {children}
      <div
        ref={viewport}
        className="toast-viewport"
        role="region"
        aria-live="polite"
        aria-label={t('toast.notifications')}
        onMouseEnter={() => setHeld(true)}
        onMouseLeave={() => setHeld(false)}
        onFocus={() => setHeld(true)}
        onBlur={() => setHeld(false)}
      >
        {toasts.map((item) => (
          <Toast
            key={item.id}
            item={item}
            held={held}
            onDismiss={() => dismiss(item.id)}
          />
        ))}
      </div>
    </ToastContext.Provider>
  );
}

function Toast({ item, held, onDismiss }: { item: ToastItem; held: boolean; onDismiss: () => void }) {
  const { t } = useI18n();
  const close = useRef(onDismiss);
  close.current = onDismiss;
  useEffect(() => {
    if (held) return;
    const timer = window.setTimeout(() => close.current(), item.kind === 'error' || item.action ? SHOW_LONG_MS : SHOW_MS);
    return () => window.clearTimeout(timer);
  }, [held, item.kind, item.action]);
  const Icon = item.kind === 'success' ? CheckCircle2 : item.kind === 'error' ? AlertCircle : Info;
  return (
    <div className={`toast toast-${item.kind}`} role={item.kind === 'error' ? 'alert' : 'status'}>
      <Icon size={17} aria-hidden="true" className="toast-icon" />
      <span className="toast-message">{item.message}</span>
      {item.action && (
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          onClick={() => {
            item.action?.run();
            onDismiss();
          }}
        >
          {item.action.label}
        </button>
      )}
      <button type="button" className="toast-close" onClick={onDismiss} aria-label={t('toast.dismiss')}>
        <X size={14} aria-hidden="true" />
      </button>
    </div>
  );
}

export function useToast(): ToastContextValue {
  const ctx = useContext(ToastContext);
  if (!ctx) throw new Error('useToast must be used inside ToastProvider');
  return ctx;
}
