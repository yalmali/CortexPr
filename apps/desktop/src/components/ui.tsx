import {
  useEffect,
  useId,
  useRef,
  useState,
} from 'react';
import type { CSSProperties, ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Check, Copy, LoaderCircle, X } from 'lucide-react';
import { isTauri } from '../api';
import { useI18n, kindNameKey, statusNameKey } from '../i18n';
import { useToast } from '../toast';
import {
  kindColor,
  regionColor,
  statusTone,
  type Tone,
} from '../theme';
import { clamp, copyText, cx, formatPercent, safeHttpUrl } from '../utils';

// ---------------------------------------------------------------------------
// Brand
// ---------------------------------------------------------------------------

export function BrandMark({ size = 36 }: { size?: number }) {
  const gid = useId().replace(/[^a-zA-Z0-9_-]/g, '');
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 44 40"
      role="img"
      aria-label="Cortex"
      className="brand-mark"
    >
      <defs>
        <linearGradient id={`lg-${gid}`} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="#c4b5fd" />
          <stop offset="0.5" stopColor="#22d3ee" />
          <stop offset="1" stopColor="#3b82f6" />
        </linearGradient>
      </defs>
      <g
        fill="none"
        stroke={`url(#lg-${gid})`}
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <path d="M20.4 11.6c-1.5-2.3-4.6-2.8-6.6-1.1-2.7-.8-5.4 1-5.5 3.6-2.2 1.1-2.9 3.9-1.5 5.9-1 2.6.6 5.4 3.4 5.7.4 2.5 3 4 5.5 3.1 1.1 1.2 3.2 1.2 4.7.2V11.6Z" />
        <path d="M23.6 11.6c1.5-2.3 4.6-2.8 6.6-1.1 2.7-.8 5.4 1 5.5 3.6 2.2 1.1 2.9 3.9 1.5 5.9 1 2.6-.6 5.4-3.4 5.7-.4 2.5-3 4-5.5 3.1-1.1 1.2-3.2 1.2-4.7.2V11.6Z" />
      </g>
      <g stroke={`url(#lg-${gid})`} strokeWidth="1" opacity="0.65" strokeDasharray="1.4 2.6" fill="none">
        <path d="M12 17.5l4.4 2.3M10.6 24.9l4.9-1.3M14.9 29.6l3.6-3.9M24.2 17.4l4.6 2.7M29.7 22.3l4.1.8M27.2 28.2l3.1 1.3M20 14.2v15.4" />
      </g>
      <g fill="#22d3ee">
        <circle cx="11.6" cy="17.3" r="1.5" />
        <circle cx="15" cy="29.8" r="1.4" />
        <circle cx="33.7" cy="23.1" r="1.4" />
      </g>
      <g fill="#a78bfa">
        <circle cx="16.4" cy="19.8" r="1.6" />
        <circle cx="14" cy="23.5" r="1.3" />
        <circle cx="27.4" cy="28.3" r="1.5" />
        <circle cx="24.2" cy="17.4" r="1.4" />
      </g>
    </svg>
  );
}

// ---------------------------------------------------------------------------
// Small atoms
// ---------------------------------------------------------------------------

export function Spinner({ size = 16, className }: { size?: number; className?: string }) {
  return <LoaderCircle size={size} className={cx('spin', className)} aria-hidden="true" />;
}

export function Badge({
  tone = 'neutral',
  children,
  mono,
  title,
  className,
}: {
  tone?: Tone;
  children: ReactNode;
  mono?: boolean;
  title?: string;
  className?: string;
}) {
  return (
    <span title={title} className={cx('badge', `tone-${tone}`, mono && 'mono', className)}>
      {children}
    </span>
  );
}

export function KindPill({ kind, className }: { kind: string; className?: string }) {
  const { t } = useI18n();
  const color = kindColor(kind as never);
  const style = { '--k': color } as CSSProperties;
  return (
    <span className={cx('kind-pill', className)} style={style} title={t(kindNameKey(kind))}>
      <span className="kind-dot" aria-hidden="true" />
      {t(kindNameKey(kind))}
    </span>
  );
}

export function StatusBadge({ status, className }: { status: string; className?: string }) {
  const { t } = useI18n();
  return (
    <Badge tone={statusTone(status)} className={className}>
      {t(statusNameKey(status))}
    </Badge>
  );
}

export function ConfidenceBar({
  value,
  color = '#8b5cf6',
  showValue = false,
  height = 4,
}: {
  value: number;
  color?: string;
  showValue?: boolean;
  height?: number;
}) {
  const { lang } = useI18n();
  const pct = Math.round(clamp(value, 0, 1) * 100);
  const text = formatPercent(pct / 100, lang);
  return (
    <span className="conf" title={text}>
      <span
        className="conf-track"
        style={{ height }}
        role="meter"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={pct}
      >
        <span className="conf-fill" style={{ width: `${pct}%`, background: color }} />
      </span>
      {showValue && <span className="conf-value">{text}</span>}
    </span>
  );
}

