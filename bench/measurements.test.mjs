import assert from 'node:assert/strict';
import test from 'node:test';
import {contentCheck, ratio, smapsTotals, summarizeChecks} from './measurements.mjs';

test('anonymous private memory excludes clean file mappings while dirty and swap remain separate', () => {
  const smaps = `00400000-00408000 r-xp 00000000 08:02 50 /opt/browser binary
Pss:                   28 kB
Pss_Dirty:              6 kB
Private_Clean:         20 kB
Private_Dirty:          4 kB
Swap:                   8 kB
SwapPss:                2 kB
00600000-00608000 rw-p 00000000 00:00 0 [heap]
Pss:                   30 kB
Private_Clean:          4 kB
Private_Dirty:         24 kB
SwapPss:                4 kB
00700000-00708000 rw-p 00000000 00:00 0 
Pss:                    8 kB
Private_Dirty:          8 kB
SwapPss:                0 kB
00800000-00802000 rw-s 00000000 00:01 58 [anon_shmem:cross-process]
Pss:                    4 kB
Private_Dirty:          4 kB
SwapPss:                0 kB`;
  assert.deepEqual(smapsTotals(smaps), {pssKb: 70, anonPrivateKb: 36, dirtyKb: 40, swapPssKb: 6});
  assert.equal(smapsTotals('00400000-00408000 rw-p 00000000 00:00 0\nPss: 4 kB').swapPssKb, null);
  assert.equal(smapsTotals(''), null);
});

const article = {url: 'https://example.test/article', status: 200, elements: 48, textLength: 180,
  sample: 'Saturday workshop calendar lists three practical Javascript sessions and lunch'};

test('a plausible error document is not a verified low-memory result', () => {
  assert.equal(contentCheck({...article, status: 404}, article).state, 'failed');
  assert.equal(contentCheck({...article, sample: 'Please sign in to continue or contact the service provider'}, article).state, 'mismatch');
  assert.equal(contentCheck({...article, url: 'https://example.test/challenge'}, article).state, 'mismatch');
  assert.equal(contentCheck({...article, textLength: 24}, article).state, 'mismatch');
  assert.equal(contentCheck({...article, elements: 11}, article).state, 'mismatch');
  assert.equal(contentCheck({...article, url: article.url + '#schedule'}, article).state, 'verified');
  assert.equal(contentCheck(article, undefined).state, 'unverified');
});

test('every observed tab must match before the measurement can be compared', () => {
  const result = summarizeChecks([contentCheck(article, article), contentCheck({...article, sample: ''}, article)]);
  assert.deepEqual(result, {state: 'failed', verified: 1, checked: 2, reason: 'no readable body'});
  assert.equal(ratio(2, 0), null);
  assert.equal(ratio(10, 2), 5);
});
