import assert from "node:assert/strict";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import test from "node:test";
import { runNodeSync } from "../support/childProcess.js";

const sourceFile = "test/unit/contract-obligation-verifier.test.ts";
const sourceTest = "obligation verifier accepts valid manifests and rejects incomplete ones";
const currentDirectory = process.cwd();
const repositoryRoot =
  basename(currentDirectory) === "compiled" && basename(dirname(currentDirectory)) === "test-results"
    ? resolve(currentDirectory, "..", "..")
    : currentDirectory;
const tsxImport = pathToFileURL(
  resolve(repositoryRoot, "node_modules/tsx/dist/loader.mjs"),
).href;

function manifestFor(contractSourceFile: string, contractSourceTest: string) {
  return {
    schemaVersion: 1,
    contracts: [
      {
        id: "contract.alpha",
        source: {
          file: contractSourceFile,
          test: contractSourceTest,
        },
        steps: [
          {
            id: "contract.alpha.setup",
            category: "setup",
            source: {
              file: contractSourceFile,
              line: 10,
              evidence: "create the alpha fixture",
            },
            fixtureId: "fixture.alpha",
            parameters: [
              {
                name: "workspace",
                role: "incidental",
                value: "temporary workspace",
              },
            ],
            facets: ["fixture"],
            dependsOn: [],
            obligations: ["the alpha fixture can be created"],
          },
          {
            id: "contract.alpha.product",
            category: "product",
            source: {
              file: contractSourceFile,
              line: 20,
              evidence: "execute the alpha operation",
            },
            fixtureId: "fixture.alpha",
            parameters: [
              {
                name: "record",
                role: "generated",
                value: "generated alpha record",
              },
            ],
            facets: ["product"],
            dependsOn: ["contract.alpha.setup"],
            obligations: ["the alpha operation produces a record"],
          },
          {
            id: "contract.alpha.asserted",
            category: "asserted",
            source: {
              file: contractSourceFile,
              line: 30,
              evidence: "assert the alpha result",
            },
            fixtureId: "fixture.alpha",
            parameters: [
              {
                name: "expected",
                role: "semantic",
                value: "the alpha record is retained",
              },
            ],
            facets: ["result"],
            dependsOn: ["contract.alpha.product"],
            obligations: ["the alpha result satisfies the contract"],
          },
          {
            id: "contract.alpha.observation",
            category: "observation",
            source: {
              file: contractSourceFile,
              line: 40,
              evidence: "observe the alpha result",
            },
            fixtureId: "fixture.alpha",
            parameters: [
              {
                name: "facet",
                role: "facet",
                value: "retention",
              },
            ],
            facets: ["retention"],
            dependsOn: ["contract.alpha.asserted"],
            obligations: ["the retained alpha result is observable"],
          },
        ],
      },
    ],
  };
}

const validManifest = manifestFor(sourceFile, sourceTest);

function runManifestVerifier(manifestPath: string) {
  return runNodeSync(
    ["--import", "tsx", "scripts/verify-contract-obligations.ts", "--manifest", manifestPath],
    process.cwd(),
  );
}

function runAllVerifier(verifierPath: string, cwd: string) {
  return runNodeSync(
    ["--import", tsxImport, verifierPath, "--all", "--require-contract-files"],
    cwd,
  );
}

function outputOf(result: ReturnType<typeof runManifestVerifier>): string {
  return `${result.stdout ?? ""}${result.stderr ?? ""}`;
}

function withManifest<T>(
  root: string,
  name: string,
  manifest: unknown,
  callback: (manifestPath: string) => T,
): T {
  const manifestPath = join(root, name);
  writeFileSync(manifestPath, JSON.stringify(manifest, null, 2), "utf8");
  try {
    return callback(manifestPath);
  } finally {
    rmSync(manifestPath, { force: true });
  }
}

