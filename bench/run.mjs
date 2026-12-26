import {execFile, spawn} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import fs from 'node:fs';
import {readFile} from 'node:fs/promises';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';
import {moteTool, timeActions, todoOutputs, toolsFor, withChromeTool} from './agent-tools.mjs';
import {contentCheck, contentObservation, ratio, smapsTotals, summarizeChecks} from './measurements.mjs';
import {markdown} from './report.mjs';

const exec = promisify(execFile);
const linux = process.platform === 'linux';
const repo = fileURLToPath(new URL('../', import.meta.url));
const fixtures = path.join(repo, 'tests', 'fixtures');
const fixturePages = ['snapshot', 'react-18', 'react-19', 'vue', 'svelte', 'jquery', 'htmx', 'alpine', 'lit'];
const engines = ['mote', 'chrome', 'lightpanda', 'obscura', 'moli'];
const tabPages = [
  'https://news.ycombinator.com/', 'https://docs.rs/', 'https://vuejs.org/',
  'https://react.dev/', 'https://developer.mozilla.org/', 'https://svelte.dev/',
  'https://www.rust-lang.org/', 'https://htmx.org/', 'https://lit.dev/', 'https://example.com/',
];
const usage = `node bench/run.mjs [--engines mote,chrome,lightpanda,obscura,moli] [--bin name=path]
  [--tabs N] [--actions] [--tokens] [--report file.md] [--fixtures] [--trials N] [--idle-ms N] [--action-count N] [url…]`;
const bodyCharacters = 32;
const bodyProbeMs = 25;
const bodyExpression = `location.href !== 'about:blank' && (document.body?.innerText ?? '').trim().length >= ${bodyCharacters}`;
const quietChrome = ['--disable-component-update', '--disable-background-networking',
  '--disable-features=OptimizationGuideModelDownloading,OptimizationHints,OnDeviceModelService'];
const rendererExpression = `(() => {
  const gl = document.createElement('canvas').getContext('webgl');
  const debug = gl?.getExtension('WEBGL_debug_renderer_info');
  return debug ? gl.getParameter(debug.UNMASKED_RENDERER_WEBGL) : null;
})()`;

function options(argv) {
  const result = {engines: null, bins: {}, urls: [], fixtures: false, tokens: false,
    actions: false, tabs: 0, trials: 3, idleMs: 10_000, actionCount: 100, report: null, help: false};
  const counts = {'--tabs': ['tabs', 1], '--trials': ['trials', 1], '--idle-ms': ['idleMs', 0], '--action-count': ['actionCount', 1]};
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') result.help = true;
    else if (arg === '--fixtures') result.fixtures = true;
    else if (arg === '--tokens') result.tokens = true;
    else if (arg === '--actions') result.actions = true;
    else if (arg === '--report' || arg.startsWith('--report=')) {
      const filename = arg === '--report' ? argv[++i] : arg.slice(9);
      if (!filename || filename.startsWith('--')) throw Error('--report needs a file path');
      result.report = path.resolve(filename);
    } else if (Object.hasOwn(counts, arg.split('=')[0])) {
      const [name, inline] = arg.split('=');
      const [key, min] = counts[name];
      const raw = inline ?? argv[++i] ?? '';
      const count = Number(raw);
      if (!/^\d+$/.test(raw) || !Number.isSafeInteger(count) || count < min) throw Error(`${name} needs an integer ≥ ${min}`);
      result[key] = count;
    } else if (arg === '--engines' || arg.startsWith('--engines=')) {
      result.engines = [...new Set((arg.split('=')[1] ?? argv[++i] ?? '').split(','))];
      if (result.engines.some(name => !engines.includes(name))) throw Error('unknown or empty --engines value');
    } else if (arg === '--bin' || arg.startsWith('--bin=')) {
      const match = /^([^=]+)=(.+)$/.exec(arg === '--bin' ? argv[++i] ?? '' : arg.slice(6));
      if (!match || !engines.includes(match[1])) throw Error('expected --bin engine=path');
      result.bins[match[1]] = match[2].includes(path.sep) ? path.resolve(match[2]) : match[2];
    } else if (arg.startsWith('-')) throw Error(`unknown option ${arg}`);
    else result.urls.push(arg);
  }
  result.engines ??= result.report ? engines : ['mote', 'chrome'];
  if (result.report) {
    result.tabs ||= 10;
    result.actions = true;
    result.tokens = true;
  }
  if (!result.urls.length && !result.fixtures && !result.tabs && !result.actions && !result.tokens && !result.help) {
    throw Error('supply a URL, --fixtures, --tabs, --actions, --tokens or --report');
  }
  return result;
}

function binary(name, overrides) {
  if (overrides[name]) return overrides[name];
  if (name === 'mote') {
    const release = path.join(repo, 'target', 'release', 'mote');
    return fs.existsSync(release) ? release : 'mote';
  }
  if (name === 'chrome') {
    const installed = linux ? '/usr/bin/google-chrome-stable' : '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
    return fs.existsSync(installed) ? installed : 'google-chrome';
  }
  return name;
}

