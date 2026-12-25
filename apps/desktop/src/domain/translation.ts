import type { IsoTimestamp, NodeId } from './identifiers';
import { uiLanguage, type UiLanguage } from '../i18n/translate';

export const TRANSLATION_DIRECTIONS = ['to_english', 'to_boss'] as const;
export type TranslationDirection = (typeof TRANSLATION_DIRECTIONS)[number];

export const TRANSLATION_PRIORITIES = ['interactive', 'background'] as const;
export type TranslationPriority = (typeof TRANSLATION_PRIORITIES)[number];

export const TRANSLATION_STATUSES = ['none', 'pending', 'ready', 'failed'] as const;
export type TranslationStatus = (typeof TRANSLATION_STATUSES)[number];

export const TRANSLATION_UPDATE_STATUSES = ['ready', 'failed'] as const;
export type TranslationUpdateStatus = (typeof TRANSLATION_UPDATE_STATUSES)[number];

export const TRANSLATION_SCOPES = ['reply', 'document'] as const;
export type TranslationScope = (typeof TRANSLATION_SCOPES)[number];

export const DOCUMENT_KINDS = ['charter', 'instructions', 'file'] as const;
export type DocumentKind = (typeof DOCUMENT_KINDS)[number];

/** Single source of truth for bidirectional translation mode: active iff UI language is non-English. */
export function isTranslationMode(language: UiLanguage = uiLanguage()): boolean {
  return language !== 'en';
}

export interface TranslatedTextItem {
  readonly source_hash: string;
  readonly translated_text: string;
  readonly cached: boolean;
}

export interface UnitReply {
  readonly id: string;
  readonly created_at: IsoTimestamp;
  readonly original_text: string;
  readonly translated_text: string | null;
  readonly translation_status: TranslationStatus;
  readonly translation_error: string | null;
}

export interface UnitRepliesSnapshot {
  readonly node_id: NodeId;
  readonly supported: boolean;
  readonly replies: readonly UnitReply[];
}

export interface WorkspaceDocFile {
  readonly rel_path: string;
  readonly size_bytes: number;
}

export type DocumentRequest =
  | { readonly kind: 'charter'; readonly node_id: NodeId; readonly refresh?: boolean }
  | { readonly kind: 'instructions'; readonly node_id: NodeId; readonly refresh?: boolean }
  | { readonly kind: 'file'; readonly rel_path: string; readonly refresh?: boolean };

export interface TranslatedDocument {
  readonly target_key: string;
  readonly source_hash: string;
  readonly original_md: string;
  readonly translated_md: string | null;
  readonly status: TranslationStatus;
  readonly blocks_total: number;
  readonly blocks_ready: number;
  readonly error: string | null;
}

export interface BossMessageOutcome {
  readonly interrupted_wait: boolean;
}

/** Local record of a message the BOSS sent through the native input bar, echoed in the reply stream. */
export interface BossExchange {
  readonly id: string;
  readonly node_id: NodeId;
  readonly native_text: string;
  readonly english_text: string;
  readonly created_at: IsoTimestamp;
  readonly interrupted_wait: boolean;
}

export interface TranslationUpdatePayload {
  readonly scope: TranslationScope;
  readonly node_id: NodeId | null;
  readonly target_id: string;
  readonly source_hash: string;
  readonly status: TranslationUpdateStatus;
  readonly translated_text: string | null;
  readonly blocks_ready: number | null;
  readonly blocks_total: number | null;
  readonly error: string | null;
}
