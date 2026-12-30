import { useEffect, useRef } from 'react';
import { ArrowUpRight, FolderPlus, Terminal } from 'lucide-react';
import { t } from '../i18n/translate';

export type UnitMenuCommand = 'open_conversation' | 'open_popup' | 'create_subordinate';

export interface TreeContextMenuProps {
  readonly x: number;
  readonly y: number;
  readonly canCreateSubordinate?: boolean;
  readonly onSelectCommand: (command: UnitMenuCommand) => void;
  readonly onClose: () => void;
}

const MENU_WIDTH_PX = 236;
const MENU_HEIGHT_PX = 112;
const SCREEN_MARGIN_PX = 8;

export function TreeContextMenu({
  x,
  y,
  canCreateSubordinate = true,
  onSelectCommand,
  onClose,
}: TreeContextMenuProps) {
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

  const left = Math.max(SCREEN_MARGIN_PX, Math.min(x, window.innerWidth - MENU_WIDTH_PX - SCREEN_MARGIN_PX));
  const top = Math.max(SCREEN_MARGIN_PX, Math.min(y, window.innerHeight - MENU_HEIGHT_PX - SCREEN_MARGIN_PX));

  return (
    <div ref={menuRef} className="context-menu" style={{ left, top }} role="menu">
      <button type="button" className="context-menu-item" onClick={() => onSelectCommand('open_conversation')}>
        <Terminal size={13} />
        {t('Open conversation')}
      </button>
      <button type="button" className="context-menu-item" onClick={() => onSelectCommand('open_popup')}>
        <ArrowUpRight size={13} />
        {t('Open quick popup')}
      </button>
      {canCreateSubordinate && (
        <>
          <div className="context-menu-sep" />
          <button
            type="button"
            className="context-menu-item"
            onClick={() => onSelectCommand('create_subordinate')}
          >
            <FolderPlus size={13} />
            {t('Create subordinate unit…')}
          </button>
        </>
      )}
    </div>
  );
}