async function listen(server) {
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  return server.address().port;
}

function closeServer(server) {
  return new Promise((resolve, reject) => {
    server.close(error => error ? reject(error) : resolve());
    server.closeAllConnections?.();
  });
}

async function serveFixtures() {
  const types = {'.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript'};
  const server = http.createServer(async (req, res) => {
    try {
      const name = decodeURIComponent(new URL(req.url, 'http://localhost').pathname.slice(1)) || 'snapshot.html';
      const file = path.resolve(fixtures, name);
      if (!file.startsWith(fixtures + path.sep) || req.method !== 'GET') throw Error('not a fixture');
      const body = await readFile(file);
      res.writeHead(200, {'Content-Type': `${types[path.extname(file)] ?? 'application/octet-stream'}; charset=utf-8`, 'Content-Length': body.length});
      res.end(body);
    } catch {
      res.writeHead(404).end('fixture not found');
    }
  });
  const port = await listen(server);
  return {server, origin: `http://127.0.0.1:${port}/`};
}

async function until(test, timeout, signal, description) {
  const deadline = performance.now() + timeout;
  let interval = 10;
  for (;;) {
    signal?.throwIfAborted();
    const result = await test();
    if (result) return result;
    const remaining = deadline - performance.now();
    if (remaining <= 0) throw Error(`timeout ${description}`);
    await delay(Math.min(interval, remaining), undefined, {signal});
    interval = Math.min(200, interval * 2);
  }
}

class Cdp {
  #socket;
  #signal;
  #id = 0;
  #pending = new Map();
  #events = new Set();
  #stopped;

  constructor(socket, signal) {
    this.#socket = socket;
    this.#signal = signal;
    socket.addEventListener('message', ({data}) => {
      const message = JSON.parse(data);
      if (message.id !== undefined) this.#pending.get(message.id)?.(message.error ? Error(message.error.message) : null, message.result);
      else for (const listener of this.#events) listener(message);
    });
    socket.addEventListener('close', () => this.close(Error('CDP socket closed')), {once: true});
    socket.addEventListener('error', () => this.close(Error('CDP socket failed')), {once: true});
  }

  static async connect(url, signal) {
    if (typeof WebSocket !== 'function') throw Error('CDP requires Node.js 22 or newer');
    const socket = new WebSocket(url);
    const attempt = AbortSignal.any([signal, AbortSignal.timeout(10_000)]);
    try {
      await new Promise((resolve, reject) => {
        attempt.throwIfAborted();
        socket.addEventListener('open', resolve, {once: true, signal: attempt});
        socket.addEventListener('error', () => reject(Error('could not connect CDP')), {once: true, signal: attempt});
        attempt.addEventListener('abort', () => reject(attempt.reason), {once: true});
      });
      return new Cdp(socket, signal);
    } catch (error) { socket.close(); throw error; }
  }

  #operation(description, register, timeout = 30_000) {
    this.#signal.throwIfAborted();
    if (this.#stopped) return Promise.reject(this.#stopped);
    return new Promise((resolve, reject) => {
      let unregister;
      const finish = (error, value) => {
        clearTimeout(timer);
        this.#signal.removeEventListener('abort', abort);
        unregister?.();
        if (error) reject(error); else resolve(value);
      };
      const abort = () => finish(this.#signal.reason);
      const timer = setTimeout(() => finish(Error(`CDP timeout: ${description}`)), timeout);
      this.#signal.addEventListener('abort', abort, {once: true});
      try { unregister = register(finish); } catch (error) { finish(error); }
    });
  }

  send(method, params = {}, sessionId, timeout) {
    const id = ++this.#id;
    return this.#operation(method, finish => {
      this.#socket.send(JSON.stringify({id, method, params, sessionId}));
      this.#pending.set(id, finish);
      return () => this.#pending.delete(id);
    }, timeout);
  }

