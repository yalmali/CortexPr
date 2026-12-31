import { Keyboard } from 'lucide-react';
import { useI18n, type TKey } from '../i18n';
import { Modal } from './ui';

const isMac = /mac/i.test(navigator.platform);

const GROUPS: Array<{ title: TKey; keys: Array<{ keys: string[]; text: TKey }> }> = [
  {
    title: 'shortcuts.everywhere',
    keys: [
      { keys: [isMac ? '⌘ K' : 'Ctrl K'], text: 'shortcuts.palette' },
      { keys: ['?'], text: 'shortcuts.help' },
      { keys: ['Esc'], text: 'shortcuts.close' },
    ],
  },
  {
    title: 'nav.brain',
    keys: [
      { keys: ['/'], text: 'shortcuts.mapSearch' },
      { keys: ['+', '-'], text: 'shortcuts.mapZoom' },
    ],
  },
  {
    title: 'truth.review.title',
    keys: [
      { keys: ['J', 'K'], text: 'shortcuts.reviewMove' },
      { keys: ['A'], text: 'truth.review.approve' },
      { keys: ['R'], text: 'truth.review.reject' },
      { keys: ['L'], text: 'truth.review.later' },
      { keys: ['E'], text: 'truth.review.evidence' },
    ],
  },
];

/** The keys of every page. Each of them also has a button. */
export function ShortcutsDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t } = useI18n();
  return (
    <Modal
      open={open}
      onClose={onClose}
      title={t('shortcuts.title')}
      size="sm"
      icon={<Keyboard size={18} aria-hidden="true" />}
    >
      {GROUPS.map((group) => (
        <section key={group.title} className="shortcut-group">
          <h3>{t(group.title)}</h3>
          <dl>
            {group.keys.map((row) => (
              <div key={row.text}>
                <dt>
                  {row.keys.map((key) => (
                    <kbd key={key}>{key}</kbd>
                  ))}
                </dt>
                <dd>{t(row.text)}</dd>
              </div>
            ))}
          </dl>
        </section>
      ))}
    </Modal>
  );
}
