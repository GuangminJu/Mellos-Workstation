import { t } from '../i18n/translate';

export type TerminalClipboardLike = Pick<Clipboard, 'readText'> & {
  read?: Clipboard['read'];
};

export async function readSmartClipboardPayload(
  onText: (text: string) => void,
  onImage: (file: File) => void,
  onFailure: (text: string) => void,
  clipboard: TerminalClipboardLike | undefined = typeof navigator !== 'undefined'
    ? navigator.clipboard
    : undefined,
): Promise<void> {
  if (!clipboard) {
    onFailure(t('Paste failed: the clipboard is unavailable in this window'));
    return;
  }

  if (typeof clipboard.read === 'function') {
    try {
      const items = await clipboard.read();
      for (const item of items) {
        const imageType = item.types.find((type) => type.startsWith('image/'));
        if (imageType) {
          const blob = await item.getType(imageType);
          const ext = imageType.split('/')[1] ?? 'png';
          onImage(new File([blob], `clipboard.${ext}`, { type: imageType }));
          return;
        }
      }
    } catch {
      // Fall through to readText when clipboard.read() is unsupported or rejects on plain text.
    }
  }

  try {
    const text = await clipboard.readText();
    if (text.length > 0) {
      onText(text);
    }
  } catch (error) {
    onFailure(
      t('Paste failed: {error}', { error: error instanceof Error ? error.message : String(error) }),
    );
  }
}