  event(method, sessionId) {
    return this.#operation(method, finish => {
      const listener = (message, error) => {
        if (error || (message.method === method && message.sessionId === sessionId)) finish(error, message?.params);
      };
      this.#events.add(listener);
      return () => this.#events.delete(listener);
    });
  }

  close(error = Error('benchmark finished')) {
    if (this.#stopped) return;
    this.#stopped = error;
    for (const finish of this.#pending.values()) finish(error);
    for (const listener of this.#events) listener(null, error);
    this.#socket.close();
  }
}

function cpuTime(time) {
  const [days, clock] = time.includes('-') ? time.split('-') : [0, time];
  return Number(days) * 86400 + clock.split(':').reduce((value, field) => value * 60 + Number(field), 0);
}

async function processTable(ticks) {
  const table = [];
  if (linux) {
    for (const dir of fs.readdirSync('/proc')) {
      if (!/^\d+$/.test(dir)) continue;
      try {
        const stat = fs.readFileSync(`/proc/${dir}/stat`, 'utf8');
        const fields = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
        if (fields[0] === 'Z') continue;
        const [utime, stime, cutime, cstime] = fields.slice(11, 15).map(Number);
        table.push({pid: Number(dir), ppid: Number(fields[1]), pgid: Number(fields[2]), cpu: (utime + stime + cutime + cstime) / ticks});
      } catch (error) { if (!['ENOENT', 'ESRCH', 'EACCES'].includes(error.code)) throw error; }
    }
  } else {
    const {stdout} = await exec('/bin/ps', ['-axo', 'pid=,ppid=,pgid=,rss=,time=,state='], {maxBuffer: 4 * 1024 * 1024});
    for (const row of stdout.trim().split('\n')) {
      const [pid, ppid, pgid, rss, time, state] = row.trim().split(/\s+/);
      if (pid && time && !state?.startsWith('Z')) table.push({pid: Number(pid), ppid: Number(ppid), pgid: Number(pgid), rss: Number(rss), cpu: cpuTime(time)});
    }
  }
  return table;
}

async function tagged(table, marker) {
  const key = `MOTE_BENCH_OWNER=${marker}`;
  if (linux) return table.filter(({pid}) => {
    try { return fs.readFileSync(`/proc/${pid}/environ`, 'utf8').split('\0').includes(key); }
    catch (error) { if (['ENOENT', 'ESRCH', 'EACCES', 'EPERM'].includes(error.code)) return false; throw error; }
  }).map(({pid}) => pid);
  const {stdout} = await exec('/bin/ps', ['eww', '-axo', 'pid=,command='], {maxBuffer: 32 * 1024 * 1024});
  return stdout.split('\n').filter(row => row.split(/\s+/).includes(key)).map(row => Number(row.trim().split(/\s+/, 1)[0]));
}

function processTree(table, roots, group) {
  const children = new Map();
  for (const proc of table) {
    if (!children.has(proc.ppid)) children.set(proc.ppid, []);
    children.get(proc.ppid).push(proc.pid);
  }
  const selected = new Set(roots);
  if (group) for (const {pid, pgid} of table) if (pgid === group) selected.add(pid);
  for (const pid of selected) for (const child of children.get(pid) ?? []) selected.add(child);
  return table.filter(({pid}) => selected.has(pid));
}

async function sample(ticks, roots, group) {
  const table = await processTable(ticks);
  const tree = processTree(table, roots, group);
  if (!tree.length) throw Error('browser process exited');
  let memory = 0, anonymous = 0, dirty = 0, swap = 0, memoryProcesses = 0, swapProcesses = 0, cpuSeconds = 0;
  for (const proc of tree) {
    cpuSeconds += proc.cpu;
    if (!linux) { memory += proc.rss; memoryProcesses++; continue; }
    try {
      const smaps = smapsTotals(fs.readFileSync(`/proc/${proc.pid}/smaps`, 'utf8'));
      if (!smaps) continue;
      memory += smaps.pssKb;
      anonymous += smaps.anonPrivateKb;
      dirty += smaps.dirtyKb;
      memoryProcesses++;
      if (smaps.swapPssKb !== null) { swap += smaps.swapPssKb; swapProcesses++; }
    } catch (error) { if (!['ENOENT', 'ESRCH', 'EACCES', 'EPERM', 'EINVAL'].includes(error.code)) throw error; }
  }
  const hasPrivate = linux && memoryProcesses > 0;
  const hasSwap = hasPrivate && memoryProcesses === swapProcesses;
  return {memoryMiB: memoryProcesses ? memory / 1024 : null, anonPrivateMiB: hasPrivate ? anonymous / 1024 : null,
    privateDirtyMiB: hasPrivate ? dirty / 1024 : null, swapPssMiB: hasSwap ? swap / 1024 : null,
    dirtyAndSwapMiB: hasSwap ? (dirty + swap) / 1024 : null, memoryProcesses, swapProcesses, cpuSeconds, processes: tree.length};
}

function signalPid(pid, signal) {
  try { process.kill(pid, signal); } catch (error) { if (error.code !== 'ESRCH') throw error; }
}

async function cleanup(ticks, marker, group, grace = 0) {
  async function owned() {
    const table = await processTable(ticks);
    const markers = await tagged(table, marker);
    if (group) {
      // Include descendants that moved to another process group while the root was alive.
      return processTree(table, [...markers, group], group).map(({pid}) => pid);
    }
    return processTree(table, markers, undefined).map(({pid}) => pid);
  }
  async function stop(signal, timeout) {
    const pids = await owned();
    if (!pids.length) return;
    if (group) signalPid(-group, signal);
    for (const pid of pids) signalPid(pid, signal);
    await until(async () => !(await owned()).length, timeout, undefined, 'cleaning up browser processes');
  }
  if (grace) {
    try {
      await until(async () => !(await owned()).length, grace, undefined, 'waiting for graceful browser exit');
      return;
    } catch (error) {
      if (!error.message.startsWith('timeout ')) throw error;
    }
  }
  try { await stop('SIGTERM', 1200); }
  catch { await stop('SIGKILL', 2000); }
}

function chromeArgs(port, profile) {
  const gpu = linux ? ['--use-gl=angle', '--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'] : [];
  return ['--headless=new', `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, '--no-first-run',
    ...gpu, ...quietChrome, 'about:blank'];
}

function launchArgs(engine, port, profile) {
  if (engine === 'chrome') return chromeArgs(port, profile);
  return ['serve', ...(engine === 'lightpanda' ? ['--host', '127.0.0.1'] : []), '--port', String(port)];
}

async function benchmarkMetadata(argv, opts, root, signal) {
  const executableNames = new Set([...opts.engines, ...(opts.actions || opts.tokens ? ['mote', 'chrome'] : [])]);
  const details = await Promise.all([...executableNames].map(async engine => {
    const bin = binary(engine, opts.bins);
    const args = engine === 'mote' ? ['open', '<url>', '[-n]'] : launchArgs(engine, '<port>', '<profile>');
    const info = {binary: bin, args};
    const env = {...process.env, MOTE_HOME: path.join(root, 'version-home'), MOTE_SOCKET: path.join(root, 'version-s')};
    try {
      const {stdout, stderr} = await exec(bin, [engine === 'lightpanda' ? 'version' : '--version'], {timeout: 3000, env, signal});
      info.version = (stdout.trim() || stderr.trim()).split('\n')[0] || null;
      if (!info.version) info.error = 'empty version output';
    } catch (error) { info.error = (error.stderr || error.message).trim().split('\n')[0]; }
    return [engine, info];
  }));
  const cpus = os.cpus();
  return {date: new Date().toISOString(), argv, hardware: {
    host: os.hostname(), cpu: cpus[0]?.model, logicalCpus: cpus.length, memoryGiB: os.totalmem() / 2 ** 30,
    os: os.type(), kernel: os.release(), arch: os.arch(),
  }, engines: Object.fromEntries(details)};
}

async function startCdp(engine, bin, directory, env, signal, launched) {
  const profile = path.join(directory, 'profile');
  let port = 0;
  if (engine === 'chrome') {
    fs.rmSync(path.join(profile, 'DevToolsActivePort'), {force: true});
  } else {
    const probe = net.createServer();
    port = await listen(probe);
    await closeServer(probe);
  }
  const child = spawn(bin, launchArgs(engine, port, profile), {cwd: directory, env, detached: true, stdio: 'ignore'});
  let failure;
  child.once('error', error => { failure = error; });
  child.once('exit', (code, signal) => { failure = Error(`browser exited (${code ?? signal})`); });
  launched(child.pid);
  const address = await until(async () => {
    if (failure) throw failure;
    if (engine === 'chrome') {
      try {
        const [actualPort, socket] = (await readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).trim().split('\n');
        if (/^\d+$/.test(actualPort) && socket?.startsWith('/')) return `ws://127.0.0.1:${actualPort}${socket}`;
      } catch (error) { if (error.code !== 'ENOENT') throw error; }
      return null;
    }
    try {
      const response = await fetch(`http://127.0.0.1:${port}/json/version`, {signal: AbortSignal.any([signal, AbortSignal.timeout(700)])});
      return (await response.json()).webSocketDebuggerUrl;
    } catch { signal.throwIfAborted(); return null; }
  }, 15_000, signal, 'waiting for CDP');
  return {cdp: await Cdp.connect(address, signal), address};
}

