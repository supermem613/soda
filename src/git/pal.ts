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

import {
  readTree,
  updateIndexCacheinfo,
  updateIndexForceRemove,
  updateIndexForceRemovePathspec,
  writeTree,
  commitTree,
  updateRef,
  updateRefNoDeref,
  deleteRef,
  checkout,
  checkoutDetach,
  checkoutPath,
  resetHard,
  mergeFfOnly,
  rebaseOnto,
  rebaseAbort,
  worktreeAddDetach,
  worktreeRemoveForce,
  worktreeMove,
  worktreePrune,
  branchCreate,
  branchDelete,
  tagDelete,
  statusPorcelain,
  lsTreeNameOnly,
  lsTreeRecursiveZ,
  lsTreePath,
  show,
  logFormat,
  revListParents,
  diffNameStatusZ,
  diffNoIndex,
  diffUnmergedNames,
  diffCachedQuiet,
  catFileType,
  configShowOrigin,
  statusPorcelainV1Z,
  showBlobBuf,
} from './ops.js';

import { selfUpdate, selfBuild, launchBrowserWindow } from '../platform/proc.js';

export const pal = {
  objects: {
    hashObjectStdin,
    hashObjectForPath,
    hashObjectNoWrite,
    hashObjectForPathNoWrite,
    catBlob,
    showBlob: showBlobBuf,
  },
  refs: {
    updateRefCas,
    fastForwardCheckout,
    updateRef,
    updateRefNoDeref,
    deleteRef,
    branchCreate,
    branchDelete,
    tagDelete,
  },
  index: {
    readTree,
    updateIndexCacheinfo,
    updateIndexForceRemove,
    updateIndexForceRemovePathspec,
    writeTree,
    statusPorcelain,
    statusFull: statusPorcelainV1Z,
  },
  commit: {
    commitTree,
    lsTreeNameOnly,
    lsTreeRecursiveZ,
    lsTreePath,
    show,
    logFormat,
    revListParents,
    catFileType,
  },
  worktree: {
    checkout,
    checkoutDetach,
    checkoutPath,
    resetHard,
    addDetach: worktreeAddDetach,
    removeForce: worktreeRemoveForce,
    move: worktreeMove,
    prune: worktreePrune,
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
    mergeFfOnly,
    rebaseOnto,
    rebaseAbort,
  },
  diff: {
    renderClDiffTargets,
    nameStatusZ: diffNameStatusZ,
    noIndex: diffNoIndex,
    unmergedNames: diffUnmergedNames,
    cachedQuiet: diffCachedQuiet,
    configShowOrigin,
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
