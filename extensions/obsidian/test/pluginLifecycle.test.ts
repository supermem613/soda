import assert from "node:assert/strict";
import fs from "node:fs";
import module from "node:module";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import type { App, PluginManifest } from "obsidian";

// Recorded from C:\Users\marcusm\repos\kb\.sd\journal\0000000002.ndjson
// (events 4b8810e9, 7d31c2e2, 55bb720e, and c6517e43).
const RECORDED_DIRTY_STATUS = JSON.stringify({
  ok: true,
  command: "status",
  schemaVersion: 2,
  timingMs: 12,
  data: {
    summary: {
      added: 0,
      ahead: 0,
      behind: 0,
      branch: "main",
      changed: 1,
      changelists: 1,
      clean: false,
      conflicts: 0,
      defaultOpened: 1,
      deleted: 0,
      opened: 1,
    },
  },
});

const RECORDED_SUBMIT_OK = JSON.stringify({
  ok: true,
  command: "submit",
  schemaVersion: 2,
  timingMs: 15,
  data: [{ commit: "9b0ca035c68037f9ce8d2bc4100ca019baf86df0" }],
});

const RECORDED_SYNC_OK = JSON.stringify({
  ok: true,
  command: "sync",
  schemaVersion: 2,
  timingMs: 20,
  data: [{ status: "synced", pushed: 1 }],
});

const RECORDED_SYNC_UNCLASSIFIED_ERROR = JSON.stringify({
  ok: false,
  command: "sync",
  schemaVersion: 2,
  timingMs: 10,
  error: "soda: remote transport failed while contacting origin",
  hint: "Run 'sd help' for usage.",
});

interface StubElementLike {
  tagName: string;
  type: string;
  textContent: string;
  title: string;
  children: StubElementLike[];
  replaceChildren(...children: StubElementLike[]): void;
  append(child: StubElementLike): void;
  addEventListener(type: string, listener: (event: unknown) => void): void;
  removeEventListener(type: string, listener: (event: unknown) => void): void;
  dispatch(type: string, event: unknown): void;
  remove(): void;
}

class StubElement implements StubElementLike {
  readonly tagName: string;
  type = "";
  textContent = "";
  title = "";
  children: StubElementLike[] = [];
  private readonly listeners = new Map<string, Array<(event: unknown) => void>>();

  constructor(tagName: string) {
    this.tagName = tagName;
  }

  replaceChildren(...children: StubElementLike[]): void {
    this.children = children;
  }

  append(child: StubElementLike): void {
    this.children.push(child);
  }

  addEventListener(type: string, listener: (event: unknown) => void): void {
    const existing = this.listeners.get(type) ?? [];
    existing.push(listener);
    this.listeners.set(type, existing);
  }

  removeEventListener(type: string, listener: (event: unknown) => void): void {
    const existing = this.listeners.get(type);
    if (!existing) return;
    this.listeners.set(
      type,
      existing.filter((registered) => registered !== listener),
    );
  }

  dispatch(type: string, event: unknown): void {
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }

  remove(): void {}
}

interface StubMenuItemRecord {
  title: string;
  onClick?: () => void;
}

interface StubMenuRecord {
  items: StubMenuItemRecord[];
  shownAtEvent?: unknown;
}

interface ObsidianHarness {
  notices: string[];
  commands: Map<string, () => void>;
  statusBarElements: StubElement[];
  menus: StubMenuRecord[];
  loadPluginClass(): Promise<new (app: App, manifest: PluginManifest) => {
    onload(): Promise<void>;
    onunload(): void;
    loadData(): Promise<unknown>;
    saveData(data: unknown): Promise<void>;
  }>;
  createApp(basePath: string): App;
  createManifest(version: string): PluginManifest;
}

let harnessPromise: Promise<ObsidianHarness> | undefined;

