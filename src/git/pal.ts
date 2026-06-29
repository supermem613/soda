import {
  hashObjectStdin,
  hashObjectForPath,
  hashObjectNoWrite,
  hashObjectForPathNoWrite,
  catBlob,
  revParse,
  resolveCommit,
  lookupBlobAt,
  lookupBlobsAtBatch,
  revListCount,
  countCommits,
  isAncestor,
  firstCommit,
  originUrl,
} from './plumbing.js';

import { mergeCommits, tripleHash } from '../merge/mergeCommits.js';
import { threeWayMergeBlob, markerSizeForBlobs } from '../merge/threeWayMerge.js';
import { mergeTips } from '../merge/mergeTips.js';
import { renderClDiffTargets } from '../output/clDiff.js';
import { fetchUpstream, pushFf, pushForceWithLease } from './divergence.js';

import { updateRefCas, fastForwardCheckout } from './refs.js';

import { resolveRev, splitPathRev } from './revspec.js';

import { selfUpdate, selfBuild, launchBrowserWindow } from '../platform/proc.js';

export const pal = {
  objects: {
    hashObjectStdin,
    hashObjectForPath,
    hashObjectNoWrite,
    hashObjectForPathNoWrite,
    catBlob,
  },
  refs: {
    updateRefCas,
    fastForwardCheckout,
  },
  history: {
    revParse,
    resolveCommit,
    revListCount,
    countCommits,
    isAncestor,
    firstCommit,
    lookupBlobAt,
    lookupBlobsAtBatch,
    resolveRev,
    splitPathRev,
  },
  merge: {
    mergeCommits,
    threeWayMergeBlob,
    markerSizeForBlobs,
    mergeTips,
    tripleHash,
  },
  diff: {
    renderClDiffTargets,
  },
  remote: {
    originUrl,
    fetchUpstream,
    pushFf,
    pushForceWithLease,
  },
  system: {
    selfUpdate,
    selfBuild,
    launchBrowserWindow,
  },
};

export type Pal = typeof pal;
