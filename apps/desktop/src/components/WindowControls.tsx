import { useEffect, useState } from 'react';
import { Copy, Minus, Square, X } from 'lucide-react';
import { desktopWindow, type DesktopWindow } from '../api/tauriBridge';
import { t } from '../i18n/translate';

/**
 * The window's own minimize, maximize and close buttons, for a window drawn without the
 * system's title bar. Renders nothing in a browser, which has its own.
 */
export function WindowControls() {
  const [win, setWin] = useState<DesktopWindow | null>(null);
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    let stopWatching: (() => void) | null = null;
    let gone = false;
    void desktopWindow().then(async (found) => {
      if (!found || gone) return;
      setWin(found);
      setMaximized(await found.isMaximized());
      const unlisten = await found.onResized(() => {
        void found.isMaximized().then(setMaximized);
      });
      if (gone) unlisten();
      else stopWatching = unlisten;
    });
    return () => {
      gone = true;
      stopWatching?.();
    };
  }, []);

  if (!win) return null;

  return (
    <div className="window-controls">
      <button
        type="button"
        className="window-control"
        title={t('Minimize')}
        aria-label={t('Minimize')}
        onClick={() => void win.minimize()}
      >
        <Minus size={14} />
      </button>
      <button
        type="button"
        className="window-control"
        title={maximized ? t('Restore') : t('Maximize')}
        aria-label={maximized ? t('Restore') : t('Maximize')}
        onClick={() => void win.toggleMaximize()}
      >
        {maximized ? <Copy size={12} /> : <Square size={12} />}
      </button>
      <button
        type="button"
        className="window-control close"
        title={t('Close')}
        aria-label={t('Close')}
        onClick={() => void win.close()}
      >
        <X size={14} />
      </button>
    </div>
  );
}
