import type { ReactNode } from 'react';
import { AlertTriangle } from 'lucide-react';
import { useI18n } from '../i18n';
import { Modal, Spinner } from './ui';
import { cx } from '../utils';

export function ConfirmModal({
  open,
  title,
  children,
  confirmLabel,
  cancelLabel,
  tone = 'primary',
  busy = false,
  onConfirm,
  onCancel,
  icon,
  error,
  size = 'sm',
}: {
  open: boolean;
  title: string;
  children: ReactNode;
  confirmLabel: string;
  cancelLabel?: string;
  tone?: 'primary' | 'danger';
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  icon?: ReactNode;
  error?: string | null;
  size?: 'sm' | 'md' | 'lg';
}) {
  const { t } = useI18n();
  return (
    <Modal
      open={open}
      onClose={onCancel}
      title={title}
      size={size}
      busy={busy}
      icon={
        icon ??
        (tone === 'danger' ? (
          <AlertTriangle size={18} aria-hidden="true" />
        ) : undefined)
      }
      footer={
        <>
          <button
            type="button"
            className="btn btn-ghost"
            onClick={onCancel}
            disabled={busy}
            data-autofocus={tone === 'danger' ? true : undefined}
          >
            {cancelLabel ?? t('common.cancel')}
          </button>
          <button
            type="button"
            className={cx('btn', tone === 'danger' ? 'btn-danger' : 'btn-primary')}
            onClick={onConfirm}
            disabled={busy}
            data-autofocus={tone === 'primary' ? true : undefined}
          >
            {busy && <Spinner size={15} />}
            {confirmLabel}
          </button>
        </>
      }
    >
      <div className="confirm-body">{children}</div>
      {error && (
        <div className="inline-error" role="alert">
          {error}
        </div>
      )}
    </Modal>
  );
}