async function withBrowser(engine, urls, ctx, use) {
  const {opts, signal, ticks, root} = ctx;
  const isFixture = url => new URL(url).origin === opts.fixtureOrigin;
  const localObscura = engine === 'obscura' && urls.some(isFixture);
  if (localObscura && !urls.every(isFixture)) {
    throw Error('Obscura fixture tabs must not share a browser with remote URLs');
  }
  const directory = fs.mkdtempSync(path.join(root, `${engine}-`));
  fs.chmodSync(directory, 0o700);
  const marker = randomUUID();
  const env = {...process.env, MOTE_BENCH_OWNER: marker};
  delete env.MOTE_IDLE_SECS;
  if (localObscura) env.OBSCURA_ALLOW_PRIVATE_NETWORK = '1';
  const bin = binary(engine, opts.bins);
  let cdp; let primary; let group; let roots = [];
  const attached = [];
  const cli = (args, stop = false) => exec(bin, args, {
    env, cwd: directory, timeout: stop ? 5000 : 30_000, signal: stop ? undefined : signal, maxBuffer: 4 * 1024 * 1024,
  });
  if (engine === 'mote') {
    env.MOTE_HOME = path.join(directory, 'home');
    env.MOTE_SOCKET = path.join(directory, 's');
  } else if (engine !== 'chrome') {
    env.HOME = directory;
    env.XDG_CONFIG_HOME = path.join(directory, 'config');
    env.XDG_DATA_HOME = path.join(directory, 'data');
    env.XDG_CACHE_HOME = path.join(directory, 'cache');
    env.XDG_STATE_HOME = path.join(directory, 'state');
  }

  async function stop() {
    let grace = 0;
    if (engine === 'mote') {
      try { await cli(['stop'], true); } catch { /* The owned daemon can still be terminated below. */ }
    } else if (engine === 'chrome' && cdp && !signal.aborted) {
      try { await cdp.send('Browser.close', {}, undefined, 2000); grace = 1600; }
      catch (error) { if (error.message === 'CDP socket closed') grace = 1600; }
    }
    cdp?.close();
    cdp = undefined;
    await cleanup(ticks, marker, group, grace);
    group = undefined;
  }
  async function attach(targetId) {
    targetId ??= (await cdp.send('Target.createTarget', {url: 'about:blank'})).targetId;
    const {sessionId} = await cdp.send('Target.attachToTarget', {targetId, flatten: true});
    await cdp.send('Page.enable', {}, sessionId);
    attached.push(sessionId);
    return sessionId;
  }
  async function boot() {
    const info = await startCdp(engine, bin, directory, env, signal, pid => { group = pid; roots = pid ? [pid] : []; });
    cdp = info.cdp;
    attached.length = 0;
    let targetId;
    if (engine === 'chrome') {
      const {targetInfos} = await cdp.send('Target.getTargets');
      targetId = targetInfos.find(info => info.type === 'page' && info.url === 'about:blank')?.targetId;
    }
    primary = await attach(targetId);
    return info.address;
  }
  async function navigate(url, {newTab = false} = {}) {
    if (engine === 'mote') return (await cli(['open', url, ...(newTab ? ['-n'] : [])])).stdout;
    const tab = newTab ? await attach() : primary;
    await Promise.all([
      cdp.event('Page.loadEventFired', tab),
      cdp.send('Page.navigate', {url}, tab).then(({errorText}) => { if (errorText) throw Error(errorText); }),
    ]);
  }
  async function moteTabs() {
    return [...(await cli(['tabs'])).stdout.matchAll(/^[ \t]*(?:\*[ \t]*)?(\d+)[ \t]+/gm)]
      .map(match => match[1]).sort((a, b) => Number(a) - Number(b));
  }
  async function evaluate(expression, tab) {
    if (engine === 'mote') {
      // The CLI escapes page text resembling eN refs; do not send raw JSON through it.
      const wire = `encodeURIComponent(JSON.stringify((${expression}) ?? null)).replaceAll('e', '%65')`;
      const {stdout} = await cli([...(tab ? ['-t', tab] : []), 'eval', wire]);
      return JSON.parse(decodeURIComponent(stdout.trim()));
    }
    const response = await cdp.send('Runtime.evaluate', {expression, returnByValue: true}, tab ?? primary);
    if (response.exceptionDetails) throw Error(response.exceptionDetails.exception?.description ?? response.exceptionDetails.text);
    return response.result?.value;
  }
  async function observe(tab) {
    const proof = await evaluate(contentObservation, tab);
    if (!Number.isInteger(proof?.textLength) || !Number.isInteger(proof?.elements)) throw Error('DOM metrics unavailable');
    if (engine === 'mote' && !proof.status) {
      const requestUrl = proof.url.split('#', 1)[0];
      const text = (await cli([...(tab ? ['-t', tab] : []), 'requests', requestUrl])).stdout;
      for (const [, status, url] of text.matchAll(/^GET (\d{3}) (\S+) \d+ms \d+B$/gm)) {
        if (url === requestUrl) proof.status = Number(status);
      }
    }
    return proof;
  }
  async function observeTabs(count) {
    const tabs = engine === 'mote' ? await moteTabs() : attached;
    const active = engine === 'chrome' ? (await cdp.send('Target.getTargets')).targetInfos.filter(info => info.type === 'page').length : tabs.length;
    if (active !== count || tabs.length !== count) throw Error(`expected ${count} tabs, found ${active}`);
    const proofs = [];
    for (const tab of tabs) proofs.push(await observe(tab));
    return proofs;
  }
  try {
    let endpoint;
    if (engine === 'mote') {
      await navigate('about:blank');
      roots = await tagged(await processTable(ticks), marker);
      if (!roots.length) throw Error('could not identify the isolated mote daemon');
    } else {
      endpoint = await boot();
      if (engine === 'chrome') {
        if (await evaluate(`location.href`) !== 'about:blank') throw Error('warm-up tab was not blank');
        await stop();
        endpoint = await boot();
      }
    }
    return await use({cli, endpoint, directory, marker, signal, navigate, evaluate, observe, observeTabs,
      sample: () => sample(ticks, roots, group)});
  } finally {
    try { await stop(); }
    catch (error) { throw Error(`${error.message}; profile retained at ${directory}`); }
    fs.rmSync(directory, {recursive: true, force: true});
  }
}

