const MIN_BACKOFF_MS = 600;
const MAX_BACKOFF_MS = 10_000;
const BACKOFF_FACTOR = 1.8;

export class ReconnectBackoff {
  private delayMs = MIN_BACKOFF_MS;
  private timer: number | null = null;

  public schedule(attempt: () => void): void {
    this.cancel();
    const delay = this.delayMs;
    this.delayMs = Math.min(this.delayMs * BACKOFF_FACTOR, MAX_BACKOFF_MS);
    this.timer = window.setTimeout(() => {
      this.timer = null;
      attempt();
    }, delay);
  }

  public reset(): void {
    this.delayMs = MIN_BACKOFF_MS;
  }

  public cancel(): void {
    if (this.timer !== null) {
      window.clearTimeout(this.timer);
      this.timer = null;
    }
  }
}
