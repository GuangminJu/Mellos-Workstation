import { describe, expect, it } from 'vitest';
import type { IsoTimestamp, NodeId, WorkspaceId } from '../domain/identifiers';
import type { TreeSnapshot, UnitNode } from '../domain/tree';
import { flattenUnitTree, foldedBy } from '../rules/unitTreeLayout';
import {
  INITIAL_TRANSLATION_STATE,
  applyTranslatedTexts,
  applyTranslationUpdated,
  documentRequestKey,
  markTextsFailed,
  markTextsPending,
  recordBossExchange,
  selectTextsToTranslate,
  showTranslatedDocument,
  showUnitReplies,
  upsertUnitReply,
} from '../state/translationState';

const ROOT = '.' as NodeId;
const DESKTOP = 'apps/desktop' as NodeId;

describe('translation text cache & batching', () => {
  it('deduplicates, caps batch size, and skips cached, pending, and failed texts', () => {
    let state = INITIAL_TRANSLATION_STATE;
    const batch1 = selectTextsToTranslate(state, ['  A ', 'A', '', null, 'B', 'C'], 2);
    expect(batch1).toEqual(['A', 'B']);

    state = markTextsPending(state, batch1);
    expect(selectTextsToTranslate(state, ['A', 'B', 'C'], 4)).toEqual(['C']);

    state = applyTranslatedTexts(state, ['A', 'B'], ['甲', '乙']);
    expect(state.textCache.get('A')).toBe('甲');
    expect(state.textCache.get('B')).toBe('乙');
    expect(state.pendingTexts.size).toBe(0);

    state = markTextsPending(state, ['C']);
    state = markTextsFailed(state, ['C']);
    expect(selectTextsToTranslate(state, ['A', 'B', 'C', 'D'], 4)).toEqual(['D']);
  });
});

describe('replies and boss exchanges', () => {
  it('merges replies newest first and applies TranslationUpdated to matching reply', () => {
    let state = showUnitReplies(INITIAL_TRANSLATION_STATE, {
      node_id: DESKTOP,
      supported: true,
      replies: [
        {
          id: 'r1',
          created_at: '2026-12-25T08:00:00Z' as IsoTimestamp,
          original_text: 'First',
          translated_text: null,
          translation_status: 'pending',
          translation_error: null,
        },
      ],
    });
    state = upsertUnitReply(state, DESKTOP, {
      id: 'r2',
      created_at: '2026-12-25T08:02:00Z' as IsoTimestamp,
      original_text: 'Second',
      translated_text: null,
      translation_status: 'pending',
      translation_error: null,
    });

    expect(state.repliesByNode.get(DESKTOP)?.replies.map((r) => r.id)).toEqual(['r2', 'r1']);

    const effect = applyTranslationUpdated(state, {
      scope: 'reply',
      node_id: DESKTOP,
      target_id: 'r2',
      source_hash: 'h2',
      status: 'ready',
      translated_text: '第二条',
      blocks_ready: null,
      blocks_total: null,
      error: null,
    });
    expect(effect.refetchDocuments).toEqual([]);
    const updated = effect.state.repliesByNode.get(DESKTOP)?.replies[0];
    expect(updated?.translation_status).toBe('ready');
    expect(updated?.translated_text).toBe('第二条');
  });

  it('records local boss exchanges newest first', () => {
    let state = recordBossExchange(INITIAL_TRANSLATION_STATE, {
      id: 'b1',
      node_id: ROOT,
      native_text: '先看状态',
      english_text: 'Check status first',
      created_at: '2026-12-25T08:01:00Z' as IsoTimestamp,
      interrupted_wait: false,
    });
    state = recordBossExchange(state, {
      id: 'b2',
      node_id: ROOT,
      native_text: '继续执行',
      english_text: 'Proceed',
      created_at: '2026-12-25T08:02:00Z' as IsoTimestamp,
      interrupted_wait: true,
    });
    expect(state.bossExchangesByNode.get(ROOT)?.map((e) => e.id)).toEqual(['b2', 'b1']);
    expect(state.bossExchangesByNode.get(ROOT)?.[0]?.interrupted_wait).toBe(true);
  });
});

