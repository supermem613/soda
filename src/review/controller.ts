import { normalizeVdiffRecords } from "./normalize.js";
import type { VdiffProviders, VdiffSource } from "./providers.js";
import type { NormalizedVdiffRecord, VdiffRecord } from "./records.js";

export interface ReviewSnapshot {
  generation: number;
  records: NormalizedVdiffRecord[];
  sources: VdiffSource[];
  selectedFileIndex: number;
  loading: boolean;
  error?: string;
}

export type ReviewActionHandler = (action: unknown) => Promise<VdiffRecord[]>;
export type ReviewSubscriber = (snapshot: ReviewSnapshot) => void;

export class ReviewController {
  private generation = 0;
  private records: NormalizedVdiffRecord[] = [];
  private sources: VdiffSource[] = [];
  private selectedFileIndex = 0;
  private loading = false;
  private error: string | undefined;
  private detailRequest = 0;
  private readonly subscribers = new Set<ReviewSubscriber>();

  constructor(
    private readonly providers: VdiffProviders,
    private readonly actionHandler?: ReviewActionHandler,
  ) {}

  snapshot(): ReviewSnapshot {
    return {
      generation: this.generation,
      records: this.records,
      sources: this.sources,
      selectedFileIndex: this.selectedFileIndex,
      loading: this.loading,
      ...(this.error ? { error: this.error } : {}),
    };
  }

  subscribe(subscriber: ReviewSubscriber): () => void {
    this.subscribers.add(subscriber);
    subscriber(this.snapshot());
    return () => {
      this.subscribers.delete(subscriber);
    };
  }

  async refresh(): Promise<void> {
    const generation = ++this.generation;
    this.loading = true;
    this.error = undefined;
    this.emit();
    try {
      const records = normalizeVdiffRecords(await this.providers.getManifest());
      if (generation !== this.generation) {
        return;
      }
      this.records = records;
      this.clampSelection();
      this.emit();
      this.prefetchSelectedFileInBackground();
    } catch (err) {
      if (generation === this.generation) {
        this.error = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (generation === this.generation) {
        this.loading = false;
        this.emit();
      }
    }
  }

  async loadSources(): Promise<void> {
    if (!this.providers.getSources) {
      this.sources = [];
      this.emit();
      return;
    }
    this.sources = await this.providers.getSources();
    this.emit();
  }

  async selectSource(id: string): Promise<void> {
    if (!this.providers.getSource) {
      throw new Error("review source selection is unavailable");
    }
    const generation = ++this.generation;
    this.loading = true;
    this.emit();
    try {
      const records = await this.providers.getSource(id);
      if (generation === this.generation) {
        this.records = normalizeVdiffRecords(records);
        this.selectedFileIndex = 0;
        await this.prefetchSelectedFile(generation);
      }
    } finally {
      if (generation === this.generation) {
        this.loading = false;
        this.emit();
      }
    }
  }

  async dispatch(action: unknown): Promise<void> {
    if (!this.actionHandler) {
      throw new Error("review mutations are unavailable");
    }
    const generation = ++this.generation;
    const records = await this.actionHandler(action);
    if (generation === this.generation) {
      this.records = normalizeVdiffRecords(records);
      this.clampSelection();
      this.emit();
      this.prefetchSelectedFileInBackground();
    }
  }

  async selectNextFile(delta: number): Promise<void> {
    const records = this.selectableRecords();
    if (records.length === 0) {
      this.selectedFileIndex = 0;
      return;
    }
    this.selectedFileIndex = Math.max(0, Math.min(records.length - 1, this.selectedFileIndex + delta));
    this.emit();
    this.prefetchSelectedFileInBackground();
  }

  async selectFileIndex(fileIndex: number): Promise<void> {
    const selectedFile = this.records.filter((record) => record.kind === "file")[fileIndex];
    if (!selectedFile) {
      return;
    }
    const selectableIndex = this.selectableRecords().indexOf(selectedFile);
    if (selectableIndex < 0) {
      return;
    }
    this.selectedFileIndex = selectableIndex;
    this.emit();
    this.prefetchSelectedFileInBackground();
  }

  selectedFile(): NormalizedVdiffRecord | undefined {
    const selected = this.selectedRecord();
    return selected?.kind === "file" ? selected : undefined;
  }

  selectedRecord(): NormalizedVdiffRecord | undefined {
    return this.selectableRecords()[this.selectedFileIndex];
  }

  private async prefetchSelectedFile(
    generation: number,
    selected: NormalizedVdiffRecord | undefined = this.selectedFile(),
  ): Promise<void> {
    if (!selected || !this.providers.getFile || typeof selected.path !== "string") {
      return;
    }
    const records = await this.providers.getFile(selected.path, String(selected.cl ?? "default"));
    if (generation !== this.generation) {
      return;
    }
    const fullFile = normalizeVdiffRecords(records).find((record) => record.kind === "file");
    if (!fullFile) {
      return;
    }
    this.records = this.records.map((record) =>
      record.kind === "file" && record.path === selected.path ? fullFile : record
    );
  }

  private prefetchSelectedFileInBackground(): void {
    const generation = this.generation;
    const selected = this.selectedFile();
    if (!selected || !this.providers.getFile || typeof selected.path !== "string") {
      return;
    }
    const request = ++this.detailRequest;
    queueMicrotask(() => {
      void this.prefetchSelectedFile(generation, selected).then(() => {
        if (generation === this.generation && request === this.detailRequest) {
          this.error = undefined;
          this.emit();
        }
      }, (err: unknown) => {
        if (generation === this.generation && request === this.detailRequest) {
          this.error = err instanceof Error ? err.message : String(err);
          this.emit();
        }
      });
    });
  }

  private selectableRecords(): NormalizedVdiffRecord[] {
    return this.records.filter((record) =>
      record.kind === "file" || record.kind === "merge" || record.kind === "mergeChunk"
    );
  }

  private clampSelection(): void {
    this.selectedFileIndex = Math.min(this.selectedFileIndex, Math.max(0, this.selectableRecords().length - 1));
  }

  private emit(): void {
    const snapshot = this.snapshot();
    for (const subscriber of this.subscribers) {
      subscriber(snapshot);
    }
  }
}
