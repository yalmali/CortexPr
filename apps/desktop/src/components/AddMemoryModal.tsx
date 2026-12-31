import { useEffect, useState } from 'react';
import type { FormEvent } from 'react';
import { Info } from 'lucide-react';
import { api } from '../api';
import { useI18n, kindNameKey, regionNameKey, statusNameKey } from '../i18n';
import { useToast } from '../toast';
import {
  KINDS,
  KIND_DEFAULT_STATUS,
  KIND_REGION,
  KIND_STATUSES,
  defaultConfidence,
} from '../theme';
import type { NodeKind, RememberInput } from '../types';
import { parseTags, userError } from '../utils';
import { Modal, RegionDot, Spinner } from './ui';

export function AddMemoryModal({
  open,
  onClose,
  projectId,
  onCreated,
}: {
  open: boolean;
  onClose: () => void;
  projectId: string;
  onCreated: (nodeId: string) => void;
}) {
  const { t } = useI18n();
  const { toast } = useToast();

  const [kind, setKind] = useState<NodeKind>('fact');
  const [title, setTitle] = useState('');
  const [content, setContent] = useState('');
  const [status, setStatus] = useState(KIND_DEFAULT_STATUS.fact);
  const [confidence, setConfidence] = useState(0.45);
  const [sourceUrl, setSourceUrl] = useState('');
  const [filePath, setFilePath] = useState('');
  const [tags, setTags] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!open) return;
    setKind('fact');
    setTitle('');
    setContent('');
    setStatus(KIND_DEFAULT_STATUS.fact);
    setConfidence(defaultConfidence('fact', KIND_DEFAULT_STATUS.fact));
    setSourceUrl('');
    setFilePath('');
    setTags('');
    setError(null);
    setSubmitting(false);
  }, [open]);

  const handleKindChange = (next: NodeKind) => {
    setKind(next);
    const nextStatus = KIND_DEFAULT_STATUS[next];
    setStatus(nextStatus);
    setConfidence(defaultConfidence(next, nextStatus));
    setError(null);
  };

  const handleStatusChange = (next: string) => {
    setStatus(next);
    setConfidence(defaultConfidence(kind, next));
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (submitting) return;
    if (!title.trim()) {
      setError(t('add.requiredTitle'));
      return;
    }
    if (!content.trim()) {
      setError(t('add.requiredContent'));
      return;
    }
    setError(null);
    setSubmitting(true);
    const input: RememberInput = {
      kind,
      title: title.trim(),
      content: content.trim(),
      status,
      confidence: Number(confidence.toFixed(2)),
      sourceUrl: sourceUrl.trim() || undefined,
      filePath: filePath.trim() || undefined,
      tags: parseTags(tags),
      evidenceIds: [],
      contradictsIds: [],
    };
    try {
      const outcome = await api.remember(projectId, input);
      if (outcome.deduped) toast('info', t('add.deduped'));
      else toast('success', t('add.success'));
      if (outcome.redacted) toast('info', t('add.redacted'));
      onClose();
      onCreated(outcome.node.id);
    } catch (err) {
      setError(userError(err, t));
      setSubmitting(false);
    }
  };

  const region = KIND_REGION[kind];

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={t('add.title')}
      subtitle={t('add.subtitle')}
      size="lg"
      busy={submitting}
      footer={
        <>
          <button type="button" className="btn btn-ghost" onClick={onClose} disabled={submitting}>
            {t('common.cancel')}
          </button>
          <button
            type="submit"
            form="add-memory-form"
            className="btn btn-primary"
            disabled={submitting}
          >
            {submitting && <Spinner size={15} />}
            {submitting ? t('add.saving') : t('add.submit')}
          </button>
        </>
      }
    >
      <form id="add-memory-form" className="form-grid" onSubmit={(e) => void handleSubmit(e)} noValidate>
        <div className="form-row form-row-2">
          <div className="field">
            <label className="field-label" htmlFor="add-kind">
              {t('add.kind')}
            </label>
            <select
              id="add-kind"
              className="input select"
              value={kind}
              onChange={(e) => handleKindChange(e.target.value as NodeKind)}
            >
              {KINDS.map((k) => (
                <option key={k} value={k}>
                  {t(kindNameKey(k))}
                </option>
              ))}
            </select>
            <span className="field-hint field-hint-inline">
              <RegionDot region={region} size={7} />
              {t('add.landsIn', { region: t(regionNameKey(region)) })}
            </span>
          </div>
          <div className="field">
            <label className="field-label" htmlFor="add-status">
              {t('add.status')}
            </label>
            <select
              id="add-status"
              className="input select"
              value={status}
              onChange={(e) => handleStatusChange(e.target.value)}
            >
              {KIND_STATUSES[kind].map((s) => (
                <option key={s} value={s}>
                  {t(statusNameKey(s))}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div className="field">
          <label className="field-label" htmlFor="add-title">
            {t('add.titleLabel')}
          </label>
          <input
            id="add-title"
            className="input"
            type="text"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={t('add.titlePlaceholder')}
            maxLength={300}
            autoComplete="off"
            data-autofocus
          />
        </div>

        <div className="field">
          <label className="field-label" htmlFor="add-content">
            {t('add.content')}
          </label>
          <textarea
            id="add-content"
            className="input textarea"
            rows={4}
            value={content}
            onChange={(e) => setContent(e.target.value)}
            placeholder={t('add.contentPlaceholder')}
          />
        </div>

        <div className="field">
          <div className="field-label-row">
            <label className="field-label" htmlFor="add-confidence">
              {t('add.confidence')}
            </label>
            <output className="field-output" htmlFor="add-confidence">
              {confidence.toFixed(2)}
            </output>
          </div>
          <input
            id="add-confidence"
            className="range"
            type="range"
            min={0}
            max={1}
            step={0.01}
            value={confidence}
            onChange={(e) => setConfidence(Number(e.target.value))}
            style={{ ['--fill' as string]: `${confidence * 100}%` }}
          />
        </div>

        <div className="form-row form-row-2">
          <div className="field">
            <label className="field-label" htmlFor="add-source">
              {t('add.sourceUrl')}
            </label>
            <input
              id="add-source"
              className="input"
              type="url"
              value={sourceUrl}
              onChange={(e) => setSourceUrl(e.target.value)}
              placeholder={t('add.sourceUrlPlaceholder')}
              autoComplete="off"
              spellCheck={false}
            />
          </div>
          <div className="field">
            <label className="field-label" htmlFor="add-file">
              {t('add.filePath')}
            </label>
            <input
              id="add-file"
              className="input mono-input"
              type="text"
              value={filePath}
              onChange={(e) => setFilePath(e.target.value)}
              placeholder={t('add.filePathPlaceholder')}
              autoComplete="off"
              spellCheck={false}
            />
          </div>
        </div>

        <div className="field">
          <label className="field-label" htmlFor="add-tags">
            {t('add.tags')}
          </label>
          <input
            id="add-tags"
            className="input"
            type="text"
            value={tags}
            onChange={(e) => setTags(e.target.value)}
            placeholder={t('add.tagsPlaceholder')}
            autoComplete="off"
          />
        </div>

        <div className="form-note">
          <Info size={15} aria-hidden="true" />
          <span>{t('add.rule')}</span>
        </div>

        {error && (
          <div className="inline-error" role="alert">
            {error}
          </div>
        )}
      </form>
    </Modal>
  );
}
