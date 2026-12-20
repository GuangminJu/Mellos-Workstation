import { t } from '../i18n/translate';

export interface PastedImage {
  readonly mimeType: string;
  readonly base64Body: string;
}

export function readPastedImage(file: File): Promise<PastedImage> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const dataUrl = typeof reader.result === 'string' ? reader.result : '';
      const commaIndex = dataUrl.indexOf(',');
      resolve({
        mimeType: file.type || 'image/png',
        base64Body: commaIndex >= 0 ? dataUrl.slice(commaIndex + 1) : '',
      });
    };
    reader.onerror = () => reject(new Error(t('Unable to read the pasted screenshot')));
    reader.readAsDataURL(file);
  });
}