async function firstBody(run, url) {
  await run.navigate('about:blank');
  const started = performance.now();
  // Script assignment starts navigation without applying the CLI's open/settle deadline.
  await run.evaluate(`(location.assign(${JSON.stringify(url)}), true)`);
  const deadline = started + 15_000;
  for (;;) {
    run.signal.throwIfAborted();
    try {
      if (await run.evaluate(bodyExpression)) return {bodyMs: performance.now() - started};
    } catch (error) {
      const message = error.stderr || error.message;
      if (!/Execution context was destroyed|Cannot find context|Evaluation document navigated away|JavaScript is unavailable/i.test(message)) throw error;
    }
    const left = deadline - performance.now();
    if (left <= 0) return {bodyMs: null, bodyReason: 'body text threshold was not observed'};
    await delay(Math.min(left, bodyProbeMs), undefined, {signal: run.signal});
  }
}

function deltaMemory(end, start, key = 'memoryMiB') {
  return end[key] === null || start[key] === null ? null : end[key] - start[key];
}

async function measurePage(engine, url, ctx) {
  const {opts, signal, tools} = ctx;
  return withBrowser(engine, [url], ctx, async run => {
    const blank = await run.sample();
    const started = performance.now();
    const snapshot = await run.navigate(url);
    const openMs = performance.now() - started;
    const page = await run.sample();
    await delay(opts.idleMs, undefined, {signal});
    const idle = await run.sample();
    const proof = await run.observe();
    const observedBody = contentCheck(proof, null, true).state === 'verified';
    const gpuRenderer = engine === 'chrome' ? await run.evaluate(rendererExpression) ?? null : undefined;
    let outputs;
    if (opts.tokens && observedBody && engine === 'mote') outputs = {mote: tools.count(snapshot)};
    if (opts.tokens && observedBody && engine === 'chrome') {
      outputs = {};
      for (const name of ['agent-browser', 'playwright']) {
        outputs[name] = await withChromeTool(name, run, tools, async tool => tools.count(await tool.snapshot()));
      }
    }
    const readiness = observedBody && proof.textLength >= bodyCharacters ? await firstBody(run, url)
      : {bodyMs: null, bodyReason: 'no readable body above threshold'};
    return {openMs, ...readiness, blank, page, idle, pageDeltaMiB: deltaMemory(page, blank),
      pageCpuSeconds: page.cpuSeconds - blank.cpuSeconds, idleCpuSeconds: idle.cpuSeconds - page.cpuSeconds,
      proof, textLength: proof.textLength, elements: proof.elements, outputs, gpuRenderer};
  });
}

