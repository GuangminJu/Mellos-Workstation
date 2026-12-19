import type { ITerminalAddon, Terminal } from '@xterm/xterm';

export const MAX_WEBGL_CONTEXTS = 4;

export type RendererMode = 'webgl' | 'dom-fallback';

export interface WebglAddonLike extends ITerminalAddon {
  onContextLoss(listener: () => void): unknown;
  dispose(): void;
}

export type WebglAddonFactory = () => WebglAddonLike;

export type WebglLeaseOutcome =
  | { readonly kind: 'attached'; readonly mode: 'webgl' }
  | { readonly kind: 'fallback'; readonly mode: 'dom-fallback'; readonly reason: string };

interface ActiveSlot {
  readonly slotId: string;
  readonly terminal: Terminal;
  readonly addon: WebglAddonLike;
  readonly onModeChanged: (mode: RendererMode) => void;
  lastTouched: number;
}

export class WebglContextPool {
  private readonly capacity: number;
  private readonly slots = new Map<string, ActiveSlot>();
  private tick = 0;

  public constructor(capacity: number = MAX_WEBGL_CONTEXTS) {
    if (!Number.isInteger(capacity) || capacity < 1) {
      throw new Error('WebglContextPool capacity must be a positive integer');
    }
    this.capacity = capacity;
  }

  public activeCount(): number {
    return this.slots.size;
  }

  public hasActiveSlot(slotId: string): boolean {
    return this.slots.has(slotId);
  }

  public acquire(
    slotId: string,
    terminal: Terminal,
    createAddon: WebglAddonFactory,
    onModeChanged: (mode: RendererMode) => void,
  ): WebglLeaseOutcome {
    const existing = this.slots.get(slotId);
    if (existing) {
      existing.lastTouched = ++this.tick;
      return { kind: 'attached', mode: 'webgl' };
    }

    if (this.slots.size >= this.capacity) {
      this.evictLeastRecentlyUsed();
    }

    let addon: WebglAddonLike | null = null;
    let lostSynchronously = false;

    try {
      const created = createAddon();
      addon = created;
      created.onContextLoss(() => {
        if (this.slots.get(slotId)?.addon === created) {
          this.handleContextLoss(slotId, created);
        } else if (!this.slots.has(slotId)) {
          lostSynchronously = true;
        }
      });
      terminal.loadAddon(addon);

      if (lostSynchronously) {
        try {
          addon.dispose();
        } catch {
          // Context already lost during attach.
        }
        onModeChanged('dom-fallback');
        return {
          kind: 'fallback',
          mode: 'dom-fallback',
          reason: 'webgl_context_lost_during_attach',
        };
      }

      this.slots.set(slotId, {
        slotId,
        terminal,
        addon,
        onModeChanged,
        lastTouched: ++this.tick,
      });
      onModeChanged('webgl');
      return { kind: 'attached', mode: 'webgl' };
    } catch (error) {
      if (addon) {
        try {
          addon.dispose();
        } catch {
          // Safe cleanup after failed loadAddon.
        }
      }
      onModeChanged('dom-fallback');
      return {
        kind: 'fallback',
        mode: 'dom-fallback',
        reason: error instanceof Error ? error.message : 'webgl_unavailable',
      };
    }
  }

  public release(slotId: string): void {
    const slot = this.slots.get(slotId);
    if (!slot) {
      return;
    }
    this.slots.delete(slotId);
    try {
      slot.addon.dispose();
    } catch {
      // Disposing an already-lost WebGL context is safe to ignore.
    }
  }

  public releaseAll(): void {
    const keys = Array.from(this.slots.keys());
    for (const key of keys) {
      this.release(key);
    }
  }

  private handleContextLoss(slotId: string, addon: WebglAddonLike): void {
    const slot = this.slots.get(slotId);
    if (!slot || slot.addon !== addon) {
      return;
    }
    this.slots.delete(slotId);
    try {
      slot.addon.dispose();
    } catch {
      // Context already lost.
    }
    slot.onModeChanged('dom-fallback');
  }

  private evictLeastRecentlyUsed(): void {
    let oldest: ActiveSlot | undefined;
    for (const slot of this.slots.values()) {
      if (!oldest || slot.lastTouched < oldest.lastTouched) {
        oldest = slot;
      }
    }
    if (!oldest) {
      return;
    }
    this.slots.delete(oldest.slotId);
    try {
      oldest.addon.dispose();
    } catch {
      // Safe cleanup on eviction.
    }
    oldest.onModeChanged('dom-fallback');
  }
}