function getObsidianHarness(): Promise<ObsidianHarness> {
  if (harnessPromise) return harnessPromise;
  const created: Promise<ObsidianHarness> = (async () => {
    const notices: string[] = [];
    const commands = new Map<string, () => void>();
    const statusBarElements: StubElement[] = [];
    const menus: StubMenuRecord[] = [];

    class FakeFileSystemAdapter {
      private readonly basePath: string;
      constructor(basePath: string) {
        this.basePath = basePath;
      }
      getBasePath(): string {
        return this.basePath;
      }
    }

    class FakeNotice {
      constructor(message: string) {
        notices.push(String(message));
      }
    }

    class FakeMenuItem {
      readonly record: StubMenuItemRecord = { title: "" };
      setTitle(title: string) {
        this.record.title = title;
        return this;
      }
      setIcon(_icon: string) {
        return this;
      }
      onClick(callback: () => void) {
        this.record.onClick = callback;
        return this;
      }
    }

    class FakeMenu {
      readonly record: StubMenuRecord = { items: [] };
      constructor() {
        menus.push(this.record);
      }
      addItem(cb: (item: FakeMenuItem) => void) {
        const item = new FakeMenuItem();
        cb(item);
        this.record.items.push(item.record);
        return this;
      }
      addSeparator() {
        return this;
      }
      showAtMouseEvent(event: unknown) {
        this.record.shownAtEvent = event;
        return this;
      }
    }

    class FakePlugin {
      app: unknown;
      manifest: unknown;
      constructor(app: unknown, manifest: unknown) {
        this.app = app;
        this.manifest = manifest;
      }
      addStatusBarItem(): StubElement {
        const el = new StubElement("div");
        statusBarElements.push(el);
        return el;
      }
      addSettingTab(_tab: unknown): void {}
      addCommand(command: { id: string; callback: () => void }): void {
        commands.set(command.id, command.callback);
      }
      loadData(): Promise<unknown> {
        return Promise.resolve({});
      }
      saveData(_data: unknown): Promise<void> {
        return Promise.resolve();
      }
    }

    class FakePluginSettingTab {
      constructor(_app: unknown, _plugin: unknown) {}
    }

    class FakeSetting {
      constructor(_containerEl: unknown) {}
      setName() { return this; }
      setDesc() { return this; }
      addText() { return this; }
    }

    (globalThis as Record<string, unknown>).__sodaObsidianTestStub = {
      FileSystemAdapter: FakeFileSystemAdapter,
      Menu: FakeMenu,
      Notice: FakeNotice,
      Plugin: FakePlugin,
      PluginSettingTab: FakePluginSettingTab,
      Setting: FakeSetting,
    };

    const stubUrl = "soda-test://obsidian";
    const settingsTabStubUrl = "soda-test://settingsTab";
    module.registerHooks({
      resolve(specifier, context, nextResolve) {
        if (specifier === "obsidian") {
          return { shortCircuit: true, url: stubUrl };
        }
        if (specifier === "./ui/settingsTab.ts") {
          return { shortCircuit: true, url: settingsTabStubUrl };
        }
        return nextResolve(specifier, context);
      },
      load(url, context, nextLoad) {
        if (url === stubUrl) {
          return {
            shortCircuit: true,
            format: "module",
            source: `
              const stub = globalThis.__sodaObsidianTestStub;
              export const FileSystemAdapter = stub.FileSystemAdapter;
              export const Menu = stub.Menu;
              export const Notice = stub.Notice;
              export const Plugin = stub.Plugin;
              export const PluginSettingTab = stub.PluginSettingTab;
              export const Setting = stub.Setting;
            `,
          };
        }
        if (url === settingsTabStubUrl) {
          return {
            shortCircuit: true,
            format: "module",
            source: `export class SodaSettingsTab { constructor(_app, _plugin, _settings, onSave) { globalThis.__sodaObsidianTestStub.lastOnSave = onSave; } }`,
          };
        }
        return nextLoad(url, context);
      },
    });

    const mod = await import("../src/main.ts");
    return {
      notices,
      commands,
      statusBarElements,
      menus,
      loadPluginClass: () => Promise.resolve(mod.default),
      createApp: (basePath: string) =>
        ({ vault: { adapter: new FakeFileSystemAdapter(basePath) } }) as unknown as App,
      createManifest: (version: string) => ({ version }) as PluginManifest,
    };
  })();
  harnessPromise = created;
  return created;
}

function installDocument(): () => void {
  const previousDocument = (globalThis as { document?: Document }).document;
  const previousWindow = (globalThis as { window?: unknown }).window;
  const store = new Map<string, string>();
  Object.defineProperty(globalThis, "document", {
    configurable: true,
    value: { createElement: (tag: string) => new StubElement(tag) },
  });
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: {
      localStorage: {
        getItem: (key: string) => store.get(key) ?? null,
        setItem: (key: string, value: string) => {
          store.set(key, String(value));
        },
      },
    },
  });
  return () => {
    Object.defineProperty(globalThis, "document", {
      configurable: true,
      value: previousDocument,
    });
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      value: previousWindow,
    });
  };
}

