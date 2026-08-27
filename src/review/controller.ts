import { createReviewSelectableIdentifier, getReviewFiles } from "./fileIndex.js";
import { normalizeVdiffRecords } from "./normalize.js";
import type { VdiffProviders, VdiffSource } from "./providers.js";
import type { NormalizedVdiffRecord, VdiffRecord } from "./records.js";
import { isRuntimeString } from "../domain/runtime-type.js";

export interface ReviewSnapshot {
  generation: number;
  records: NormalizedVdiffRecord[];
  sources: VdiffSource[];
  selectedFileIndex: number;
  selectedFileId: string | null;
  loading: boolean;
  error?: string;
}

export type ReviewActionHandler = <TUnparsed>(action: TUnparsed) => Promise<VdiffRecord[]>;
export type ReviewSubscriber = (snapshot: ReviewSnapshot) => void;

export class ReviewController {
  private generation = 0;
  private records: NormalizedVdiffRecord[] = [];
  private sources: VdiffSource[] = [];
  private selectedFileIndex = 0;
  private selectedFileId: string | null = null;
  private loading = false;
  private error: string | undefined;
  private detailRequest = 0;
  private readonly subscribers = new Set<ReviewSubscriber>();

  constructor(
    private readonly providers: VdiffProviders,
    private readonly actionHandler?: ReviewActionHandler,
  ) {}

  snapshot(): ReviewSnapshot {
    const snap: ReviewSnapshot = {
      generation: this.generation,
      records: this.records,
      sources: this.sources,
      selectedFileIndex: this.selectedFileIndex,
      selectedFileId: this.selectedFileId,
      loading: this.loading,
    };
    if (this.error) {
      snap.error = this.error;
    }
    return snap;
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
      this.reconcileSelection();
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
        this.setSelectionByIndex(0);
        await this.prefetchSelectedFile(generation);
      }
    } finally {
      if (generation === this.generation) {
        this.loading = false;
        this.emit();
      }
    }
  }

  async dispatch<TUnparsed>(action: TUnparsed): Promise<void> {
    if (!this.actionHandler) {
      throw new Error("review mutations are unavailable");
    }
    const generation = ++this.generation;
    const records = await this.actionHandler(action);
    if (generation === this.generation) {
      this.records = normalizeVdiffRecords(records);
      this.reconcileSelection();
      this.emit();
      this.prefetchSelectedFileInBackground();
    }
  }

  async selectNextFile(delta: number): Promise<void> {
    const records = this.selectableRecords();
    if (records.length === 0) {
      this.setSelectionByIndex(0);
      return;
    }
    this.setSelectionByIndex(this.selectedFileIndex + delta);
    this.emit();
    this.prefetchSelectedFileInBackground();
  }

  async selectFileIndex(fileIndex: number): Promise<void> {
    const selectedFile = getReviewFiles(/* SAFETY: asserted as VdiffRecord[]. */ this.records as VdiffRecord[])[fileIndex];
    if (!selectedFile) {
      return;
    }
    const selectableIndex = this.selectableRecords().findIndex(
      (record) => createReviewSelectableIdentifier(/* SAFETY: asserted as VdiffRecord. */ record as VdiffRecord)
        === createReviewSelectableIdentifier(selectedFile),
    );
    if (selectableIndex < 0) {
      return;
    }
    this.setSelectionByIndex(selectableIndex);
    this.emit();
    this.prefetchSelectedFileInBackground();
  }

  async selectFileId(fileId: string): Promise<void> {
    const selectableIndex = this.selectableRecords().findIndex(
      (record) => createReviewSelectableIdentifier(/* SAFETY: asserted as VdiffRecord. */ record as VdiffRecord) === fileId,
    );
    if (selectableIndex < 0) {
      return;
    }
    this.setSelectionByIndex(selectableIndex);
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
    if (!selected || !this.providers.getFile || !isRuntimeString(selected.path)) {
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
    if (!selected || !this.providers.getFile || !isRuntimeString(selected.path)) {
      return;
    }
    const request = ++this.detailRequest;
    queueMicrotask(() => {
      void this.prefetchSelectedFile(generation, selected).then(() => {
        if (generation === this.generation && request === this.detailRequest) {
          this.error = undefined;
          this.emit();
        }
      }, <TUnparsed>(err: TUnparsed) => {
        if (generation === this.generation && request === this.detailRequest) {
          this.error = err instanceof Error ? err.message : String(err);
          this.emit();
        }
      });
    });
  }

  private selectableRecords(): NormalizedVdiffRecord[] {
    const files = /* SAFETY: asserted as NormalizedVdiffRecord[]. */ getReviewFiles(/* SAFETY: asserted as VdiffRecord[]. */ this.records as VdiffRecord[]) as NormalizedVdiffRecord[];
    const merges = this.records.filter(
      (record) => record.kind === "merge" || record.kind === "mergeChunk",
    );
    return [...files, ...merges];
  }

  private setSelectionByIndex(index: number): void {
    const selectable = this.selectableRecords();
    if (selectable.length === 0) {
      this.selectedFileIndex = 0;
      this.selectedFileId = null;
      return;
    }
    this.selectedFileIndex = Math.max(0, Math.min(selectable.length - 1, index));
    this.selectedFileId = createReviewSelectableIdentifier(
      /* SAFETY: asserted as VdiffRecord. */ selectable[this.selectedFileIndex] as VdiffRecord,
    );
  }

  private reconcileSelection(): void {
    const selectable = this.selectableRecords();
    if (selectable.length === 0) {
      this.selectedFileIndex = 0;
      this.selectedFileId = null;
      return;
    }
    if (this.selectedFileId) {
      const byId = selectable.findIndex(
        (record) => createReviewSelectableIdentifier(/* SAFETY: asserted as VdiffRecord. */ record as VdiffRecord) === this.selectedFileId,
      );
      if (byId >= 0) {
        this.selectedFileIndex = byId;
        return;
      }
    }
    this.setSelectionByIndex(this.selectedFileIndex);
  }

  private emit(): void {
    const snapshot = this.snapshot();
    for (const subscriber of this.subscribers) {
      subscriber(snapshot);
    }
  }
}
