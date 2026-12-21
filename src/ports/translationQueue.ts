import type { SubtitleLine } from "@/types";

const WAITING_LIMIT = 4;

// Every final is already in the transcript. Limit only optional translation work.
export class TranslationQueue {
  private readonly waiting: SubtitleLine[] = [];
  private busy = false;
  private closed = false;
  private warned = false;
  private paused?: Promise<void>;
  private release?: () => void;

  constructor(
    private readonly translate: (text: string) => Promise<string>,
    private readonly update: (row: SubtitleLine, text: string) => void,
    private readonly notice: (message: string) => void,
  ) {}

  push(row: SubtitleLine) {
    if (this.closed) return;
    if (!this.busy && !this.paused) {
      void this.run(row);
      return;
    }
    if (this.waiting.length === WAITING_LIMIT) {
      this.waiting.shift();
      this.warn("翻译暂时跟不上语速，已优先翻译最近几句。原文仍会保留。");
    }
    this.waiting.push(row);
  }

  // Freeze dispatch until native stop settles. A failed stop leaves the session running.
  pause() {
    if (!this.closed && !this.paused)
      this.paused = new Promise<void>((resolve) => {
        this.release = resolve;
      });
  }
  close() {
    this.closed = true;
    this.waiting.length = 0;
    this.resume();
  }
  resume() {
    this.paused = undefined;
    this.release?.();
    this.release = undefined;
    this.next();
  }
  private next() {
    if (this.closed || this.busy || this.paused) return;
    const row = this.waiting.shift();
    if (row) void this.run(row);
  }

  private warn(message: string) {
    if (this.warned || this.closed) return;
    this.warned = true;
    this.notice(message);
  }

  private async run(row: SubtitleLine) {
    this.busy = true;
    try {
      const text = await this.translate(row.sourceText);
      while (this.paused) await this.paused;
      if (!this.closed && text) {
        this.update(row, text);
        if (!this.waiting.length) this.warned = false;
      }
    } catch (error) {
      while (this.paused) await this.paused;
      this.warn("暂时无法翻译，已保留原文。" + String(error));
    } finally {
      this.busy = false;
      this.next();
    }
  }
}