describe('document translation progress and large-doc refetch', () => {
  it('tracks incremental block progress and flags refetch when translated_text is null on ready', () => {
    const req = { kind: 'file' as const, rel_path: 'docs/plans/minimal-shape.md' };
    const key = documentRequestKey(req);
    let state = showTranslatedDocument(INITIAL_TRANSLATION_STATE, req, {
      target_key: key,
      source_hash: 'hash_1',
      original_md: '# Minimal Shape',
      translated_md: null,
      status: 'pending',
      blocks_total: 4,
      blocks_ready: 1,
      error: null,
    });

    // Partial block progress keeps status pending and triggers refetch only when omitted.
    const mid = applyTranslationUpdated(state, {
      scope: 'document',
      node_id: null,
      target_id: key,
      source_hash: 'hash_1',
      status: 'ready',
      translated_text: '# 最小形态（部分）',
      blocks_ready: 2,
      blocks_total: 4,
      error: null,
    });
    expect(mid.state.documentsByKey.get(key)?.status).toBe('pending');
    expect(mid.state.documentsByKey.get(key)?.blocks_ready).toBe(2);
    expect(mid.refetchDocuments).toEqual([]);

    // Large doc completion omits translated_text in WS payload -> triggers refetch.
    const done = applyTranslationUpdated(mid.state, {
      scope: 'document',
      node_id: null,
      target_id: key,
      source_hash: 'hash_1',
      status: 'ready',
      translated_text: null,
      blocks_ready: 4,
      blocks_total: 4,
      error: null,
    });
    expect(done.state.documentsByKey.get(key)?.status).toBe('ready');
    expect(done.refetchDocuments).toEqual([{ kind: 'file', rel_path: 'docs/plans/minimal-shape.md', refresh: false }]);
  });
});

describe('directory tree with project docs', () => {
  const unit = (id: NodeId, parent: NodeId | null, relDir: string): UnitNode => ({
    id,
    parent_id: parent,
    children: [],
    rel_dir: relDir,
    display_name: id,
    listed_in_codex_app: false,
    agent: 'agy',
    model: null,
    runtime_state: 'Dormant',
    status_summary: null,
    status_at: null,
    active_pty_id: null,
    awaiting_boss_key: false,
    queued_terminal_messages: 0,
    session_id: null,
  });

  const tree: TreeSnapshot = {
    workspace: {
      id: 'ws_1' as WorkspaceId,
      name: 'Mellos',
      repo_root: 'F:/Dev/Mellos',
      emergency_brake_active: false,
      emergency_brake_reason: null,
    },
    nodes: [unit(ROOT, null, '')],
    unmanaged_dirs: [{ rel_dir: 'docs', owner_node_id: ROOT }],
    topology_error: null,
  };

  it('lists .md docs under their directory in directories mode only, and omits them when absent', () => {
    const docs = [
      { rel_path: 'README.md', size_bytes: 500 },
      { rel_path: 'docs/guide.md', size_bytes: 900 },
    ];
    const inUnitsMode = flattenUnitTree(tree, foldedBy('all-open'), 'units', docs);
    expect(inUnitsMode.some((row) => row.kind === 'doc')).toBe(false);

    const withoutDocs = flattenUnitTree(tree, foldedBy('all-open'), 'directories');
    expect(withoutDocs.some((row) => row.kind === 'doc')).toBe(false);

    const withDocs = flattenUnitTree(tree, foldedBy('all-open'), 'directories', docs);
    expect(
      withDocs.map((row) =>
        row.kind === 'doc' ? `doc:${row.depth}:${row.relPath}` : `${row.kind}:${row.depth}:${row.relDir}`,
      ),
    ).toEqual(['unit:0:', 'folder:1:docs', 'doc:2:docs/guide.md', 'doc:1:README.md']);
  });
});