async function measureTabs(engine, urls, ctx) {
  return withBrowser(engine, urls, ctx, async run => {
    const blank = await run.sample();
    await run.navigate(urls[0]);
    const first = await run.sample();
    for (const url of urls.slice(1)) await run.navigate(url, {newTab: true});
    const last = await run.sample();
    await delay(ctx.opts.idleMs, undefined, {signal: ctx.signal});
    const idle = await run.sample();
    const proofs = await run.observeTabs(urls.length);
    const perAdded = key => {
      const growth = deltaMemory(last, first, key);
      return urls.length > 1 && growth !== null ? growth / (urls.length - 1) : null;
    };
    return {blank, first, last, idle, activeTabs: proofs.length, proofs, perAddedTabMiB: perAdded('memoryMiB'),
      perAddedAnonPrivateMiB: perAdded('anonPrivateMiB'), perAddedDirtyAndSwapMiB: perAdded('dirtyAndSwapMiB'),
      totalGrowthMiB: deltaMemory(last, blank)};
  });
}

function median(numbers) {
  const sorted = [...numbers].sort((a, b) => a - b);
  const half = sorted.length >> 1;
  return sorted.length % 2 ? sorted[half] : (sorted[half - 1] + sorted[half]) / 2;
}

function medians(values) {
  if (values.every(Number.isFinite)) return median(values);
  if (values.some(value => value == null)) return null;
  const first = values[0];
  if (Array.isArray(first)) return first.map((_, index) => medians(values.map(value => value[index])));
  if (typeof first === 'object') return Object.fromEntries(Object.keys(first).map(key => [key, medians(values.map(value => value[key]))]));
  return values.every(value => value === first) ? first : null;
}

async function compare(ctx, engines, run) {
  const samples = engines.map(() => []);
  outer: for (let trial = 0; trial < ctx.opts.trials; trial++) {
    for (let i = 0; i < engines.length; i++) {
      if (ctx.signal.aborted) break outer;
      const index = (trial + i) % engines.length;
      try { samples[index].push(await run(engines[index])); }
      catch (error) { samples[index].push({error: (error.stderr || error.message).trim()}); }
    }
  }
  return engines.map((engine, index) => {
    const trials = samples[index];
    const failure = trials.find(row => row.error);
    if (failure || trials.length !== ctx.opts.trials) {
      if (!process.exitCode) process.exitCode = 1;
      return {engine, error: failure?.error ?? 'interrupted', trials};
    }
    return {engine, ...medians(trials), trials};
  });
}

