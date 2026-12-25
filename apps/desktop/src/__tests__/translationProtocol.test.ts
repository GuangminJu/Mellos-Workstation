import { describe, expect, it, vi } from 'vitest';
import { createHttpDaemonClient } from '../api/daemonClient';
import { decodeEventsFrame } from '../api/eventDecoders';
import { parseNodeId, parseWorkspaceId } from '../domain/identifiers';
import { isTranslationMode } from '../domain/translation';

function clientRecording(answer: unknown) {
  const calls: { url: string; method: string; body: unknown }[] = [];
  const fetchImpl = vi.fn(async (url: string | URL | Request, init?: RequestInit) => {
    calls.push({
      url: String(url),
      method: init?.method ?? 'GET',
      body: typeof init?.body === 'string' ? JSON.parse(init.body) : null,
    });
    return new Response(JSON.stringify(answer), { status: 200 });
  }) as typeof fetch;
  const client = createHttpDaemonClient({
    baseUrl: 'http://daemon',
    wsBaseUrl: 'ws://daemon',
    daemonKey: null,
    fetchImpl,
  });
  return { client, calls };
}

function envelope(event: unknown) {
  return { seq: 11, timestamp: 1_797_669_060_000, workspace_id: 'ws_1', event };
}

describe('translation mode switch', () => {
  it('derives solely from non-English UI language', () => {
    expect(isTranslationMode('en')).toBe(false);
    expect(isTranslationMode('zh-CN')).toBe(true);
  });
});

describe('translation HTTP contract', () => {
  const ws = parseWorkspaceId('ws_1');
  const root = parseNodeId('.');
  const desktop = parseNodeId('apps/desktop');
  if (!ws.ok || !root.ok || !desktop.ok) throw new Error('ids must parse');

  it('posts { message } to boss-message and reads optional interrupted_wait', async () => {
    const waiting = clientRecording({ interrupted_wait: true });
    const res1 = await waiting.client.sendBossMessage(ws.value, desktop.value, 'Please check tests.');
    expect(res1).toEqual({ ok: true, value: { interrupted_wait: true } });
    expect(waiting.calls[0]).toEqual({
      url: 'http://daemon/api/v1/workspaces/ws_1/nodes/apps%2Fdesktop/boss-message',
      method: 'POST',
      body: { message: 'Please check tests.' },
    });

    const plain = clientRecording({ delivered: true });
    const res2 = await plain.client.sendBossMessage(ws.value, root.value, 'Hello');
    expect(res2).toEqual({ ok: true, value: { interrupted_wait: false } });
    expect(plain.calls[0]?.url).toBe('http://daemon/api/v1/workspaces/ws_1/nodes/~root/boss-message');
  });

  it('calls translate, replies, docs, and translate-document with exact contract shapes', async () => {
    const translated = clientRecording({
      items: [{ source_hash: 'h1', translated_text: 'Check the build', cached: false }],
    });
    const tRes = await translated.client.translateTexts(ws.value, {
      direction: 'to_english',
      texts: ['检查一下构建'],
      priority: 'interactive',
    });
    expect(tRes).toEqual({
      ok: true,
      value: [{ source_hash: 'h1', translated_text: 'Check the build', cached: false }],
    });
    expect(translated.calls[0]).toEqual({
      url: 'http://daemon/api/v1/workspaces/ws_1/translate',
      method: 'POST',
      body: { direction: 'to_english', texts: ['检查一下构建'], priority: 'interactive' },
    });

    const replies = clientRecording({
      node_id: 'apps/desktop',
      supported: true,
      replies: [
        {
          id: 'r1',
          created_at: '2026-12-25T08:00:00Z',
          original_text: 'All checks passed.',
          translated_text: '所有检查已通过。',
          translation_status: 'ready',
          translation_error: null,
        },
      ],
    });
    const rRes = await replies.client.listReplies(ws.value, desktop.value, 20, true);
    expect(rRes.ok && rRes.value.supported && rRes.value.replies).toHaveLength(1);
    expect(replies.calls[0]?.url).toBe(
      'http://daemon/api/v1/workspaces/ws_1/nodes/apps%2Fdesktop/replies?limit=20&translate=true',
    );

    const docs = clientRecording({
      files: [{ rel_path: 'docs/plans/minimal-shape.md', size_bytes: 12345 }],
    });
    const dRes = await docs.client.listWorkspaceDocs(ws.value);
    expect(dRes).toEqual({
      ok: true,
      value: [{ rel_path: 'docs/plans/minimal-shape.md', size_bytes: 12345 }],
    });

    const docTrans = clientRecording({
      target_key: 'file:docs/plans/minimal-shape.md',
      source_hash: 'sha_doc',
      original_md: '# Title',
      translated_md: '# 标题',
      status: 'ready',
      blocks_total: 2,
      blocks_ready: 2,
      error: null,
    });
    const dtRes = await docTrans.client.translateDocument(ws.value, {
      kind: 'file',
      rel_path: 'docs/plans/minimal-shape.md',
      refresh: true,
    });
    expect(dtRes.ok && dtRes.value.translated_md).toBe('# 标题');
    expect(docTrans.calls[0]).toEqual({
      url: 'http://daemon/api/v1/workspaces/ws_1/translate-document',
      method: 'POST',
      body: { kind: 'file', rel_path: 'docs/plans/minimal-shape.md', refresh: true },
    });
  });
});

describe('translation WS events', () => {
  it('decodes NodeReplyUpdated and TranslationUpdated for replies and large documents', () => {
    const replyEvent = decodeEventsFrame(
      envelope({
        type: 'NodeReplyUpdated',
        node_id: 'apps/desktop',
        reply: {
          id: 'r2',
          created_at: '2026-12-25T08:05:00Z',
          original_text: 'Ready.',
          translated_text: null,
          translation_status: 'pending',
          translation_error: null,
        },
      }),
    );
    expect(replyEvent.ok && replyEvent.value.kind === 'event').toBe(true);
    if (replyEvent.ok && replyEvent.value.kind === 'event') {
      expect(replyEvent.value.envelope.event.type).toBe('NodeReplyUpdated');
    }

    const docEvent = decodeEventsFrame(
      envelope({
        type: 'TranslationUpdated',
        scope: 'document',
        node_id: null,
        target_id: 'file:README.md',
        source_hash: 'abc123',
        status: 'ready',
        translated_text: null,
        blocks_ready: 4,
        blocks_total: 4,
        error: null,
      }),
    );
    expect(docEvent.ok && docEvent.value.kind === 'event').toBe(true);
    if (docEvent.ok && docEvent.value.kind === 'event') {
      expect(docEvent.value.envelope.event).toEqual({
        type: 'TranslationUpdated',
        update: {
          scope: 'document',
          node_id: null,
          target_id: 'file:README.md',
          source_hash: 'abc123',
          status: 'ready',
          translated_text: null,
          blocks_ready: 4,
          blocks_total: 4,
          error: null,
        },
      });
    }
  });

  it('rejects TranslationUpdated with invalid scope or status', () => {
    const badScope = decodeEventsFrame(
      envelope({
        type: 'TranslationUpdated',
        scope: 'unknown',
        node_id: null,
        target_id: 'x',
        source_hash: 'h',
        status: 'ready',
        translated_text: null,
        blocks_ready: null,
        blocks_total: null,
        error: null,
      }),
    );
    expect(badScope.ok).toBe(false);
  });
});
