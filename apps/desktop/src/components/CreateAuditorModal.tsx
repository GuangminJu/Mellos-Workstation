import { useState } from 'react';
import { Shield, X } from 'lucide-react';
import type { NewAuditorRequest } from '../api/daemonClient';
import { AGENT_KINDS } from '../domain/tree';
import { t } from '../i18n/translate';

const DEFAULT_AUDITOR_MISSION =
  'Maintain company operating quality and correct every unit’s behavior across the project. Inspect conversations, inter-unit messages, screens, charters, and files across all directories; flag shortcuts, false claims, charter drift, or coordination faults, and send direct corrective messages to the responsible unit(s).';

export interface CreateAuditorModalProps {
  readonly defaultAgent: string | null;
  readonly onCreate: (request: NewAuditorRequest) => Promise<boolean>;
  readonly onClose: () => void;
}

export function CreateAuditorModal({ defaultAgent, onCreate, onClose }: CreateAuditorModalProps) {
  const [name, setName] = useState(t('Auditor'));
  const [agent, setAgent] = useState<string>(
    AGENT_KINDS.find((kind) => kind === defaultAgent) ?? 'agy',
  );
  const [model, setModel] = useState('');
  const [mission, setMission] = useState(DEFAULT_AUDITOR_MISSION);
  const [busy, setBusy] = useState(false);

  async function submit() {
    setBusy(true);
    try {
      const trimmedName = name.trim();
      const trimmedModel = model.trim();
      const trimmedMission = mission.trim();
      const created = await onCreate({
        ...(trimmedName ? { display_name: trimmedName } : {}),
        agent,
        ...(trimmedModel ? { model: trimmedModel } : {}),
        ...(trimmedMission ? { mission: trimmedMission } : {}),
      });
      if (created) onClose();
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div className="modal-panel" onMouseDown={(event) => event.stopPropagation()}>
        <div className="modal-header">
          <span className="modal-header-title">
            <Shield size={14} />
            {t('Create auditor unit')}
          </span>
          <button type="button" className="btn icon-only sm" onClick={onClose} aria-label={t('Close')}>
            <X size={13} />
          </button>
        </div>

        <div className="modal-body">
          <p className="modal-hint">
            {t(
              'Independent oversight unit in .mellos/auditor/: inspects all conversations, messages, and screens across the project, can message any terminal, and accepts messages from BOSS only.',
            )}
          </p>
          <label className="field-label">
            {t('Directory')}
            <span className="mono field-fixed">.mellos/auditor</span>
          </label>
          <label className="field-label">
            {t('Name')}
            <input
              type="text"
              className="studio-input"
              autoFocus
              placeholder={t('Auditor')}
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </label>
          <label className="field-label">
            {t('Agent')}
            <select className="control-select" value={agent} onChange={(event) => setAgent(event.target.value)}>
              {AGENT_KINDS.map((kind) => (
                <option key={kind} value={kind}>
                  {kind}
                </option>
              ))}
            </select>
          </label>
          <label className="field-label">
            {t('Model')}
            <input
              type="text"
              className="studio-input"
              placeholder={t('Agent default')}
              value={model}
              onChange={(event) => setModel(event.target.value)}
            />
          </label>
          <label className="field-label">
            {t('Mission')}
            <textarea
              className="studio-textarea"
              placeholder={t('What the auditor checks and corrects. It becomes .mellos/auditor/CHARTER.md.')}
              value={mission}
              onChange={(event) => setMission(event.target.value)}
            />
          </label>
        </div>

        <div className="modal-footer">
          <button type="button" className="btn" onClick={onClose}>
            {t('Cancel')}
          </button>
          <button
            type="button"
            className="btn primary"
            disabled={busy}
            onClick={() => void submit()}
          >
            {t('Create auditor')}
          </button>
        </div>
      </div>
    </div>
  );
}