export function ProgressRing({
  value,
  size = 64,
  stroke = 6,
  color = '#34d399',
  children,
  label,
}: {
  value: number;
  size?: number;
  stroke?: number;
  color?: string;
  children?: ReactNode;
  label?: string;
}) {
  const r = (size - stroke) / 2;
  const c = 2 * Math.PI * r;
  const v = clamp(value, 0, 1);
  const { lang } = useI18n();
  return (
    <div
      className="ring"
      style={{ width: size, height: size }}
      role="img"
      aria-label={label ?? formatPercent(v, lang)}
    >
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} aria-hidden="true">
        <circle
          cx={size / 2}
          cy={size / 2}
          r={r}
          fill="none"
          stroke="rgba(255,255,255,0.08)"
          strokeWidth={stroke}
        />
        <circle
          cx={size / 2}
          cy={size / 2}
          r={r}
          fill="none"
          stroke={color}
          strokeWidth={stroke}
          strokeLinecap="round"
          strokeDasharray={c}
          strokeDashoffset={c * (1 - v)}
          transform={`rotate(-90 ${size / 2} ${size / 2})`}
          className="ring-value"
          style={{ filter: `drop-shadow(0 0 6px ${color}88)` }}
        />
      </svg>
      {children != null && <span className="ring-center">{children}</span>}
    </div>
  );
}

export function Skeleton({ height = 14, width = '100%', radius = 8 }: { height?: number | string; width?: number | string; radius?: number }) {
  return <span className="skeleton" style={{ height, width, borderRadius: radius }} aria-hidden="true" />;
}

export function SkeletonRows({ rows = 4 }: { rows?: number }) {
  return (
    <div className="skeleton-rows" aria-hidden="true">
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className="skeleton-row">
          <Skeleton width={36} height={36} radius={10} />
          <div className="skeleton-row-lines">
            <Skeleton width={`${58 - (i % 3) * 9}%`} height={13} />
            <Skeleton width={`${86 - (i % 2) * 12}%`} height={11} />
          </div>
        </div>
      ))}
    </div>
  );
}

export function EmptyState({
  icon,
  title,
  desc,
  children,
  compact,
}: {
  icon?: ReactNode;
  title: string;
  desc?: string;
  children?: ReactNode;
  compact?: boolean;
}) {
  return (
    <div className={cx('empty', compact && 'empty-compact')}>
      {icon && <div className="empty-icon">{icon}</div>}
      <h3 className="empty-title">{title}</h3>
      {desc && <p className="empty-desc">{desc}</p>}
      {children && <div className="empty-actions">{children}</div>}
    </div>
  );
}

export function InlineError({
  message,
  onRetry,
  retryLabel,
}: {
  message: string;
  onRetry?: () => void;
  retryLabel?: string;
}) {
  const { t } = useI18n();
  return (
    <div className="inline-error" role="alert">
      <span className="inline-error-text">{message}</span>
      {onRetry && (
        <button type="button" className="btn btn-ghost btn-sm" onClick={onRetry}>
          {retryLabel ?? t('common.retry')}
        </button>
      )}
    </div>
  );
}

export function PageHeader({
  title,
  subtitle,
  actions,
}: {
  title: string;
  subtitle?: string;
  actions?: ReactNode;
}) {
  return (
    <header className="page-header">
      <div className="page-header-text">
        <h1 className="page-title">{title}</h1>
        {subtitle && <p className="page-subtitle">{subtitle}</p>}
      </div>
      {actions && <div className="page-actions">{actions}</div>}
    </header>
  );
}

// ---------------------------------------------------------------------------
// Copy button
// ---------------------------------------------------------------------------

export function CopyButton({
  text,
  label,
  successMessage,
  className,
  iconOnly,
  title,
  disabled,
}: {
  text: string;
  label?: string;
  successMessage?: string;
  className?: string;
  iconOnly?: boolean;
  title?: string;
  disabled?: boolean;
}) {
  const { t } = useI18n();
  const { toast } = useToast();
  const [done, setDone] = useState(false);
  const timer = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timer.current) window.clearTimeout(timer.current);
    },
    [],
  );

  const handleCopy = async () => {
    const ok = await copyText(text);
    if (ok) {
      setDone(true);
      toast('success', successMessage ?? t('common.copied'));
      if (timer.current) window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setDone(false), 1800);
    } else {
      toast('error', t('common.copyFailed'));
    }
  };

  return (
    <button
      type="button"
      className={cx(iconOnly ? 'icon-btn' : 'btn btn-ghost btn-sm', className)}
      onClick={(e) => {
        e.stopPropagation();
        void handleCopy();
      }}
      disabled={disabled}
      aria-label={title ?? label ?? t('common.copy')}
      title={title ?? label ?? t('common.copy')}
    >
      {done ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
      {!iconOnly && <span>{label ?? t('common.copy')}</span>}
    </button>
  );
}

// ---------------------------------------------------------------------------
// External link (never navigates away in browser mock mode)
// ---------------------------------------------------------------------------

