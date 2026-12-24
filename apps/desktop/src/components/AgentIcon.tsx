import { useId } from 'react';
import { Minus, SquareTerminal } from 'lucide-react';
import { t } from '../i18n/translate';

export interface AgentIconProps {
  /** The unit's agent as its `node.toml` names it; `null` for a unit that has none. */
  readonly agent: string | null;
  readonly size?: number;
}

const CLAUDE_RAYS = Array.from({ length: 10 }, (_, ray) => (ray * 360) / 10);

function ClaudeMark({ size }: { readonly size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <g stroke="#d97757" strokeWidth="2.6" strokeLinecap="round">
        {CLAUDE_RAYS.map((angle) => (
          <line key={angle} x1="12" y1="8.4" x2="12" y2="2.6" transform={`rotate(${angle} 12 12)`} />
        ))}
      </g>
    </svg>
  );
}

const CODEX_PETALS = [0, 60, 120, 180, 240, 300];

function CodexMark({ size }: { readonly size: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <g fill="none" stroke="#e6e8ee" strokeWidth="1.7" strokeLinejoin="round">
        {CODEX_PETALS.map((angle) => (
          <path key={angle} d="M12 12 L12 3.2 L17.4 6.3 L17.4 11.2" transform={`rotate(${angle} 12 12)`} />
        ))}
      </g>
    </svg>
  );
}

function AgyMark({ size }: { readonly size: number }) {
  const gradientId = useId();
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <defs>
        <linearGradient id={gradientId} x1="0" y1="1" x2="1" y2="0">
          <stop offset="0" stopColor="#4285f4" />
          <stop offset="0.55" stopColor="#a56bf5" />
          <stop offset="1" stopColor="#f0715a" />
        </linearGradient>
      </defs>
      <path
        d="M3.5 20.5 C7 20.5 8.2 4 12 4 C15.8 4 17 20.5 20.5 20.5"
        fill="none"
        stroke={`url(#${gradientId})`}
        strokeWidth="3.2"
        strokeLinecap="round"
      />
    </svg>
  );
}

/** The mark of the agent that runs a unit, in place of its name; the name is the tooltip. */
export function AgentIcon({ agent, size = 13 }: AgentIconProps) {
  const name = agent ?? t('no Agent');
  return (
    <span className="agent-icon" title={name} role="img" aria-label={name}>
      {agent === 'claude' ? (
        <ClaudeMark size={size} />
      ) : agent === 'codex' ? (
        <CodexMark size={size} />
      ) : agent === 'agy' ? (
        <AgyMark size={size} />
      ) : agent === null ? (
        <Minus size={size} />
      ) : (
        <SquareTerminal size={size} />
      )}
    </span>
  );
}
