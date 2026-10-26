import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { materializePlainBare, writeOriginRemote } from "../git/plain-seed.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

const REPORTED_LONG_PATH =
  "src/classifiers/mce/upstream/src/mipclassifier/mce-clone/src/ClassificationKernel/Engines/Mce/Source/substrate/sources/dev/Classification/src/Boost/libs/regex/doc/html/boost_regex/ref/non_std_strings/mfc_strings/mfc_regex_create.html";
const SHORTEST_REPORTED_FAILURE_LENGTH = 280;

function appendFastImportData(parts: string[], content: string): void {
  parts.push(`data ${Buffer.byteLength(content, "utf8")}\n`, content, "\n");
}

function advanceBareMainWithLongPath(repo: RealSdRepo, remoteDir: string, parent: string): string {
  const parts = [
    "commit refs/heads/main\n",
    "author Contract Card <contract@example.com> 0 +0000\n",
    "committer Contract Card <contract@example.com> 0 +0000\n",
  ];
  appendFastImportData(parts, "add reported long path\n");
  parts.push(`from ${parent}\n`, `M 100644 inline ${REPORTED_LONG_PATH}\n`);
  appendFastImportData(parts, "long-path-ok\n");
  parts.push("done\n");

  const imported = repo.gitIn(remoteDir, ["fast-import"], {
    input: Buffer.from(parts.join(""), "utf8"),
  });
  assert.equal(imported.status, 0, `setup: git fast-import failed: ${imported.stderr || imported.stdout}`);
  return repo.headShaIn(remoteDir);
}

function plantDefaultStreamBoundToOrigin(repo: RealSdRepo, tipSha: string): void {
  nodeFs.writeFileSync(
    path.join(repo.cwd, ".sd", "streams.json"),
    `${JSON.stringify(
      {
        schemaVersion: 4,
        streams: {
          default: {
            name: "default",
            createdAt: "1970-01-01T00:00:00.000Z",
            remote: "origin",
            remoteBranch: "main",
            lastPushedTip: tipSha,
          },
        },
        current: { main: "default" },
        defaultBranch: "main",
      },
      null,
      2,
    )}\n`,
  );
}

describe("reconcile fast-forward supports Windows long paths", () => {
  it(
    "sd pull materializes the reported MCE path when core.longpaths is disabled",
    async () => {
      const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-long-path-ff-")));
      const remoteDir = path.join(scratchRoot, "remote.git");
      const repo = new RealSdRepo({ seed: "plain" });

      try {
        const parent = repo.headSha();
        materializePlainBare(remoteDir);
        const advance = advanceBareMainWithLongPath(repo, remoteDir, parent);
        assert.notEqual(advance, parent, "setup: the bare remote must advance beyond the local tip");

        writeOriginRemote(repo.cwd, remoteDir);
        nodeFs.appendFileSync(path.join(repo.cwd, ".git", "config"), "[core]\n\tlongpaths = false\n");
        await repo.adopt();
        plantDefaultStreamBoundToOrigin(repo, parent);

        const absoluteReportedPath = path.join(repo.cwd, REPORTED_LONG_PATH);
        assert.ok(
          absoluteReportedPath.length >= SHORTEST_REPORTED_FAILURE_LENGTH,
          `setup: fixture path length ${absoluteReportedPath.length} is below the shortest reported failure length ${SHORTEST_REPORTED_FAILURE_LENGTH}`,
        );

        const pull = await repo.runSd(["pull"]);
        assert.equal(
          pull.status,
          0,
          `sd pull must materialize the reported long path:\nstderr:\n${pull.stderr}\nstdout:\n${pull.stdout}`,
        );
        assert.equal(repo.headSha(), advance, "HEAD must advance to the remote tip");
        assert.equal(nodeFs.readFileSync(absoluteReportedPath, "utf8"), "long-path-ok\n");
      } finally {
        repo.destroy();
        nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
      }
    },
  );
});
