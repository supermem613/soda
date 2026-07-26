import assert from 'node:assert/strict';
import { it } from 'node:test';

import { classifyExemptionReason } from '../../src/journal/undoRedoExemptionWorkflows.js';

it('rejects bogus local-mutation exemption reasons and accepts documented-workflow reasons', () => {
  assert.equal(
    classifyExemptionReason(
      'Revert creates a new pending changelist from a submitted change and is not part of the current undo/redo cycle.'
    ),
    null,
  );
  assert.ok(
    classifyExemptionReason(
      'Pull performs network reconciliation and is not part of the current undo/redo cycle.'
    ),
  );
});
