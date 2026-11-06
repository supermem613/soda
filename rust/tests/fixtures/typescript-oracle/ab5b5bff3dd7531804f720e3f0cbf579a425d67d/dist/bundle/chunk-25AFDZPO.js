import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  localConfigValue,
  noteLocalConfigUnset,
  noteLocalConfigWrite,
  unsetLocalConfigValue,
  writeLocalConfigValue
} from "./chunk-3MS64B5W.js";
import {
  buildGitInterlockProvenanceRecord,
  compareAndSwapGitInterlockProvenance,
  ensureDir,
  gitInterlockHooksDir,
  readGitInterlockProvenance,
  recordGitInterlockProvenance,
  repoWorkspaceDir,
  runGitRaw
} from "./chunk-5OFI3CXK.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/git/interlock.ts
import path from "node:path";
var REQUIRED_HOOKS = ["pre-commit", "reference-transaction", "pre-push"];
var DEVELOPER_DISABLED_MARKERS = [".disabled", ".developer-disabled"];
function normalizeHooksPath(hooksPath, repoRoot) {
  const trimmed = hooksPath.trim();
  if (!trimmed) {
    return "";
  }
  if (path.isAbsolute(trimmed)) {
    return path.normalize(trimmed);
  }
  return path.normalize(path.resolve(repoRoot, trimmed));
}
function managedHooksDir(repoRoot) {
  return gitInterlockHooksDir(repoWorkspaceDir(repoRoot));
}
function inspectConfiguredHooksPath(repoRoot) {
  return localConfigValue(repoRoot, "core.hooksPath");
}
function isSodaManagedHooksPath(hooksPath, repoRoot) {
  const normalized = normalizeHooksPath(hooksPath, repoRoot);
  return normalized === managedHooksDir(repoRoot);
}
function expectedHookBody(hookName) {
  switch (hookName) {
    case "pre-commit":
    case "reference-transaction":
      return hookBody("commit", "sd submit");
    case "pre-push":
      return hookBody("push", "sd push");
    default:
      return hookBody("commit", "sd submit");
  }
}
function writeManagedHook(hooksDir, hookName, body) {
  const hookPath = path.join(hooksDir, hookName);
  fs.writeFileSync(hookPath, body, "utf8");
  fs.chmodSync(hookPath, 493);
}
function writePriorPathPointer(hooksDir, resolvedHooksPath) {
  const text = `${resolvedHooksPath.replace(/\\/g, "/")}
`;
  fs.writeFileSync(path.join(hooksDir, "prior.path"), text, "utf8");
}
function hookBody(blockedVerb, guidance) {
  return [
    "#!/bin/sh",
    "",
    'hook_dir=$(CDPATH= cd -- "$(dirname "$0")" && pwd)',
    "hook_path=$0",
    'prior_dir_file="$hook_dir/prior.path"',
    "prior_hook_path=",
    'if [ -f "$prior_dir_file" ]; then',
    '  IFS= read -r prior_dir < "$prior_dir_file" || true',
    '  prior_hook_path="$prior_dir/$(basename "$hook_path")"',
    "fi",
    'guard_path="$hook_dir/.dispatching-$(basename "$hook_path")"',
    "",
    'if [ -f "$guard_path" ]; then',
    "  echo 'soda: managed hook recursion detected' >&2",
    "  exit 1",
    "fi",
    "",
    // Prefer the soda-injected env slot (zero git spawn). Fall back to git config
    // for developer allow markers written only into the repo config.
    'if [ "${SODA_GIT_INTERLOCK_ALLOW-}" = "1" ] || [ "$(git config --bool --get soda.gitInterlock.allow 2>/dev/null)" = "true" ]; then',
    '  if [ -n "$prior_hook_path" ] && [ -f "$prior_hook_path" ]; then',
    '    : > "$guard_path"',
    '    "$prior_hook_path" "$@"',
    "    status=$?",
    '    rm -f "$guard_path"',
    '    exit "$status"',
    "  fi",
    "  exit 0",
    "fi",
    "",
    'if [ -f "$hook_dir/.developer-disabled" ] || [ -f "$hook_dir/.disabled" ]; then',
    "  exit 0",
    "fi",
    "",
    `echo 'soda: raw git ${blockedVerb} blocked in this sd-powered repo' >&2`,
    `echo 'Use "${guidance}" instead.' >&2`,
    "exit 1",
    ""
  ].join("\n");
}
function inspectDeveloperDisabledState(hooksDir) {
  for (const marker of DEVELOPER_DISABLED_MARKERS) {
    const markerPath = path.join(hooksDir, marker);
    if (fs.existsSync(markerPath)) {
      const reason = marker === ".developer-disabled" ? fs.readFileSync(markerPath, "utf8").trim() || null : null;
      return { disabled: true, reason, markerPath };
    }
  }
  return { disabled: false, reason: null, markerPath: null };
}
function writeDeveloperDisabledMarker(hooksDir, reason) {
  ensureDir(hooksDir);
  const markerPath = path.join(hooksDir, ".developer-disabled");
  fs.writeFileSync(markerPath, reason.trim() || "developer bypass", "utf8");
  const legacyMarkerPath = path.join(hooksDir, ".disabled");
  if (fs.existsSync(legacyMarkerPath)) {
    fs.rmSync(legacyMarkerPath, { force: true });
  }
}
function inspectManagedHooks(hooksDir) {
  return REQUIRED_HOOKS.map((hookName) => {
    const hookPath = path.join(hooksDir, hookName);
    const exists = fs.existsSync(hookPath);
    const body = exists ? fs.readFileSync(hookPath, "utf8") : null;
    return {
      name: hookName,
      path: hookPath,
      exists,
      matches: body !== null && body === expectedHookBody(hookName)
    };
  });
}
function removeDeveloperDisabledMarkers(hooksDir) {
  for (const marker of DEVELOPER_DISABLED_MARKERS) {
    const markerPath = path.join(hooksDir, marker);
    if (fs.existsSync(markerPath)) {
      fs.rmSync(markerPath, { force: true });
    }
  }
}
function gitConfigHooksPath(hooksDir) {
  return hooksDir.replace(/\\/g, "/");
}
function inspectGitInterlock(repoRoot, options) {
  const resolvedRepoRoot = path.resolve(repoRoot);
  const workspaceDir = repoWorkspaceDir(resolvedRepoRoot);
  const hooksDir = managedHooksDir(resolvedRepoRoot);
  const configuredHooksPath = options && "configuredHooksPath" in options ? options.configuredHooksPath ?? null : inspectConfiguredHooksPath(resolvedRepoRoot);
  const isManaged = configuredHooksPath ? isSodaManagedHooksPath(configuredHooksPath, resolvedRepoRoot) : false;
  const hooks = inspectManagedHooks(hooksDir);
  const missingHooks = hooks.filter((hook) => !hook.exists).map((hook) => hook.name);
  const staleHooks = hooks.filter((hook) => hook.exists && !hook.matches).map((hook) => hook.name);
  const developerDisabledState = inspectDeveloperDisabledState(hooksDir);
  const developerDisabled = developerDisabledState.disabled;
  const developerDisabledReason = developerDisabledState.reason;
  let status = "healthy";
  let healthy = false;
  if (developerDisabled) {
    status = "developer-disabled";
  } else if (!configuredHooksPath) {
    status = "missing-core-hooks-path";
  } else if (!isManaged) {
    status = "user-owned-hooks-path";
  } else if (missingHooks.length > 0 || staleHooks.length > 0) {
    status = "missing-stale-managed-hooks";
  } else {
    healthy = true;
  }
  return {
    repoRoot: resolvedRepoRoot,
    workspaceDir,
    hooksDir,
    configuredHooksPath,
    isManaged,
    installed: healthy,
    healthy,
    status,
    developerDisabled,
    developerDisabledReason,
    missingHooks,
    staleHooks,
    hooks
  };
}
function inspectDeveloperGitInterlock(repoRoot) {
  const resolvedRepoRoot = path.resolve(repoRoot);
  const hooksDir = managedHooksDir(resolvedRepoRoot);
  const state = inspectDeveloperDisabledState(hooksDir);
  return {
    disabled: state.disabled,
    reason: state.reason,
    markerPath: state.markerPath,
    hooksDir
  };
}
function disableDeveloperGitInterlock(repoRoot, reason) {
  const resolvedRepoRoot = path.resolve(repoRoot);
  installGitInterlock(resolvedRepoRoot);
  const hooksDir = managedHooksDir(resolvedRepoRoot);
  writeDeveloperDisabledMarker(hooksDir, reason);
  return inspectDeveloperGitInterlock(resolvedRepoRoot);
}
function enableDeveloperGitInterlock(repoRoot) {
  const resolvedRepoRoot = path.resolve(repoRoot);
  const hooksDir = managedHooksDir(resolvedRepoRoot);
  removeDeveloperDisabledMarkers(hooksDir);
  installGitInterlock(resolvedRepoRoot);
  return inspectDeveloperGitInterlock(resolvedRepoRoot);
}
function uninstallGitInterlock(repoRoot) {
  const resolvedRepoRoot = path.resolve(repoRoot);
  const hooksDir = managedHooksDir(resolvedRepoRoot);
  const items = [];
  const configuredHooksPath = inspectConfiguredHooksPath(resolvedRepoRoot);
  const workspaceDir = repoWorkspaceDir(resolvedRepoRoot);
  const provenance = readGitInterlockProvenance({ repoRoot: resolvedRepoRoot, workspaceDir });
  const isManaged = configuredHooksPath ? isSodaManagedHooksPath(configuredHooksPath, resolvedRepoRoot) : false;
  if (configuredHooksPath && isManaged) {
    const currentConfigMatchesObservedGeneration = Boolean(
      provenance && compareAndSwapGitInterlockProvenance({
        repoRoot: resolvedRepoRoot,
        workspaceDir,
        currentConfig: configuredHooksPath,
        replacement: provenance
      })
    );
    if (provenance && currentConfigMatchesObservedGeneration) {
      if (!writeLocalConfigValue(resolvedRepoRoot, "core.hooksPath", provenance.priorHooksPath)) {
        const restoreResult = runGitRaw(["config", "core.hooksPath", provenance.priorHooksPath], { cwd: resolvedRepoRoot });
        if (restoreResult.status !== 0) {
          throw new Error(`could not restore core.hooksPath to ${provenance.priorHooksPath} for ${resolvedRepoRoot}: ${restoreResult.stderr.trim() || restoreResult.stdout.toString("utf8").trim()}`);
        }
        noteLocalConfigWrite(resolvedRepoRoot, "core.hooksPath", provenance.priorHooksPath);
      }
      items.push({ kind: "core.hooksPath", path: configuredHooksPath, status: "removed", reason: `restored prior hooks path ${provenance.priorHooksPath}` });
    } else if (provenance) {
      items.push({ kind: "core.hooksPath", path: configuredHooksPath, status: "retained", reason: "core.hooksPath diverged from the managed hooks generation recorded during integration" });
    } else {
      if (!unsetLocalConfigValue(resolvedRepoRoot, "core.hooksPath")) {
        const result = runGitRaw(["config", "--unset-all", "core.hooksPath"], { cwd: resolvedRepoRoot });
        if (result.status !== 0 && result.status !== 5) {
          throw new Error(`could not remove core.hooksPath for ${resolvedRepoRoot}: ${result.stderr.trim() || result.stdout.toString("utf8").trim()}`);
        }
        noteLocalConfigUnset(resolvedRepoRoot, "core.hooksPath");
      }
      items.push({ kind: "core.hooksPath", path: configuredHooksPath, status: "removed", reason: "removed managed hooks path" });
    }
  } else if (configuredHooksPath) {
    items.push({
      kind: "core.hooksPath",
      path: configuredHooksPath,
      status: "retained",
      reason: provenance ? "core.hooksPath diverged from the managed hooks generation recorded during integration" : "user-owned hooks path"
    });
  } else {
    items.push({ kind: "core.hooksPath", path: null, status: "skipped", reason: "no configured hooks path" });
  }
  for (const hookName of REQUIRED_HOOKS) {
    const hookPath = path.join(hooksDir, hookName);
    if (!fs.existsSync(hookPath)) {
      items.push({ kind: "hook", path: hookPath, status: "skipped", reason: "missing" });
      continue;
    }
    try {
      const body = fs.readFileSync(hookPath, "utf8");
      if (body !== expectedHookBody(hookName)) {
        items.push({ kind: "hook", path: hookPath, status: "retained", reason: "not soda-managed" });
        continue;
      }
    } catch (err) {
      throw new Error(`could not inspect managed hook ${hookPath}: ${/* SAFETY: asserted as Error. */
      err.message}`);
    }
    try {
      fs.rmSync(hookPath, { force: true });
      items.push({ kind: "hook", path: hookPath, status: "removed" });
    } catch (err) {
      throw new Error(`could not remove managed hook ${hookPath}: ${/* SAFETY: asserted as Error. */
      err.message}`);
    }
  }
  return { repoRoot: resolvedRepoRoot, hooksDir, items };
}
function installGitInterlock(repoRoot, _options) {
  const resolvedRepoRoot = path.resolve(repoRoot);
  const hooksDir = managedHooksDir(resolvedRepoRoot);
  ensureDir(hooksDir);
  for (const hookName of REQUIRED_HOOKS) {
    writeManagedHook(hooksDir, hookName, expectedHookBody(hookName));
  }
  const developerDisabledState = inspectDeveloperDisabledState(hooksDir);
  if (!developerDisabledState.disabled) {
    removeDeveloperDisabledMarkers(hooksDir);
  }
  const configuredHooksPath = inspectConfiguredHooksPath(resolvedRepoRoot);
  const isManaged = configuredHooksPath ? isSodaManagedHooksPath(configuredHooksPath, resolvedRepoRoot) : false;
  const shouldAdoptPriorHooks = Boolean(configuredHooksPath && !isManaged);
  let effectiveHooksPath = configuredHooksPath;
  if (!configuredHooksPath || shouldAdoptPriorHooks) {
    const managedValue = gitConfigHooksPath(hooksDir);
    if (shouldAdoptPriorHooks) {
      const workspaceDir = repoWorkspaceDir(resolvedRepoRoot);
      const existing = readGitInterlockProvenance({ repoRoot: resolvedRepoRoot, workspaceDir });
      if (existing) {
        writePriorPathPointer(hooksDir, existing.resolvedHooksPath);
      } else {
        const capturedAt = (/* @__PURE__ */ new Date()).toISOString();
        const record = buildGitInterlockProvenanceRecord({
          repoRoot: resolvedRepoRoot,
          priorHooksPath: configuredHooksPath,
          scope: "install-adopt-prior-hooks",
          generation: 1,
          capturedAt,
          currentConfig: managedValue
        });
        recordGitInterlockProvenance({
          repoRoot: resolvedRepoRoot,
          workspaceDir,
          priorHooksPath: configuredHooksPath,
          scope: "install-adopt-prior-hooks",
          generation: 1,
          capturedAt,
          restorationToken: record.restorationToken,
          currentConfig: managedValue
        });
        writePriorPathPointer(hooksDir, record.resolvedHooksPath);
      }
    }
    if (!writeLocalConfigValue(resolvedRepoRoot, "core.hooksPath", managedValue)) {
      runGitRaw(["config", "core.hooksPath", managedValue], { cwd: resolvedRepoRoot });
      noteLocalConfigWrite(resolvedRepoRoot, "core.hooksPath", managedValue);
    }
    effectiveHooksPath = managedValue;
  }
  return inspectGitInterlock(resolvedRepoRoot, { configuredHooksPath: effectiveHooksPath });
}

export {
  inspectGitInterlock,
  inspectDeveloperGitInterlock,
  disableDeveloperGitInterlock,
  enableDeveloperGitInterlock,
  uninstallGitInterlock,
  installGitInterlock
};
