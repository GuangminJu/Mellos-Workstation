import { useState } from 'react';
import { X } from 'lucide-react';
import type { NewUnitRequest } from '../api/daemonClient';
import type { UnitNode } from '../domain/tree';
import { t } from '../i18n/translate';
import { directoryName } from '../rules/unitTreeLayout';

/** The agent kinds the daemon has adapters for. */
const AGENT_KINDS = ['claude', 'codex', 'agy', 'generic'] as const;

export interface CreateUnitModalProps {
  /** The unit the new one will report to. */
  readonly superior: UnitNode;
  /** The existing directory to make a unit, from the repository root; null to name a new one under the superior. */
  readonly existingRelDir: string | null;
  readonly onCreate: (request: NewUnitRequest) => Promise<boolean>;
  readonly onClose: () => void;
}

export function CreateUnitModal({ superior, existingRelDir, onCreate, onClose }: CreateUnitModalProps) {
  const [subdir, setSubdir] = useState('');
  const [name, setName] = useState(existingRelDir ? directoryName(existingRelDir) : '');
  const [agent, setAgent] = useState<string>(
    AGENT_KINDS.find((kind) => kind === superior.agent) ?? AGENT_KINDS[0],
  );
  const [mission, setMission] = useState('');
  const [busy, setBusy] = useState(false);

  const cleanSubdir = subdir.trim().replace(/\\/g, '/').replace(/^\/+|\/+$/g, '');
  const relDir =
    existingRelDir ?? (cleanSubdir && superior.rel_dir ? `${superior.rel_dir}/${cleanSubdir}` : cleanSubdir);
  const displayName = name.trim() || directoryName(relDir);
  const complete = relDir.length > 0 && mission.trim().length > 0;

  async function submit() {
    setBusy(true);
    try {
      const created = await onCreate({
        parent_node_id: superior.id,
        rel_dir: relDir,
        display_name: displayName,
        agent,
        mission: mission.trim(),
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
          <span>{t('New unit under {superior}', { superior: superior.display_name })}</span>
          <button type="button" className="btn icon-only sm" onClick={onClose} aria-label={t('Close')}>
            <X size={13} />
          </button>
        </div>

        <div className="modal-body">
          <label className="field-label">
            {t('Directory')}
            {existingRelDir ? (
              <span className="mono field-fixed">{existingRelDir}</span>
            ) : (
              <input
                type="text"
                className="studio-input"
                autoFocus
                placeholder={t('A directory inside {path}', {
                  path: superior.rel_dir || superior.display_name,
                })}
                value={subdir}
                onChange={(event) => setSubdir(event.target.value)}
              />
            )}
          </label>
          <label className="field-label">
            {t('Name')}
            <input
              type="text"
              className="studio-input"
              placeholder={directoryName(relDir)}
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </label>
          <label className="field-label">
            Agent
            <select className="control-select" value={agent} onChange={(event) => setAgent(event.target.value)}>
              {AGENT_KINDS.map((kind) => (
                <option key={kind} value={kind}>
                  {kind}
                </option>
              ))}
            </select>
          </label>
          <label className="field-label">
            {t('Mission')}
            <textarea
              className="studio-textarea"
              placeholder={t('What this unit is responsible for. It becomes the charter of the unit.')}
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
            disabled={!complete || busy}
            onClick={() => void submit()}
          >
            {t('Create unit')}
          </button>
        </div>
      </div>
    </div>
  );
}
