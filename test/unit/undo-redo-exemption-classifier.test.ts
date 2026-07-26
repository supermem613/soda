import assert from 'node:assert/strict';
import { describe, it } from 'node:test';

import { commandSpecs } from '../../src/registry.js';
import {
  EXEMPTION_WORKFLOWS,
  EXEMPTION_WORKFLOW_COMMANDS,
  exemptionWorkflowAllowsCommand,
  isExemptionWorkflow,
} from '../../src/journal/undoRedoExemptionWorkflows.js';

describe('undo/redo exemption workflow authority', () => {
  it('authorizes only the commands on a workflow allowlist', () => {
    assert.equal(exemptionWorkflowAllowsCommand('network', 'pull'), true);
    assert.equal(exemptionWorkflowAllowsCommand('network', 'push'), true);
    assert.equal(exemptionWorkflowAllowsCommand('artifact', 'pack'), true);
    assert.equal(exemptionWorkflowAllowsCommand('merge-conflict', 'resolve'), true);
  });

  it('refuses a local mutation that merely mentions a workflow keyword', () => {
    // Reason wording no longer grants exemption authority: a local command that
    // is not on a workflow's allowlist stays uncovered even if its prose names
    // that workflow. `revert` and `rewind` must round-trip, not self-exempt.
    assert.equal(exemptionWorkflowAllowsCommand('network', 'revert'), false);
    assert.equal(exemptionWorkflowAllowsCommand('merge-conflict', 'revert'), false);
    assert.equal(exemptionWorkflowAllowsCommand('reference-tag', 'rewind'), false);
    assert.equal(exemptionWorkflowAllowsCommand('artifact', 'chunk'), false);
  });

  it('recognizes only closed-set workflow names', () => {
    for (const workflow of EXEMPTION_WORKFLOWS) {
      assert.equal(isExemptionWorkflow(workflow), true);
    }
    assert.equal(isExemptionWorkflow('outside-coverage'), false);
    assert.equal(isExemptionWorkflow(''), false);
  });

  it('keeps workflow command sets disjoint so a command maps to one workflow', () => {
    const owner = new Map<string, string>();
    for (const workflow of EXEMPTION_WORKFLOWS) {
      for (const command of EXEMPTION_WORKFLOW_COMMANDS[workflow]) {
        const previous = owner.get(command);
        assert.equal(previous, undefined, `Command '${command}' is authorized by both '${previous}' and '${workflow}'`);
        owner.set(command, workflow);
      }
    }
  });

  it('authorizes only real registry commands', () => {
    const registryCommands = new Set(
      commandSpecs.filter((command) => command.path.length === 1).map((command) => command.path[0]),
    );
    const unknown: string[] = [];
    for (const workflow of EXEMPTION_WORKFLOWS) {
      for (const command of EXEMPTION_WORKFLOW_COMMANDS[workflow]) {
        if (!registryCommands.has(command)) {
          unknown.push(`${workflow}: '${command}'`);
        }
      }
    }
    assert.deepEqual(unknown, [], `Workflow allowlist references commands absent from the registry:\n${unknown.join('\n')}`);
  });
});
