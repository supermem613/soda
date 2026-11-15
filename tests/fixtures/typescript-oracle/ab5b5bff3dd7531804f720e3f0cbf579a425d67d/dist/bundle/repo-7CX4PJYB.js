import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  Option,
  createRouteOption,
  createRouteProgram,
  lazyAction,
  parseRouteProgram
} from "./chunk-YROMYJWU.js";
import "./chunk-WRK4INEN.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-HXGHUAAV.js";

// src/cli-routes/repo.ts
function createNoHooksOption() {
  const option = new Option("-k", "skip lifecycle hooks for this command");
  option.negate = false;
  option.defaultValue = false;
  option.attributeName = () => "noHooks";
  Object.defineProperty(option, "isBoolean", { value: () => true });
  return option;
}
function buildRouteProgram(globals) {
  const program = createRouteProgram();
  program.command("init [path]").description("Initialize a git repository in the target directory").action(lazyAction(async () => {
    const { registerInit } = await import("./init-WZA7RM32.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerInit(globals)
    );
  }));
  program.command("uninit").description("Remove soda-managed git interlock state and the repo workspace").action(lazyAction(async () => {
    const { registerUninit } = await import("./uninit-VDAOKFAY.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerUninit(globals)
    );
  }));
  program.command("connect <remote> [path]").description("Connect an existing repository to a local or bare remote").action(lazyAction(async () => {
    const { registerConnect } = await import("./connect-2P55D6UW.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerConnect(globals)
    );
  }));
  program.command("clone <remote> [path]").description("Clone a local or bare remote into a new working repository").action(lazyAction(async () => {
    const { registerClone } = await import("./clone-Y2TETHNR.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerClone(globals)
    );
  }));
  program.command("pull [branch]").description("Reconcile inbound: the current branch, or adopt/integrate a remote branch into the current stream").option("-r <remote>", "remote to reconcile against (default: 'origin')").option("-n", "preview without applying").option("-f", "force overwrite of local changes").addOption(createRouteOption("-e", "fetch remote-tracking refs only; leave HEAD and the working tree unchanged", "fetchOnly")).addOption(createNoHooksOption()).action(lazyAction(async () => {
    const { registerPull } = await import("./pull-7SBFHOFH.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerPull(globals)
    );
  }));
  program.command("push [branch]").description("Publish the current branch, or publish/bind the current stream to a remote branch").option("-r <remote>", "remote to publish to (default: 'origin')").option("-n", "preview without pushing").addOption(createRouteOption("-t <branch>", "explicit integration target branch for a named stream", "target")).action(lazyAction(async () => {
    const { registerPush } = await import("./push-YBXMZ4D5.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerPush(globals)
    );
  }));
  program.command("clean").description("Remove untracked files from the working tree (recovery snapshot written first)").option("-n", "preview the files that would be removed; delete nothing").option("-x", "also remove ignored files").action(lazyAction(async () => {
    const { registerClean } = await import("./clean-XN5DEIDM.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerClean(globals)
    );
  }));
  program.command("sync").description("Reconcile inbound and publish the current branch (pull + push)").option("-r <remote>", "remote to reconcile against (default: 'origin')").option("-f", "force overwrite of local changes").option("-n", "preview without applying").addOption(createNoHooksOption()).allowExcessArguments(true).action(lazyAction(async () => {
    const { registerSync } = await import("./sync-4UB6PK3S.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      ((cmdOpts, command) => registerSync(globals)(
        command.args,
        /* SAFETY: asserted as { f?: boolean; n?: boolean; r?: string; noHooks?: boolean }. */
        cmdOpts
      ))
    );
  }));
  program.command("rewind <path@rev>").description("Rewind a single file to a past revision (HEAD unmoved)").option("-n", "preview without rewinding").option("-f", "rewind even when the file is opened").action(lazyAction(async () => {
    const { registerRewind } = await import("./rewind-NUNMW7JS.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerRewind(globals)
    );
  }));
  const mergeCmd = program.command("merge [stream]").description("Merge a local stream into the current stream, or abort / continue an in-flight merge").option("-f", "force the merge even with opened files").action(lazyAction(async () => {
    const { registerMerge } = await import("./merge-6K2O64UM.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerMerge(globals)
    );
  }));
  mergeCmd.command("abort").description("Abort an in-flight merge and restore the pre-merge state").action(lazyAction(async () => {
    const { registerMerge } = await import("./merge-6K2O64UM.js");
    const command = registerMerge(globals);
    return () => command(void 0, { abort: true });
  }));
  mergeCmd.command("continue").description("Finalize an in-flight merge once its conflicts are resolved").action(lazyAction(async () => {
    const { registerMerge } = await import("./merge-6K2O64UM.js");
    const command = registerMerge(globals);
    return () => command(void 0, { continue: true });
  }));
  const streamCmd = program.command("stream").description("List streams, or manage them with create/switch/delete/bind/unbind/compact").action(lazyAction(async () => {
    const { registerStream } = await import("./stream-T4L3AYAL.js");
    const command = registerStream(globals);
    return (
      /* SAFETY: asserted as CommandAction. */
      (() => command("list"))
    );
  }));
  streamCmd.command("create <name>").description("Create a named stream and switch onto it (fails if the stream already exists)").addOption(createNoHooksOption()).action(lazyAction(async () => {
    const { registerStream } = await import("./stream-T4L3AYAL.js");
    const command = registerStream(globals);
    return (
      /* SAFETY: asserted as CommandAction. */
      ((name, opts = {}) => command("create", name, opts))
    );
  }));
  streamCmd.command("switch <name>").description("Switch onto an existing named stream (fails if the stream is absent)").addOption(createNoHooksOption()).action(lazyAction(async () => {
    const { registerStream } = await import("./stream-T4L3AYAL.js");
    const command = registerStream(globals);
    return (
      /* SAFETY: asserted as CommandAction. */
      ((name, opts = {}) => command("switch", name, opts))
    );
  }));
  streamCmd.command("delete <name>").description("Delete the named stream, switching to default first when needed").addOption(createNoHooksOption()).action(lazyAction(async () => {
    const { registerStream } = await import("./stream-T4L3AYAL.js");
    const command = registerStream(globals);
    return (
      /* SAFETY: asserted as CommandAction. */
      ((name, opts = {}) => command("delete", name, opts))
    );
  }));
  streamCmd.command("bind <target>").description("Persist the current stream remote bind without writing Git upstream").action(lazyAction(async () => {
    const { registerStream } = await import("./stream-T4L3AYAL.js");
    const command = registerStream(globals);
    return (
      /* SAFETY: asserted as CommandAction. */
      ((target) => command("bind", target))
    );
  }));
  streamCmd.command("unbind").description("Restore and reattach the default stream to the recorded repository default").action(lazyAction(async () => {
    const { registerStream } = await import("./stream-T4L3AYAL.js");
    const command = registerStream(globals);
    return (
      /* SAFETY: asserted as CommandAction. */
      (() => command("unbind"))
    );
  }));
  streamCmd.command("compact").description("Collapse unpushed commits on the current stream onto a verified base tip while keeping the tip tree").option("-n", "preview without rewriting").addOption(createRouteOption("-d <text>", "required reason recorded in the replacement commit (omit only with -n)", "reason")).addOption(createRouteOption("-b <rev>", "tip to collapse onto (default: upstream / lastPushedTip)", "base")).addOption(createRouteOption("-t <bytes>", "oversized blob scan threshold in bytes", "threshold")).action(lazyAction(async () => {
    const { registerStream } = await import("./stream-T4L3AYAL.js");
    const command = registerStream(globals);
    return (
      /* SAFETY: asserted as CommandAction. */
      ((opts = {}) => command("compact", opts))
    );
  }));
  return program;
}
async function runCliRoute(globals, remaining) {
  const program = buildRouteProgram(globals);
  await parseRouteProgram(program, remaining, globals);
}
export {
  buildRouteProgram,
  runCliRoute
};
