export function smapsTotals(text) {
  let pssKb = 0, anonPrivateKb = 0, dirtyKb = 0, swapPssKb = 0;
  let hasPss = false, hasSwapPss = false, anonymousPrivate = false;
  const records = /^(?:[\da-f]+-[\da-f]+[ \t]+[r-][w-][x-]([ps])[ \t]+\S+[ \t]+\S+[ \t]+\d+[ \t]*(\S[^\n]*)?$|(Pss|Private_Clean|Private_Dirty|SwapPss):[ \t]+(\d+)[ \t]+kB)/gm;
  for (const [, permission, name, field, raw] of text.matchAll(records)) {
    if (permission) {
      anonymousPrivate = permission === 'p' && (!name || /^(?:\[heap\]|\[stack(?::[^\]]+)?\]|\[anon:[^\]]*\])$/.test(name));
      continue;
    }
    const kb = Number(raw);
    switch (field) {
      case 'Pss': pssKb += kb; hasPss = true; break;
      case 'Private_Clean': if (anonymousPrivate) anonPrivateKb += kb; break;
      case 'Private_Dirty':
        dirtyKb += kb;
        if (anonymousPrivate) anonPrivateKb += kb;
        break;
      case 'SwapPss': swapPssKb += kb; hasSwapPss = true; break;
    }
  }
  return hasPss ? {pssKb, anonPrivateKb, dirtyKb, swapPssKb: hasSwapPss ? swapPssKb : null} : null;
}

export const contentObservation = `(() => {
  const body = document.body;
  let sample = '';
  let node = body;
  while (node && sample.length < 2400) {
    const omitted = node.nodeType === 1 && (
      /^(?:script|style|template|noscript|svg)$/.test(node.localName) || node.hidden ||
      node.getAttribute('aria-hidden') === 'true' || node.style?.display === 'none' ||
      node.style?.visibility === 'hidden');
    if (node.nodeType === 3) sample += ' ' + (node.nodeValue ?? '').slice(0, 2399 - sample.length);
    if (!omitted && node.firstChild) { node = node.firstChild; continue; }
    while (node !== body && !node.nextSibling) node = node.parentNode;
    if (node === body) break;
    node = node.nextSibling;
  }
  return {url: location.href, title: document.title, textLength: (body?.innerText ?? body?.textContent ?? '').trim().length,
    elements: document.querySelectorAll('*').length, status: globalThis.performance?.getEntriesByType?.('navigation')?.[0]?.responseStatus || null,
    sample: sample.trim()};
})()`;

function normalizedUrl(url) {
  const value = new URL(url);
  value.hash = '';
  return value.href;
}

function basicContent(proof) {
  if (!proof) return 'no DOM observation';
  if (proof.status && (proof.status < 200 || proof.status >= 400)) return `HTTP ${proof.status}`;
  if (!/^https?:\/\//.test(proof.url)) return `unexpected document URL: ${proof.url}`;
  if (proof.elements < 4 || !proof.textLength || !proof.sample.trim()) return 'no readable body';
  return null;
}

function words(string) {
  return new Set(string.normalize('NFKC').toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? []);
}

export function contentCheck(proof, reference, isReference = false) {
  const error = basicContent(proof);
  if (error) return {state: 'failed', reason: error};
  if (isReference) return {state: 'verified'};
  if (basicContent(reference)) return {state: 'unverified', reason: 'no readable Chrome reference'};
  if (normalizedUrl(proof.url) !== normalizedUrl(reference.url)) return {state: 'mismatch', reason: 'final URL differs from Chrome'};
  const candidate = words(proof.sample), baseline = words(reference.sample);
  let common = 0;
  for (const word of candidate) if (baseline.has(word)) common++;
  const largest = Math.max(candidate.size, baseline.size);
  const similarity = largest ? common / largest : Number(proof.sample === reference.sample);
  const elementRatio = proof.elements / reference.elements;
  const textRatio = proof.textLength / reference.textLength;
  if (similarity < 2 / 3 || elementRatio < 0.5 || elementRatio > 2 || textRatio < 0.5) {
    return {state: 'mismatch', reason: 'body text or element count differs from Chrome', similarity, elementRatio, textRatio};
  }
  return {state: 'verified', similarity, elementRatio, textRatio};
}

export function summarizeChecks(checks) {
  const state = ['failed', 'mismatch', 'unverified'].find(state => checks.some(check => check.state === state)) ?? 'verified';
  const problem = checks.find(check => check.state === state && check.reason);
  return {state, verified: checks.filter(check => check.state === 'verified').length, checked: checks.length, reason: problem?.reason};
}

export function ratio(baseline, observed) {
  return Number.isFinite(baseline) && baseline > 0 && Number.isFinite(observed) && observed > 0 ? baseline / observed : null;
}