function verifyRows(rows, multipleTabs = false) {
  const baseline = rows.find(row => row.engine === 'chrome' && !row.error);
  const slot = multipleTabs ? 'last' : 'page';
  for (const row of rows) {
    if (row.error) continue;
    const checks = [];
    for (const [index, trial] of row.trials.entries()) {
      const reference = baseline?.trials[index];
      if (multipleTabs) {
        for (const [index, proof] of trial.proofs.entries()) checks.push(contentCheck(proof, reference?.proofs[index], row === baseline));
      } else {
        checks.push(contentCheck(trial.proof, reference?.proof, row === baseline));
      }
    }
    row.validation = summarizeChecks(checks);
  }
  if (baseline?.validation.state !== 'verified') return;
  const completeMemory = row => row.trials.every(trial => trial[slot].memoryProcesses === trial[slot].processes);
  for (const row of rows) {
    if (row.validation?.state !== 'verified') continue;
    const memory = key => completeMemory(row) && completeMemory(baseline) ? ratio(baseline[slot][key], row[slot][key]) : null;
    row.versusChrome = {memory: memory('memoryMiB'), anonymous: memory('anonPrivateMiB'), dirtyAndSwap: memory('dirtyAndSwapMiB')};
    if (!multipleTabs) {
      row.versusChrome.cpu = ratio(baseline.pageCpuSeconds, row.pageCpuSeconds);
      row.versusChrome.body = ratio(baseline.bodyMs, row.bodyMs);
    }
  }
}

async function workload(engine, fixtureOrigin, ctx) {
  const {opts, tools, signal} = ctx;
  const controls = new URL('bench-controls.html', fixtureOrigin).href;
  const todo = new URL('bench-todo.html', fixtureOrigin).href;
  const urls = [opts.actions ? controls : null, opts.tokens ? todo : null].filter(Boolean);
  async function measure(tool) {
    const result = {};
    if (opts.actions) {
      const actions = await timeActions(tool, controls, opts.actionCount, signal);
      result.actions = {clickMs: median(actions.clickMs), fillMs: median(actions.fillMs)};
    }
    if (opts.tokens) result.todo = await todoOutputs(tool, todo, tools.count);
    return result;
  }
  return withBrowser(engine, urls, ctx, async run => {
    if (engine === 'mote') return {mote: await measure(moteTool(run))};
    const result = {};
    for (const name of ['agent-browser', 'playwright']) result[name] = await withChromeTool(name, run, tools, measure);
    return result;
  });
}

function print(results, tabs, workflows, ctx, metadata) {
  const {opts, tools} = ctx;
  const fmt = (value, digits = 2) => value == null ? '-' : value.toFixed(digits);
  const size = value => value ? `${value.characters} / ${value.tokens}` : '-';
  const snapshotTools = ['mote', 'playwright', 'agent-browser'];
  const printTable = rows => console.error(rows.map(row => row.join('\t')).join('\n'));
  const error = r => `ERROR ${r.error.split('\n')[0]}`;
  const check = r => `${r.validation.state} (${r.validation.verified}/${r.validation.checked})`;
  const memory = linux ? 'PSS' : 'RSS';
  if (results.length) {
    const rows = [['URL', 'engine', 'content check', `blank ${memory} MiB`, `page ${memory} MiB`, 'page anon private MiB', 'page dirty+swap MiB',
      'Δ MiB', 'idle MiB', 'open ms', 'body ms', 'page CPU s', 'Δ CPU s', 'idle CPU s', 'text units', 'elements',
      ...(opts.tokens ? snapshotTools.map(name => `${name} chars / tokens`) : [])]];
    for (const r of results) rows.push(r.error ? [r.url, r.engine, error(r)] :
      [r.url, r.engine, check(r), fmt(r.blank.memoryMiB), fmt(r.page.memoryMiB), fmt(r.page.anonPrivateMiB), fmt(r.page.dirtyAndSwapMiB),
        fmt(r.pageDeltaMiB), fmt(r.idle.memoryMiB), fmt(r.openMs, 0), fmt(r.bodyMs, 0), fmt(r.page.cpuSeconds), fmt(r.pageCpuSeconds),
        fmt(r.idleCpuSeconds), r.textLength, r.elements, ...(opts.tokens ? snapshotTools.map(name => size(r.outputs?.[name])) : [])]);
    printTable(rows);
  }
  if (tabs.length) {
    const rows = [['engine', 'tabs', 'content check', `blank ${memory} MiB`, `first ${memory} MiB`, `all ${memory} MiB`,
      'all anon private MiB', 'all dirty+swap MiB', 'idle MiB', 'Δ MiB', `MiB ${memory} / added tab`, 'anon private / tab', 'dirty+swap / tab']];
    for (const row of tabs) rows.push(row.error ? [row.engine, row.urls.length, error(row)] :
      [row.engine, row.urls.length, check(row), fmt(row.blank.memoryMiB), fmt(row.first.memoryMiB), fmt(row.last.memoryMiB),
        fmt(row.last.anonPrivateMiB), fmt(row.last.dirtyAndSwapMiB), fmt(row.idle.memoryMiB), fmt(row.totalGrowthMiB), fmt(row.perAddedTabMiB),
        fmt(row.perAddedAnonPrivateMiB), fmt(row.perAddedDirtyAndSwapMiB)]);
    printTable(rows);
  }
  if (workflows.length) {
    const rows = [['tool', ...(opts.actions ? ['click ms', 'fill ms'] : []), ...(opts.tokens ? ['todo chars / tokens'] : [])]];
    for (const run of workflows) {
      if (run.error) { rows.push([run.engine, error(run)]); continue; }
      for (const name of snapshotTools) {
        if (!run[name]) continue;
        const value = run[name];
        rows.push([name, ...(opts.actions ? [fmt(value.actions.clickMs), fmt(value.actions.fillMs)] : []),
          ...(opts.tokens ? [size(value.todo.total)] : [])]);
      }
    }
    printTable(rows);
  }
  const data = {memory, idleMs: opts.idleMs, trials: opts.trials, metadata,
    bodyProbe: {characters: bodyCharacters, intervalMs: bodyProbeMs, separateNavigation: true},
    actionCount: opts.actions ? opts.actionCount : undefined, tokenMethod: opts.tokens ? tools.tokenMethod : undefined,
    automationVersions: tools?.versions, chromeWarmup: true, chromeBackgroundFlags: quietChrome, results, tabs, workflows};
  console.log(JSON.stringify(data, null, 2));
  if (opts.report) fs.writeFileSync(opts.report, markdown(data), 'utf8');
}