function createFakeSdExecutable(
  dir: string,
  logPath: string,
  responses: Record<string, string>,
): string {
  const scriptPath = path.join(dir, "fake-sd.mjs");
  fs.writeFileSync(
    scriptPath,
    `import fs from "node:fs";
const args = process.argv.slice(2);
const logPath = ${JSON.stringify(logPath)};
const responses = ${JSON.stringify(responses)};
fs.appendFileSync(logPath, JSON.stringify(args) + "\\n");
const key = args[0] ?? "";
process.stdout.write(responses[key] ?? JSON.stringify({ ok: true, schemaVersion: 2, data: {} }));
`,
    "utf8",
  );

  if (process.platform === "win32") {
    const cmdPath = path.join(dir, "fake-sd.cmd");
    fs.writeFileSync(
      cmdPath,
      `@echo off\r\n"${process.execPath}" "${scriptPath}" %*\r\n`,
      "utf8",
    );
    return cmdPath;
  }

  const shPath = path.join(dir, "fake-sd.sh");
  fs.writeFileSync(
    shPath,
    `#!/usr/bin/env sh\nexec "${process.execPath}" "${scriptPath}" "$@"\n`,
    { encoding: "utf8", mode: 0o755 },
  );
  return shPath;
}

async function waitForCondition(
  check: () => boolean,
  timeoutMs = 5_000,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (check()) return;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  assert.fail(`Condition was not met within ${timeoutMs}ms.`);
}

function readCalls(logPath: string): string[][] {
  if (!fs.existsSync(logPath)) return [];
  return fs
    .readFileSync(logPath, "utf8")
    .trim()
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line) as string[]);
}

