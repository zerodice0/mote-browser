import {execFile} from 'node:child_process';
import {createRequire} from 'node:module';
import path from 'node:path';
import {promisify} from 'node:util';

const exec = promisify(execFile);
const output = async result => (await result).stdout;

export function toolsFor(repo, tokens) {
  const prefix = path.resolve(process.env.MOTE_BENCH_TOOLS ?? repo);
  const require = createRequire(path.join(prefix, 'package.json'));
  let chromium, versions;
  try {
    ({chromium} = require('playwright-core'));
    versions = {playwright: require('playwright-core/package.json').version, 'agent-browser': require('agent-browser/package.json').version};
  } catch (error) {
    throw Error(`--actions/--tokens require playwright-core and agent-browser under MOTE_BENCH_TOOLS (${prefix}): ${error.message}`);
  }
  let encoding;
  if (tokens) {
    try { encoding = require('js-tiktoken').getEncoding('cl100k_base'); }
    catch (error) { if (error.code !== 'MODULE_NOT_FOUND') throw error; }
  }
  return {
    chromium, prefix, versions,
    tokenMethod: encoding ? 'cl100k_base' : 'ceil(UTF-8 bytes / 4)',
    count(text) {
      let characters = 0;
      for (const _ of text) characters++;
      const tokens = encoding ? encoding.encode(text, [], []).length : Math.ceil(Buffer.byteLength(text) / 4);
      return {characters, tokens};
    },
  };
}

export function moteTool(run) {
  return {
    navigate: url => output(run.cli(['open', url])),
    click: selector => output(run.cli(['click', `css:${selector}`])),
    fill: (selector, value) => output(run.cli(['fill', `css:${selector}`, value])),
    snapshot: () => output(run.cli(['snap'])),
    evaluate: expression => run.evaluate(expression),
    observesActions: true,
  };
}

export async function withChromeTool(name, run, tools, use) {
  if (name === 'playwright') {
    const browser = await tools.chromium.connectOverCDP(run.endpoint, {timeout: 8000});
    try {
      const page = browser.contexts()[0]?.pages()[0];
      if (!page) throw Error('Playwright did not find the benchmark tab');
      page.setDefaultTimeout(5000);
      return await use({
        navigate: url => page.goto(url, {waitUntil: 'load', timeout: 20_000}).then(() => ''),
        click: selector => page.locator(selector).click().then(() => ''),
        fill: (selector, value) => page.locator(selector).fill(value).then(() => ''),
        snapshot: () => page.locator('body').ariaSnapshot(),
        evaluate: expression => page.evaluate(expression),
      });
    } finally { await browser.close(); }
  }
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('AGENT_BROWSER_')));
  Object.assign(env, {
    HOME: run.directory, XDG_RUNTIME_DIR: run.directory, MOTE_BENCH_OWNER: run.marker,
    npm_config_cache: path.join(tools.prefix, '.npm-cache'),
    AGENT_BROWSER_NO_VERSION_CHECK: '1',
    AGENT_BROWSER_DEFAULT_TIMEOUT: '5000',
    NO_PROXY: [process.env.NO_PROXY, '127.0.0.1'].filter(Boolean).join(','),
  });
  const invoke = (args, closing = false) => output(exec('npx', [
    '--offline', '--no-install', 'agent-browser', '--namespace', `bench-${run.marker.slice(0, 8)}`,
    '--session', 'compare', '--cdp', run.endpoint, ...args,
  ], {cwd: tools.prefix, env, signal: closing ? undefined : run.signal, timeout: closing ? 5000 : 15_000, maxBuffer: 4 * 1024 * 1024}));
  try {
    return await use({
      navigate: url => invoke(['open', url]),
      click: selector => invoke(['click', selector]),
      fill: (selector, value) => invoke(['fill', selector, value]),
      snapshot: () => invoke(['snapshot', '-i']),
      evaluate: expression => run.evaluate(expression),
    });
  } finally {
    // Externally attached Chrome is owned and stopped by the parent runner.
    try { await invoke(['close'], true); } catch (error) {
      if (!run.signal.aborted) throw error;
    }
  }
}

export async function timeActions(tool, url, count, signal) {
  await tool.navigate(url);
  await tool.click('#increment');
  await tool.fill('#entry', 'warm-up');
  const clickMs = [], fillMs = [];
  for (let i = 0; i < count; i++) {
    signal.throwIfAborted();
    let start = performance.now();
    await tool.click('#increment');
    clickMs.push(performance.now() - start);
    start = performance.now();
    await tool.fill('#entry', `Sample ${i}`);
    fillMs.push(performance.now() - start);
  }
  const clicks = await tool.evaluate(`Number(document.querySelector('#count').textContent)`);
  const finalValue = await tool.evaluate(`document.querySelector('#entry').value`);
  if (clicks !== count + 1 || finalValue !== `Sample ${count - 1}`) throw Error('action fixture did not apply the timed inputs');
  return {clickMs, fillMs};
}

export async function todoOutputs(tool, url, count) {
  const title = 'Buy pears';
  const steps = [];
  async function step(name, action) {
    const actionOutput = await action();
    const observations = tool.observesActions ? [] : [await tool.snapshot()];
    const size = [actionOutput, ...observations].reduce((total, text) => {
      const result = count(text);
      return {characters: total.characters + result.characters, tokens: total.tokens + result.tokens};
    }, {characters: 0, tokens: 0});
    steps.push({name, ...size});
  }
  async function expect(expression, description) {
    if (!await tool.evaluate(expression)) throw Error(`todo fixture did not apply ${description}`);
  }
  await step('open', () => tool.navigate(url));
  await step('fill', () => tool.fill('#title', title));
  await step('add', () => tool.click('#add'));
  await expect(`document.querySelector('#list li')?.textContent.includes(${JSON.stringify(title)})`, 'add');
  await step('complete', () => tool.click('#complete'));
  await expect(`document.querySelector('#complete')?.checked === true`, 'completion');
  await step('delete', () => tool.click('#delete'));
  await expect(`document.querySelector('#list').children.length === 0`, 'deletion');
  const total = steps.reduce((a, b) => ({characters: a.characters + b.characters, tokens: a.tokens + b.tokens}), {characters: 0, tokens: 0});
  return {total, steps};
}
