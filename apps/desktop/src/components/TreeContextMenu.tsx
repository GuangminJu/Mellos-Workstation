import { useEffect, useRef } from 'react';
import {
  ArrowUpRight,
  Crown,
  FolderPlus,
  RefreshCw,
  Repeat2,
  SlidersHorizontal,
  Terminal,
  Trash2,
  Volume2,
} from 'lucide-react';
import type { TreeNode, UnmanagedDir } from '../domain/topology';
import { t } from '../i18n/translate';

export type ContextMenuTarget =
  | { readonly kind: 'managed'; readonly node: TreeNode }
  | { readonly kind: 'unmanaged'; readonly dir: UnmanagedDir };

export type ContextMenuCommand =
  | 'focus_conversation'
  | 'open_popup'
  | 'create_subdir'
  | 'designate_mode'
  | 'promote_leaf'
  | 'switch_agent'
  | 'graceful_handoff'
  | 'toggle_watch_voice'
  | 'request_delete';

export interface TreeContextMenuProps {
  readonly x: number;
  readonly y: number;
  readonly target: ContextMenuTarget;
  readonly onSelectCommand: (command: ContextMenuCommand, target: ContextMenuTarget) => void;
  readonly onClose: () => void;
}

export function TreeContextMenu(props: TreeContextMenuProps) {
  const { x, y, target, onSelectCommand, onClose } = props;
  const menuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    function handleOutside(event: MouseEvent) {
      if (menuRef.current && !menuRef.current.contains(event.target as Node)) {
        onClose();
      }
    }
    function handleEsc(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        onClose();
      }
    }
    window.addEventListener('mousedown', handleOutside);
    window.addEventListener('keydown', handleEsc);
    return () => {
      window.removeEventListener('mousedown', handleOutside);
      window.removeEventListener('keydown', handleEsc);
    };
  }, [onClose]);

  const clampedX = Math.min(x, window.innerWidth - 252);
  const clampedY = Math.min(y, window.innerHeight - 330);

  const isManaged = target.kind === 'managed';
  const mode = isManaged ? target.node.mode_config.mode : null;
  const canCreateSubdir = isManaged && mode === 'unit';
  const canPromote = canCreateSubdir;
  const isAgentless = isManaged && mode === 'frozen';

  return (
    <div
      ref={menuRef}
      className="context-menu"
      style={{ left: Math.max(8, clampedX), top: Math.max(8, clampedY) }}
      role="menu"
    >
      <button
        type="button"
        className="context-menu-item"
        onClick={() => onSelectCommand('focus_conversation', target)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <Terminal size={13} />
          {t('Open / Focus Live Conversation')}
        </span>
      </button>

      <button
        type="button"
        className="context-menu-item"
        onClick={() => onSelectCommand('open_popup', target)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <ArrowUpRight size={13} />
          {t('Open Quick Popup')}
        </span>
      </button>

      <div className="context-menu-sep" />

      <button
        type="button"
        className="context-menu-item"
        disabled={!canCreateSubdir}
        onClick={() => onSelectCommand('create_subdir', target)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <FolderPlus size={13} />
          {t('Create Managed Subdir…')}
        </span>
      </button>

      <button
        type="button"
        className="context-menu-item"
        onClick={() => onSelectCommand('designate_mode', target)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <SlidersHorizontal size={13} />
          {t('Designate Node Mode…')}
        </span>
      </button>

      <button
        type="button"
        className="context-menu-item"
        disabled={!canPromote}
        onClick={() => onSelectCommand('promote_leaf', target)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <Crown size={13} />
          {t('Split into Child Units…')}
        </span>
      </button>

      <div className="context-menu-sep" />

      <button
        type="button"
        className="context-menu-item"
        disabled={!isManaged || isAgentless}
        onClick={() => onSelectCommand('switch_agent', target)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <Repeat2 size={13} />
          {t('Switch Agent / Failover…')}
        </span>
      </button>

      <button
        type="button"
        className="context-menu-item"
        disabled={!isManaged || isAgentless}
        onClick={() => onSelectCommand('graceful_handoff', target)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <RefreshCw size={13} />
          {t('Graceful Handoff (≤10 lines)')}
        </span>
      </button>

      <button
        type="button"
        className="context-menu-item"
        disabled={!isManaged}
        onClick={() => onSelectCommand('toggle_watch_voice', target)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <Volume2 size={13} />
          {isManaged && target.node.watch_voice ? t('Disable Voice Watch') : t('Enable Voice Watch')}
        </span>
      </button>

      <div className="context-menu-sep" />

      <button
        type="button"
        className="context-menu-item danger"
        onClick={() => onSelectCommand('request_delete', target)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
          <Trash2 size={13} />
          {t('Request Delete…')}
        </span>
      </button>
    </div>
  );
}