test("obligation verifier accepts valid manifests and rejects incomplete ones", () => {
  const verifierPath = resolve(
    process.cwd(),
    "scripts/verify-contract-obligations.ts",
  );
  assert.equal(
    existsSync(verifierPath),
    true,
    "contract obligation verifier should exist",
  );

  const temporaryRoot = mkdtempSync(join(tmpdir(), "contract-obligations-"));
  try {
    withManifest(temporaryRoot, "valid.json", validManifest, (manifestPath) => {
      const result = runManifestVerifier(manifestPath);
      const output = outputOf(result);
      assert.equal(result.error, undefined, output);
      assert.equal(result.status, 0, `valid manifest should pass:\n${output}`);
    });

    withManifest(
      temporaryRoot,
      "invalid-category.json",
      {
        ...validManifest,
        contracts: [
          {
            ...validManifest.contracts[0],
            steps: [
              {
                ...validManifest.contracts[0].steps[1],
                category: "invalid",
              },
            ],
          },
        ],
      },
      (manifestPath) => {
        const result = runManifestVerifier(manifestPath);
        const output = outputOf(result);
        assert.equal(result.error, undefined, output);
        assert.notEqual(result.status, 0, output);
        assert.ok(output.includes("invalid step category: invalid"), output);
      },
    );

    withManifest(
      temporaryRoot,
      "invalid-parameter-role.json",
      {
        ...validManifest,
        contracts: [
          {
            ...validManifest.contracts[0],
            steps: [
              {
                ...validManifest.contracts[0].steps[0],
                parameters: [
                  {
                    ...validManifest.contracts[0].steps[0].parameters[0],
                    role: "invalid",
                  },
                ],
              },
            ],
          },
        ],
      },
      (manifestPath) => {
        const result = runManifestVerifier(manifestPath);
        const output = outputOf(result);
        assert.equal(result.error, undefined, output);
        assert.notEqual(result.status, 0, output);
        assert.ok(output.includes("invalid parameter role: invalid"), output);
      },
    );

    withManifest(
      temporaryRoot,
      "duplicate-id.json",
      {
        ...validManifest,
        contracts: [
          {
            ...validManifest.contracts[0],
            steps: [
              ...validManifest.contracts[0].steps,
              {
                ...validManifest.contracts[0].steps[3],
                id: "contract.alpha.product",
              },
            ],
          },
        ],
      },
      (manifestPath) => {
        const result = runManifestVerifier(manifestPath);
        const output = outputOf(result);
        assert.equal(result.error, undefined, output);
        assert.notEqual(result.status, 0, output);
        assert.ok(
          output.includes("duplicate step id: contract.alpha.product"),
          output,
        );
      },
    );

    withManifest(
      temporaryRoot,
      "missing-source-evidence.json",
      {
        ...validManifest,
        contracts: [
          {
            ...validManifest.contracts[0],
            steps: [
              {
                ...validManifest.contracts[0].steps[1],
                source: {
                  ...validManifest.contracts[0].steps[1].source,
                  evidence: "",
                },
              },
            ],
          },
        ],
      },
      (manifestPath) => {
        const result = runManifestVerifier(manifestPath);
        const output = outputOf(result);
        assert.equal(result.error, undefined, output);
        assert.notEqual(result.status, 0, output);
        assert.ok(
          output.includes("step contract.alpha.product requires source evidence"),
          output,
        );
      },
    );

    withManifest(
      temporaryRoot,
      "unresolved-dependency.json",
      {
        ...validManifest,
        contracts: [
          {
            ...validManifest.contracts[0],
            steps: [
              {
                ...validManifest.contracts[0].steps[3],
                dependsOn: ["contract.alpha.missing"],
              },
            ],
          },
        ],
      },
      (manifestPath) => {
        const result = runManifestVerifier(manifestPath);
        const output = outputOf(result);
        assert.equal(result.error, undefined, output);
        assert.notEqual(result.status, 0, output);
        assert.ok(
          output.includes(
            "step contract.alpha.observation depends on missing step contract.alpha.missing",
          ),
          output,
        );
      },
    );

    withManifest(
      temporaryRoot,
      "observation-without-obligations.json",
      {
        ...validManifest,
        contracts: [
          {
            ...validManifest.contracts[0],
            steps: [
              {
                ...validManifest.contracts[0].steps[3],
                obligations: [],
              },
            ],
          },
        ],
      },
      (manifestPath) => {
        const result = runManifestVerifier(manifestPath);
        const output = outputOf(result);
        assert.equal(result.error, undefined, output);
        assert.notEqual(result.status, 0, output);
        assert.ok(
          output.includes(
            "observation step contract.alpha.observation requires obligations",
          ),
          output,
        );
      },
    );

    withManifest(
      temporaryRoot,
      "observation-without-facets.json",
      {
        ...validManifest,
        contracts: [
          {
            ...validManifest.contracts[0],
            steps: [
              {
                ...validManifest.contracts[0].steps[3],
                facets: [],
              },
            ],
          },
        ],
      },
      (manifestPath) => {
        const result = runManifestVerifier(manifestPath);
        const output = outputOf(result);
        assert.equal(result.error, undefined, output);
        assert.notEqual(result.status, 0, output);
        assert.ok(
          output.includes(
            "observation step contract.alpha.observation requires facets",
          ),
          output,
        );
      },
    );
  } finally {
    rmSync(temporaryRoot, { recursive: true, force: true });
  }

  const allRoot = mkdtempSync(
    join(tmpdir(), "contract-obligations-all-"),
  );
  try {
    const contractsDirectory = join(allRoot, "test", "contracts");
    mkdirSync(contractsDirectory, { recursive: true });
    writeFileSync(
      join(contractsDirectory, "alpha.test.ts"),
      "export {};",
      "utf8",
    );

    withManifest(
      contractsDirectory,
      "alpha.manifest.json",
      manifestFor("test/contracts/alpha.test.ts", "alpha contract behavior"),
      () => {
        const result = runAllVerifier(verifierPath, allRoot);
        const output = outputOf(result);
        assert.equal(result.error, undefined, output);
        assert.equal(
          result.status,
          0,
          `all valid manifests should pass:\n${output}`,
        );
      },
    );

    writeFileSync(
      join(contractsDirectory, "uncovered.test.ts"),
      "export {};",
      "utf8",
    );
    withManifest(
      contractsDirectory,
      "alpha-missing-coverage.manifest.json",
      manifestFor("test/contracts/alpha.test.ts", "alpha contract behavior"),
      () => {
        const result = runAllVerifier(verifierPath, allRoot);
        const output = outputOf(result);
        assert.equal(result.error, undefined, output);
        assert.notEqual(result.status, 0, output);
        assert.ok(
          output.includes(
            "missing contract-file coverage: test/contracts/uncovered.test.ts",
          ),
          output,
        );
      },
    );
  } finally {
    rmSync(allRoot, { recursive: true, force: true });
  }
});