export function ExternalLink({ url, children }: { url: string; children?: ReactNode }) {
  const { t } = useI18n();
  const { toast } = useToast();
  const safe = safeHttpUrl(url);
  if (!safe) {
    return <span className="mono-text">{url}</span>;
  }
  const handleClick = (e: React.MouseEvent<HTMLAnchorElement>) => {
    if (!isTauri) {
      e.preventDefault();
      toast('info', t('detail.linkDisabled'));
    }
  };
  return (
    <a
      className="ext-link"
      href={isTauri ? safe : '#'}
      target={isTauri ? '_blank' : undefined}
      rel="noopener noreferrer"
      onClick={handleClick}
      title={safe}
    >
      <span className="ext-link-text">{children ?? url}</span>
      <span aria-hidden="true">↗</span>
    </a>
  );
}

// ---------------------------------------------------------------------------
// Switch
// ---------------------------------------------------------------------------

export function Switch({
  checked,
  onChange,
  label,
  ariaLabel,
  id,
  disabled,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label?: string;
  ariaLabel?: string;
  id?: string;
  disabled?: boolean;
}) {
  const autoId = useId();
  const switchId = id ?? autoId;
  return (
    <span className="switch-wrap">
      <button
        type="button"
        id={switchId}
        role="switch"
        aria-checked={checked}
        aria-label={ariaLabel ?? label}
        disabled={disabled}
        className={cx('switch', checked && 'is-on')}
        onClick={() => onChange(!checked)}
      >
        <span className="switch-thumb" />
      </button>
      {label && (
        <label htmlFor={switchId} className="switch-label">
          {label}
        </label>
      )}
    </span>
  );
}

// ---------------------------------------------------------------------------
// Modal (portal, Escape/backdrop close, focus trap, focus restore)
// ---------------------------------------------------------------------------

let openDialogs = 0;

/** Keep the page behind a dialog out of reach. Returns the way back. */
export function holdBackground(): () => void {
  const shell = document.querySelector('.app-shell');
  openDialogs += 1;
  shell?.setAttribute('inert', '');
  return () => {
    openDialogs -= 1;
    if (openDialogs === 0) document.querySelector('.app-shell')?.removeAttribute('inert');
  };
}

export function Modal({
  open,
  onClose,
  title,
  subtitle,
  icon,
  children,
  footer,
  size = 'md',
  busy = false,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  subtitle?: string;
  icon?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
  size?: 'sm' | 'md' | 'lg';
  busy?: boolean;
}) {
  const { t } = useI18n();
  const dialogRef = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const closeRef = useRef(onClose);
  const busyRef = useRef(busy);
  closeRef.current = onClose;
  busyRef.current = busy;

  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const release = holdBackground();
    const node = dialogRef.current;
    const focusTimer = window.setTimeout(() => {
      if (!node) return;
      const target =
        node.querySelector<HTMLElement>('[data-autofocus]') ??
        node.querySelector<HTMLElement>(
          'input:not([type="hidden"]):not([disabled]), textarea:not([disabled]), select:not([disabled]), button:not([disabled])',
        ) ??
        node;
      target.focus();
    }, 40);

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        if (!busyRef.current) closeRef.current();
        return;
      }
      if (event.key === 'Tab' && node) {
        const focusables = Array.from(
          node.querySelectorAll<HTMLElement>(
            'a[href], button:not([disabled]), textarea:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])',
          ),
        ).filter((el) => el.offsetParent !== null || el === document.activeElement);
        if (focusables.length === 0) {
          event.preventDefault();
          node.focus();
          return;
        }
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        const active = document.activeElement;
        if (event.shiftKey && (active === first || active === node)) {
          event.preventDefault();
          last.focus();
        } else if (!event.shiftKey && active === last) {
          event.preventDefault();
          first.focus();
        }
      }
    };
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.clearTimeout(focusTimer);
      document.removeEventListener('keydown', onKeyDown, true);
      release();
      previous?.focus?.();
    };
  }, [open]);

  if (!open) return null;

  return createPortal(
    <div
      className="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) onClose();
      }}
    >
      <div
        ref={dialogRef}
        className={cx('modal-card', `modal-${size}`)}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
      >
        <header className="modal-head">
          <div className="modal-head-text">
            {icon && <span className="modal-icon">{icon}</span>}
            <div>
              <h2 id={titleId} className="modal-title">
                {title}
              </h2>
              {subtitle && <p className="modal-subtitle">{subtitle}</p>}
            </div>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            disabled={busy}
            aria-label={t('common.close')}
          >
            <X size={18} aria-hidden="true" />
          </button>
        </header>
        <div className="modal-body">{children}</div>
        {footer && <footer className="modal-foot">{footer}</footer>}
      </div>
    </div>,
    document.body,
  );
}

// ---------------------------------------------------------------------------
// Region helpers
// ---------------------------------------------------------------------------

export function RegionDot({ region, size = 8 }: { region: string; size?: number }) {
  return (
    <span
      className="region-dot"
      style={{
        width: size,
        height: size,
        background: regionColor(region),
        boxShadow: `0 0 8px ${regionColor(region)}99`,
      }}
      aria-hidden="true"
    />
  );
}