test("automatic submit and sync keeps plugin data.json unchanged on disk after sync completes", async () => {
  const harness = await getObsidianHarness();
  harness.notices.length = 0;
  harness.commands.clear();
  harness.statusBarElements.length = 0;
  harness.menus.length = 0;
  const restoreDocument = installDocument();
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-obsidian-sync-"));
  const pluginDir = path.join(
    tempRoot,
    ".obsidian",
    "plugins",
    "soda-for-obsidian",
  );
  fs.mkdirSync(pluginDir, { recursive: true });
  const dataJsonPath = path.join(pluginDir, "data.json");
  const logPath = path.join(tempRoot, "sd-calls.jsonl");
  const sdExecutable = createFakeSdExecutable(tempRoot, logPath, {
    status: RECORDED_DIRTY_STATUS,
    submit: RECORDED_SUBMIT_OK,
    sync: RECORDED_SYNC_OK,
  });

  const initialData = {
    settings: {
      sdPath: sdExecutable,
      submitDescription: "vault",
      syncIntervalMinutes: 5,
    },
    automation: {
      lastSyncSuccess: Date.now() - 10 * 60_000,
    },
  };
  const initialJson = JSON.stringify(initialData, null, 2);
  fs.writeFileSync(dataJsonPath, initialJson, "utf8");

  const PluginClass = await harness.loadPluginClass();
  const plugin = new PluginClass(
    harness.createApp(tempRoot),
    harness.createManifest("0.2.1"),
  );
  plugin.loadData = () =>
    Promise.resolve(JSON.parse(fs.readFileSync(dataJsonPath, "utf8")));
  let saveCalls = 0;
  plugin.saveData = (data: unknown) => {
    saveCalls += 1;
    fs.writeFileSync(dataJsonPath, JSON.stringify(data, null, 2), "utf8");
    return Promise.resolve();
  };

  try {
    await plugin.onload();
    const statusBar = harness.statusBarElements.at(-1);
    assert.ok(statusBar, "Expected status bar item to be created.");
    await waitForCondition(() => statusBar.title === "synced");

    assert.deepEqual(readCalls(logPath), [
      ["status", "-s"],
      ["submit", "-d", "vault"],
      ["sync"],
    ]);
    assert.equal(saveCalls, 0, "Expected saveData not to be called during sync.");
    // After submit + sync succeeds, vault data.json must remain equal to its
    // pre-sync content so Soda keeps the vault clean after every cycle.
    assert.equal(
      fs.readFileSync(dataJsonPath, "utf8"),
      initialJson,
      "Expected vault data.json to remain equal to its pre-sync content after sync.",
    );

    // Reloading the plugin must see the machine-local lastSyncSuccess so it
    // schedules the next interval instead of immediately running again.
    plugin.onunload();
    const reloaded = new PluginClass(
      harness.createApp(tempRoot),
      harness.createManifest("0.2.1"),
    );
    reloaded.loadData = plugin.loadData;
    reloaded.saveData = plugin.saveData;
    try {
      await reloaded.onload();
      const reloadedStatusBar = harness.statusBarElements.at(-1);
      assert.ok(reloadedStatusBar, "Expected reloaded status bar item.");
      assert.match(
        reloadedStatusBar.children[0]?.textContent ?? "",
        /^Soda · sync in [1-5]m$/,
      );
    } finally {
      reloaded.onunload();
    }
  } finally {
    plugin.onunload();
    restoreDocument();
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("manual sync surfaces an error notice when sd returns an unclassified failure", async () => {
  const harness = await getObsidianHarness();
  harness.notices.length = 0;
  harness.commands.clear();
  harness.statusBarElements.length = 0;
  harness.menus.length = 0;
  const restoreDocument = installDocument();
  const tempRoot = fs.mkdtempSync(
    path.join(os.tmpdir(), "soda-obsidian-manual-fail-"),
  );
  const logPath = path.join(tempRoot, "sd-calls.jsonl");
  const sdExecutable = createFakeSdExecutable(tempRoot, logPath, {
    status: RECORDED_DIRTY_STATUS,
    sync: RECORDED_SYNC_UNCLASSIFIED_ERROR,
  });

  const PluginClass = await harness.loadPluginClass();
  const plugin = new PluginClass(
    harness.createApp(tempRoot),
    harness.createManifest("0.2.1"),
  );
  plugin.loadData = () =>
    Promise.resolve({
      settings: {
        sdPath: sdExecutable,
        submitDescription: "vault",
        syncIntervalMinutes: 0,
      },
      automation: {},
    });
  plugin.saveData = () => Promise.resolve();

  try {
    await plugin.onload();
    const statusBar = harness.statusBarElements.at(-1);
    assert.ok(statusBar, "Expected status bar item to be created.");
    const syncNow = harness.commands.get("soda-obsidian:sync-now");
    assert.ok(syncNow, "Expected soda-obsidian:sync-now command to be registered.");
    syncNow();

    await waitForCondition(() =>
      statusBar.title.includes("remote transport failed while contacting origin"),
    );

    assert.ok(
      harness.notices.some((notice) =>
        notice.includes("remote transport failed while contacting origin"),
      ),
      `Expected manual Sync now failure notice, observed notices: ${JSON.stringify(harness.notices)}`,
    );
  } finally {
    plugin.onunload();
    restoreDocument();
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("status bar right-click menu pauses, resumes, and forces submit and sync while keeping double-click pause", async () => {
  const harness = await getObsidianHarness();
  harness.notices.length = 0;
  harness.commands.clear();
  harness.statusBarElements.length = 0;
  harness.menus.length = 0;
  const restoreDocument = installDocument();
  const tempRoot = fs.mkdtempSync(
    path.join(os.tmpdir(), "soda-obsidian-menu-"),
  );
  const logPath = path.join(tempRoot, "sd-calls.jsonl");
  const sdExecutable = createFakeSdExecutable(tempRoot, logPath, {
    status: RECORDED_DIRTY_STATUS,
    submit: RECORDED_SUBMIT_OK,
    sync: RECORDED_SYNC_OK,
  });

  const PluginClass = await harness.loadPluginClass();
  const plugin = new PluginClass(
    harness.createApp(tempRoot),
    harness.createManifest("0.2.1"),
  );
  plugin.loadData = () =>
    Promise.resolve({
      settings: {
        sdPath: sdExecutable,
        submitDescription: "vault",
        syncIntervalMinutes: 5,
      },
      automation: {
        lastSyncSuccess: Date.now(),
      },
    });
  plugin.saveData = () => Promise.resolve();

  try {
    await plugin.onload();
    const statusBar = harness.statusBarElements.at(-1);
    assert.ok(statusBar, "Expected status bar item to be created.");

    // Right-click while active offers Submit and sync now + Pause sync.
    const firstEvent = { preventDefault() {} };
    statusBar.dispatch("contextmenu", firstEvent);
    const activeMenu = harness.menus.at(-1);
    assert.ok(activeMenu, "Expected right-click menu to open.");
    assert.equal(activeMenu.shownAtEvent, firstEvent);
    const pauseItem = activeMenu.items.find((item) => item.title === "Pause sync");
    assert.ok(pauseItem?.onClick, "Expected Pause sync item in active menu.");
    pauseItem.onClick();
    assert.equal(statusBar.children[0]?.textContent, "Soda · sync paused");

    // Right-click while paused offers Resume sync and still allows forced Submit and sync now.
    statusBar.dispatch("contextmenu", { preventDefault() {} });
    const pausedMenu = harness.menus.at(-1);
    assert.ok(pausedMenu, "Expected right-click menu while paused.");
    const forceItem = pausedMenu.items.find(
      (item) => item.title === "Submit and sync now",
    );
    const resumeItem = pausedMenu.items.find((item) => item.title === "Resume sync");
    assert.ok(forceItem?.onClick, "Expected Submit and sync now item.");
    assert.ok(resumeItem?.onClick, "Expected Resume sync item while paused.");

    forceItem.onClick();
    await waitForCondition(() => statusBar.title === "synced");
    assert.deepEqual(readCalls(logPath), [
      ["status", "-s"],
      ["submit", "-d", "vault"],
      ["sync"],
    ]);
    // Forced run while user-paused must keep automatic sync paused.
    assert.equal(statusBar.children[0]?.textContent, "Soda · sync paused");

    resumeItem.onClick();
    assert.match(statusBar.children[0]?.textContent ?? "", /^Soda · sync in [1-5]m$/);
  } finally {
    plugin.onunload();
    restoreDocument();
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("status bar right-click menu omits Pause sync when automatic sync is disabled", async () => {
  const harness = await getObsidianHarness();
  harness.notices.length = 0;
  harness.commands.clear();
  harness.statusBarElements.length = 0;
  harness.menus.length = 0;
  const restoreDocument = installDocument();
  const tempRoot = fs.mkdtempSync(
    path.join(os.tmpdir(), "soda-obsidian-menu-off-"),
  );
  const logPath = path.join(tempRoot, "sd-calls.jsonl");
  const sdExecutable = createFakeSdExecutable(tempRoot, logPath, {
    status: RECORDED_DIRTY_STATUS,
  });

  const PluginClass = await harness.loadPluginClass();
  const plugin = new PluginClass(
    harness.createApp(tempRoot),
    harness.createManifest("0.2.1"),
  );
  plugin.loadData = () =>
    Promise.resolve({
      settings: {
        sdPath: sdExecutable,
        submitDescription: "vault",
        syncIntervalMinutes: 0,
      },
      automation: {},
    });
  plugin.saveData = () => Promise.resolve();

  try {
    await plugin.onload();
    const statusBar = harness.statusBarElements.at(-1);
    assert.ok(statusBar, "Expected status bar item to be created.");
    statusBar.dispatch("contextmenu", { preventDefault() {} });
    const offMenu = harness.menus.at(-1);
    assert.ok(offMenu, "Expected right-click menu when sync is off.");
    assert.deepEqual(
      offMenu.items.map((item) => item.title),
      ["Submit and sync now", "Submit now"],
    );
  } finally {
    plugin.onunload();
    restoreDocument();
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("coalesced forced submit while paused does not record a false lastSyncSuccess timestamp", async () => {
  const harness = await getObsidianHarness();
  harness.notices.length = 0;
  harness.commands.clear();
  harness.statusBarElements.length = 0;
  harness.menus.length = 0;
  const restoreDocument = installDocument();
  const tempRoot = fs.mkdtempSync(
    path.join(os.tmpdir(), "soda-obsidian-coalesce-ts-"),
  );
  const logPath = path.join(tempRoot, "sd-calls.jsonl");
  const startedGate = path.join(tempRoot, "submit-started");
  const releaseGate = path.join(tempRoot, "submit-release");
  const scriptPath = path.join(tempRoot, "gated-sd.mjs");
  fs.writeFileSync(
    scriptPath,
    `import fs from "node:fs";
const args = process.argv.slice(2);
const logPath = ${JSON.stringify(logPath)};
const startedGate = ${JSON.stringify(startedGate)};
const releaseGate = ${JSON.stringify(releaseGate)};
const responses = ${JSON.stringify({
      status: RECORDED_DIRTY_STATUS,
      submit: RECORDED_SUBMIT_OK,
      sync: RECORDED_SYNC_OK,
    })};
fs.appendFileSync(logPath, JSON.stringify(args) + "\\n");
const key = args[0] ?? "";
if (key === "submit" && !fs.existsSync(startedGate)) {
  fs.writeFileSync(startedGate, "1", "utf8");
  while (!fs.existsSync(releaseGate)) {
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}
process.stdout.write(responses[key] ?? JSON.stringify({ ok: true, schemaVersion: 2, data: {} }));
`,
    "utf8",
  );
  const sdExecutable = process.platform === "win32"
    ? (() => {
        const cmdPath = path.join(tempRoot, "gated-sd.cmd");
        fs.writeFileSync(
          cmdPath,
          `@echo off\r\n"${process.execPath}" "${scriptPath}" %*\r\n`,
          "utf8",
        );
        return cmdPath;
      })()
    : (() => {
        const shPath = path.join(tempRoot, "gated-sd.sh");
        fs.writeFileSync(
          shPath,
          `#!/usr/bin/env sh\nexec "${process.execPath}" "${scriptPath}" "$@"\n`,
          { encoding: "utf8", mode: 0o755 },
        );
        return shPath;
      })();

  const initialLastSync = Date.now() - 10 * 60_000;
  const PluginClass = await harness.loadPluginClass();
  const plugin = new PluginClass(
    harness.createApp(tempRoot),
    harness.createManifest("0.2.1"),
  );
  plugin.loadData = () =>
    Promise.resolve({
      settings: {
        sdPath: sdExecutable,
        submitDescription: "vault",
        syncIntervalMinutes: 5,
      },
      automation: {
        lastSyncSuccess: initialLastSync,
      },
    });
  plugin.saveData = () => Promise.resolve();

  try {
    await plugin.onload();
    const statusBar = harness.statusBarElements.at(-1);
    assert.ok(statusBar, "Expected status bar item.");
    const submitNow = harness.commands.get("soda-obsidian:submit-now");
    assert.ok(submitNow, "Expected submit-now command.");

    // Start manual submit synchronously before the 0ms overdue scheduler tick runs.
    submitNow();
    await waitForCondition(() => fs.existsSync(startedGate));
    // Wait until the overdue scheduler tick has queued behind the active submit.
    await waitForCondition(() =>
      statusBar.title === "Soda submit and sync started.",
    );

    // Pause automatic sync and click Submit now from the status bar context menu.
    statusBar.dispatch("contextmenu", { preventDefault() {} });
    const pauseItem = harness.menus
      .at(-1)
      ?.items.find((item) => item.title === "Pause sync");
    assert.ok(pauseItem?.onClick, "Expected Pause sync item.");
    pauseItem.onClick();

    statusBar.dispatch("contextmenu", { preventDefault() {} });
    const forcedSubmitItem = harness.menus
      .at(-1)
      ?.items.find((item) => item.title === "Submit now");
    assert.ok(forcedSubmitItem?.onClick, "Expected Submit now item.");
    forcedSubmitItem.onClick();

    fs.writeFileSync(releaseGate, "1", "utf8");
    await waitForCondition(() => readCalls(logPath).length >= 4);
    await waitForCondition(
      () => statusBar.children[0]?.textContent === "Soda · sync paused",
    );

    assert.deepEqual(readCalls(logPath), [
      ["status", "-s"],
      ["submit", "-d", "vault"],
      ["status", "-s"],
      ["submit", "-d", "vault"],
    ]);
    const localStorage = (
      globalThis as unknown as {
        window: { localStorage: { getItem(key: string): string | null } };
      }
    ).window.localStorage;
    const storageKey = `soda-for-obsidian:lastSyncSuccess:${tempRoot}`;
    assert.equal(
      localStorage.getItem(storageKey),
      String(initialLastSync),
      "Expected lastSyncSuccess to remain unchanged when sync did not run.",
    );
  } finally {
    plugin.onunload();
    restoreDocument();
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("completing a superseded run after saving settings preserves syncing status for the new runtime", async () => {
  const harness = await getObsidianHarness();
  harness.notices.length = 0;
  harness.commands.clear();
  harness.statusBarElements.length = 0;
  harness.menus.length = 0;
  const restoreDocument = installDocument();
  const tempRoot = fs.mkdtempSync(
    path.join(os.tmpdir(), "soda-obsidian-epoch-"),
  );
  const logPath = path.join(tempRoot, "sd-calls.jsonl");
  const run1Started = path.join(tempRoot, "run1-started");
  const run1Release = path.join(tempRoot, "run1-release");
  const run2Started = path.join(tempRoot, "run2-started");
  const run2Release = path.join(tempRoot, "run2-release");
  const scriptPath = path.join(tempRoot, "epoch-sd.mjs");
  fs.writeFileSync(
    scriptPath,
    `import fs from "node:fs";
const args = process.argv.slice(2);
const logPath = ${JSON.stringify(logPath)};
const run1Started = ${JSON.stringify(run1Started)};
const run1Release = ${JSON.stringify(run1Release)};
const run2Started = ${JSON.stringify(run2Started)};
const run2Release = ${JSON.stringify(run2Release)};
const responses = ${JSON.stringify({
      status: RECORDED_DIRTY_STATUS,
      submit: RECORDED_SUBMIT_OK,
      sync: RECORDED_SYNC_OK,
    })};
fs.appendFileSync(logPath, JSON.stringify(args) + "\\n");
const key = args[0] ?? "";
if (key === "submit") {
  const desc = args[2] ?? "";
  if (desc === "first") {
    fs.writeFileSync(run1Started, String(process.pid), "utf8");
    while (!fs.existsSync(run1Release)) {
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
  } else if (desc === "second") {
    fs.writeFileSync(run2Started, String(process.pid), "utf8");
    while (!fs.existsSync(run2Release)) {
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
  }
}
process.stdout.write(responses[key] ?? JSON.stringify({ ok: true, schemaVersion: 2, data: {} }));
`,
    "utf8",
  );
  const sdExecutable = process.platform === "win32"
    ? (() => {
        const cmdPath = path.join(tempRoot, "epoch-sd.cmd");
        fs.writeFileSync(
          cmdPath,
          `@echo off\r\n"${process.execPath}" "${scriptPath}" %*\r\n`,
          "utf8",
        );
        return cmdPath;
      })()
    : (() => {
        const shPath = path.join(tempRoot, "epoch-sd.sh");
        fs.writeFileSync(
          shPath,
          `#!/usr/bin/env sh\nexec "${process.execPath}" "${scriptPath}" "$@"\n`,
          { encoding: "utf8", mode: 0o755 },
        );
        return shPath;
      })();

  const PluginClass = await harness.loadPluginClass();
  const plugin = new PluginClass(
    harness.createApp(tempRoot),
    harness.createManifest("0.2.1"),
  );
  plugin.loadData = () =>
    Promise.resolve({
      settings: {
        sdPath: sdExecutable,
        submitDescription: "first",
        syncIntervalMinutes: 5,
      },
      automation: {
        lastSyncSuccess: Date.now(),
      },
    });
  plugin.saveData = () => Promise.resolve();

  try {
    await plugin.onload();
    const statusBar = harness.statusBarElements.at(-1);
    assert.ok(statusBar, "Expected status bar item.");
    const submitNow = harness.commands.get("soda-obsidian:submit-now");
    assert.ok(submitNow, "Expected submit-now command.");

    // Start run 1 on runtime epoch 1.
    submitNow();
    await waitForCondition(() => fs.existsSync(run1Started));
    assert.equal(statusBar.children[0]?.textContent, "Soda · syncing...");

    // Save settings to replace runtime while run 1 is still in flight.
    const onSave = (
      globalThis as unknown as {
        __sodaObsidianTestStub: {
          lastOnSave?: (settings: {
            sdPath: string;
            submitDescription: string;
            syncIntervalMinutes: number;
          }) => Promise<void>;
        };
      }
    ).__sodaObsidianTestStub.lastOnSave;
    assert.ok(onSave, "Expected settings tab save callback.");
    await onSave({
      sdPath: sdExecutable,
      submitDescription: "second",
      syncIntervalMinutes: 5,
    });

    // Start run 2 on runtime epoch 2.
    submitNow();
    await waitForCondition(() => fs.existsSync(run2Started));
    assert.equal(statusBar.children[0]?.textContent, "Soda · syncing...");

    // Complete superseded run 1 while run 2 is still active.
    const run1Pid = Number(fs.readFileSync(run1Started, "utf8"));
    const run2Pid = Number(fs.readFileSync(run2Started, "utf8"));
    fs.writeFileSync(run1Release, "1", "utf8");
    const waitExited = (pid: number) =>
      waitForCondition(() => {
        try {
          process.kill(pid, 0);
          return false;
        } catch {
          return true;
        }
      });
    await waitExited(run1Pid);
    await new Promise((resolve) => setImmediate(resolve));
    await new Promise((resolve) => setTimeout(resolve, 50));

    try {
      // Status bar must stay on syncing because run 2 is still in flight.
      assert.equal(statusBar.children[0]?.textContent, "Soda · syncing...");
    } finally {
      fs.writeFileSync(run2Release, "1", "utf8");
      await waitExited(run2Pid);
    }

    await waitForCondition(() =>
      /^Soda · sync in [1-5]m$/.test(statusBar.children[0]?.textContent ?? ""),
    );
  } finally {
    fs.writeFileSync(run1Release, "1", "utf8");
    fs.writeFileSync(run2Release, "1", "utf8");
    plugin.onunload();
    restoreDocument();
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("saving settings before the first sync preserves a migrated legacy lastSyncSuccess across reload", async () => {
  const harness = await getObsidianHarness();
  harness.notices.length = 0;
  harness.commands.clear();
  harness.statusBarElements.length = 0;
  harness.menus.length = 0;
  const restoreDocument = installDocument();
  const tempRoot = fs.mkdtempSync(
    path.join(os.tmpdir(), "soda-obsidian-migrate-"),
  );
  const pluginDir = path.join(
    tempRoot,
    ".obsidian",
    "plugins",
    "soda-for-obsidian",
  );
  fs.mkdirSync(pluginDir, { recursive: true });
  const dataJsonPath = path.join(pluginDir, "data.json");
  const logPath = path.join(tempRoot, "sd-calls.jsonl");
  const sdExecutable = createFakeSdExecutable(tempRoot, logPath, {
    status: RECORDED_DIRTY_STATUS,
    submit: RECORDED_SUBMIT_OK,
    sync: RECORDED_SYNC_OK,
  });

  const legacyTimestamp = Date.now() - 10 * 60_000;
  fs.writeFileSync(
    dataJsonPath,
    JSON.stringify({
      settings: {
        sdPath: sdExecutable,
        submitDescription: "vault",
        syncIntervalMinutes: 0,
      },
      automation: {
        lastSyncSuccess: legacyTimestamp,
      },
    }),
    "utf8",
  );

  const PluginClass = await harness.loadPluginClass();
  const plugin = new PluginClass(
    harness.createApp(tempRoot),
    harness.createManifest("0.2.1"),
  );
  plugin.loadData = () =>
    Promise.resolve(JSON.parse(fs.readFileSync(dataJsonPath, "utf8")));
  plugin.saveData = (data: unknown) => {
    fs.writeFileSync(dataJsonPath, JSON.stringify(data, null, 2), "utf8");
    return Promise.resolve();
  };

  try {
    await plugin.onload();
    const onSave = (
      globalThis as unknown as {
        __sodaObsidianTestStub: {
          lastOnSave?: (settings: {
            sdPath: string;
            submitDescription: string;
            syncIntervalMinutes: number;
          }) => Promise<void>;
        };
      }
    ).__sodaObsidianTestStub.lastOnSave;
    assert.ok(onSave, "Expected settings tab save callback.");

    // Save settings while automatic sync is still off so no sync runs yet.
    await onSave({
      sdPath: sdExecutable,
      submitDescription: "updated",
      syncIntervalMinutes: 0,
    });
    const localStorage = (
      globalThis as unknown as {
        window: { localStorage: { getItem(key: string): string | null } };
      }
    ).window.localStorage;
    assert.equal(
      localStorage.getItem(`soda-for-obsidian:lastSyncSuccess:${tempRoot}`),
      String(legacyTimestamp),
      "Expected legacy lastSyncSuccess to migrate into machine-local storage before settings overwrite data.json.",
    );
    plugin.onunload();

    // Re-enable automatic sync on disk and reload; migrated timestamp must
    // still be overdue and trigger catch-up immediately.
    const saved = JSON.parse(fs.readFileSync(dataJsonPath, "utf8")) as {
      settings: {
        sdPath: string;
        submitDescription: string;
        syncIntervalMinutes: number;
      };
    };
    saved.settings.syncIntervalMinutes = 5;
    fs.writeFileSync(dataJsonPath, JSON.stringify(saved, null, 2), "utf8");

    const reloaded = new PluginClass(
      harness.createApp(tempRoot),
      harness.createManifest("0.2.1"),
    );
    reloaded.loadData = plugin.loadData;
    reloaded.saveData = plugin.saveData;
    try {
      await reloaded.onload();
      const reloadedStatusBar = harness.statusBarElements.at(-1);
      assert.ok(reloadedStatusBar, "Expected reloaded status bar item.");
      await waitForCondition(() => reloadedStatusBar.title === "synced");
      assert.deepEqual(readCalls(logPath), [
        ["status", "-s"],
        ["submit", "-d", "updated"],
        ["sync"],
      ]);
    } finally {
      reloaded.onunload();
    }
  } finally {
    plugin.onunload();
    restoreDocument();
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});
