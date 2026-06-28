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
  remote: {
    originUrl,
  },
  system: {
    selfUpdate,
    selfBuild,
    launchBrowserWindow,
  },
};

export type Pal = typeof pal;
