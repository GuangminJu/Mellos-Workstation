import type { AttachmentId } from '../domain/identifiers';

export interface PastedScreenshotDraft {
  readonly localId: string;
  readonly filename: string;
  readonly mimeType: string;
  readonly sizeBytes: number;
  readonly previewDataUrl: string;
  readonly base64Body: string;
  readonly uploadedAttachmentId: AttachmentId | null;
}

export function extractClipboardImageFile(clipboardData: DataTransfer | null): File | null {
  if (!clipboardData) return null;
  for (let i = 0; i < clipboardData.items.length; i += 1) {
    const item = clipboardData.items[i];
    if (item && item.kind === 'file' && item.type.startsWith('image/')) {
      const file = item.getAsFile();
      if (file) return file;
    }
  }
  return null;
}

export function readFileAsScreenshotDraft(file: File): Promise<PastedScreenshotDraft> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const dataUrl = typeof reader.result === 'string' ? reader.result : '';
      const commaIndex = dataUrl.indexOf(',');
      const base64Body = commaIndex >= 0 ? dataUrl.slice(commaIndex + 1) : '';
      const ext = file.type.split('/')[1] ?? 'png';
      resolve({
        localId: `clip_${Date.now()}_${Math.random().toString(36).slice(2, 7)}`,
        filename: file.name || `screenshot.${ext}`,
        mimeType: file.type || 'image/png',
        sizeBytes: file.size,
        previewDataUrl: dataUrl,
        base64Body,
        uploadedAttachmentId: null,
      });
    };
    reader.onerror = () => reject(new Error('Unable to read clipboard screenshot'));
    reader.readAsDataURL(file);
  });
}

export function formatByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