async function main() {
  const argv = process.argv.slice(2);
  const opts = options(argv);
  if (opts.help) { console.log(usage); return; }
  if (!linux && process.platform !== 'darwin') throw Error('only Linux and macOS are supported');
  const tools = opts.actions || opts.tokens ? toolsFor(repo, opts.tokens) : null;
  const ticks = linux ? Number((await exec('getconf', ['CLK_TCK'])).stdout) : 1;
  if (!Number.isFinite(ticks) || ticks <= 0) throw Error('invalid CLK_TCK');
  const base = process.env.MOTE_BENCH_ROOT ?? (linux && os.tmpdir() === '/tmp' ? '/var/tmp' : os.tmpdir());
  const root = fs.mkdtempSync(path.join(base, 'mtb-'));
  const controller = new AbortController();
  const interrupt = () => { process.exitCode = 130; controller.abort(Error('interrupted')); };
  const terminate = () => { process.exitCode = 143; controller.abort(Error('terminated')); };
  process.on('SIGINT', interrupt);
  process.on('SIGTERM', terminate);
  const results = [], tabs = [], workflows = [];
  const ctx = {opts, root, ticks, signal: controller.signal, tools};
  let fixtureServer, metadata;
  try {
    if (opts.report) metadata = await benchmarkMetadata(argv, opts, root, ctx.signal);
    if (opts.fixtures || opts.actions || opts.tokens) {
      fixtureServer = await serveFixtures();
      opts.fixtureOrigin = new URL(fixtureServer.origin).origin;
    }
    const inputs = opts.urls.length ? opts.urls : opts.fixtures ? fixturePages.map(name => `${name}.html`) : opts.tabs ? tabPages : [];
    const urls = inputs.map(input => new URL(input, opts.fixtures ? fixtureServer.origin : undefined).href);
    if (!opts.tabs || opts.report) {
      for (const url of urls) {
        if (ctx.signal.aborted) break;
        const rows = await compare(ctx, opts.engines, engine => measurePage(engine, url, ctx));
        verifyRows(rows);
        for (const row of rows) results.push({url, ...row});
      }
    }
    if (opts.tabs && !ctx.signal.aborted) {
      const workloadUrls = Array.from({length: opts.tabs}, (_, index) => urls[index % urls.length]);
      const rows = await compare(ctx, opts.engines, engine => measureTabs(engine, workloadUrls, ctx));
      verifyRows(rows, true);
      for (const row of rows) tabs.push({urls: workloadUrls, ...row});
    }
    if ((opts.actions || opts.tokens) && !ctx.signal.aborted) {
      workflows.push(...await compare(ctx, ['mote', 'chrome'], engine => workload(engine, fixtureServer.origin, ctx)));
    }
  } finally {
    try { if (fixtureServer) await closeServer(fixtureServer.server); }
    finally {
      try { fs.rmdirSync(root); } catch (error) { if (error.code !== 'ENOTEMPTY') throw error; }
      process.off('SIGINT', interrupt);
      process.off('SIGTERM', terminate);
    }
  }
  print(results, tabs, workflows, ctx, metadata);
}

main().catch(error => { console.error(error.message); console.error(usage); if (!process.exitCode) process.exitCode = 1; });
