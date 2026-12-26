import {ratio} from './measurements.mjs';

const tools = ['mote', 'playwright', 'agent-browser'];
const fmt = (value, digits = 2) => Number.isFinite(value) ? value.toFixed(digits) : '—';
const times = value => Number.isFinite(value) ? `${value.toFixed(2)}×` : '—';
const size = value => value ? `${value.characters} / ${value.tokens}` : '—';
const line = value => String(value ?? '—').replace(/[\r\n\t]/g, ' ').replace(/[&<>|]/g,
  char => ({'&': '&amp;', '<': '&lt;', '>': '&gt;', '|': '&#124;'})[char]);
const validation = {verified: '확인', failed: '실패', mismatch: 'Chrome과 불일치', unverified: '대조 없음'};

function resultText(row) {
  if (row.error) return `실패: ${row.error.split('\n')[0]}`;
  const v = row.validation;
  if (!v) return '—';
  return `${validation[v.state]} (${v.verified}/${v.checked})${v.reason ? `: ${v.reason}` : ''}`;
}

function table(headers, rows) {
  return [headers, headers.map(() => '---'), ...rows].map(row => `| ${row.map(line).join(' | ')} |`).join('\n');
}

function memoryFields(sample) {
  return [fmt(sample?.memoryMiB), fmt(sample?.anonPrivateMiB), fmt(sample?.dirtyAndSwapMiB)];
}

function factors(values, names) {
  return names.map(name => times(values?.[name])).join(' / ');
}

export function markdown(data) {
  const {metadata, results, tabs, workflows, memory, trials, idleMs, actionCount, tokenMethod} = data;
  const hardware = metadata.hardware;
  const parts = [
    '# 브라우저 벤치마크',
    `- 시각(UTC): ${line(metadata.date)}\n- 장비: ${line(hardware.host)} · ${line(hardware.cpu)} · ${hardware.logicalCpus} 논리 CPU · ${fmt(hardware.memoryGiB, 1)} GiB\n- 운영체제·커널: ${line(hardware.os)} ${line(hardware.kernel)} · ${line(hardware.arch)}\n- 반복: 조합당 ${trials}회 중앙값 · 유휴 ${idleMs}ms · ${actionCount}회/동작 · 토큰 추정 ${line(tokenMethod)}\n- 실행 인자: ${line(JSON.stringify(metadata.argv))}`,
    table(['엔진 또는 도구', '버전', '실행 파일', '브라우저 인자'], [
      ...Object.entries(metadata.engines).map(([name, engine]) => [name, engine.version ?? `확인 못함: ${engine.error}`, engine.binary, JSON.stringify(engine.args)]),
      ...Object.entries(data.automationVersions ?? {}).map(([name, version]) => [name, version, '—', name === 'playwright' ? 'connectOverCDP' : 'npx --offline --no-install agent-browser --cdp']),
    ]),
    `메모리는 MiB입니다. Linux PSS는 프로세스의 smaps 합계입니다. 익명 전용은 익명 private 매핑(힙·스택 포함)의 Private_Clean + Private_Dirty이며, Dirty+Swap은 모든 매핑의 Private_Dirty + SwapPss입니다. 파일 매핑의 아직 기록되지 않은 페이지도 Dirty+Swap에 잡힐 수 있습니다. 파일 매핑의 COW 페이지는 익명 전용에 넣지 않습니다. macOS는 RSS만 표시합니다. 읽지 못한 메모리 표본은 JSON에 표시합니다.`,
    `Chrome은 백그라운드 업데이트를 끄고 같은 프로필을 예열한 뒤 잽니다. 본문 도달 시간은 별도 탐색에서 처음으로 본문 텍스트 ${data.bodyProbe.characters}자를 관측할 때까지입니다. 페이지 비교 배수는 본문을 검증한 경우에만 Chrome 값을 각 엔진의 값으로 나눕니다. 0 또는 미확인은 배수를 내지 않습니다.`,
  ];
  const renderers = [...new Set(results.flatMap(row => row.trials.map(trial => trial.gpuRenderer)).filter(Boolean))];
  if (renderers.length) parts.push(`Chrome GPU: ${renderers.map(line).join(', ')}.`);
  parts.push('## 사이트별 성능', table(['사이트', '엔진', '본문 검증', `${memory}`, '익명 전용', 'Dirty+Swap', '탐색 CPU(s)', '유휴 CPU(s)', '열기(ms)', '본문(ms)',
    'Chrome ÷ 엔진: 메모리 / 익명 전용 / Dirty+Swap / CPU / 본문'], results.map(row => [
    row.url, row.engine, resultText(row), ...memoryFields(row.page), fmt(row.pageCpuSeconds), fmt(row.idleCpuSeconds),
    fmt(row.openMs, 0), fmt(row.bodyMs, 0), factors(row.versusChrome, ['memory', 'anonymous', 'dirtyAndSwap', 'cpu', 'body']),
  ])));
  parts.push('## 다중 탭', `탭당 증가는 첫 탭에서 전체 탭까지의 증가량을 추가 탭 수로 나눕니다.`,
    table(['엔진', '탭', '본문 검증', memory, '익명 전용', 'Dirty+Swap', '탭당 메모리', '탭당 익명 전용', '탭당 Dirty+Swap',
      'Chrome ÷ 엔진: 메모리 / 익명 전용 / Dirty+Swap'], tabs.map(row => [
      row.engine, row.urls.length, resultText(row), ...memoryFields(row.last), fmt(row.perAddedTabMiB), fmt(row.perAddedAnonPrivateMiB),
      fmt(row.perAddedDirtyAndSwapMiB), factors(row.versusChrome, ['memory', 'anonymous', 'dirtyAndSwap']),
    ])));
  const workloads = Object.assign({}, ...workflows.filter(row => !row.error));
  const reference = workloads.mote;
  parts.push('## 조작 왕복과 Todo 전체 출력', 'CLI 실행 비용은 mote와 agent-browser에 포함됩니다. Playwright는 연결된 SDK 측정입니다. Todo는 열기·입력·추가·완료·삭제의 응답과 필요한 스냅숏을 합칩니다.',
    table(['도구', '클릭(ms)', '입력(ms)', 'Todo 글자 / 토큰', '도구 ÷ mote: 클릭 / 입력 / 토큰'], tools.map(name => {
      const tool = workloads[name];
      const failure = workflows.find(row => row.engine === (name === 'mote' ? 'mote' : 'chrome'))?.error;
      return [name, fmt(tool?.actions.clickMs), fmt(tool?.actions.fillMs), failure ? `실패: ${failure.split('\n')[0]}` : size(tool?.todo.total),
        [ratio(tool?.actions.clickMs, reference?.actions.clickMs), ratio(tool?.actions.fillMs, reference?.actions.fillMs),
          ratio(tool?.todo.total.tokens, reference?.todo.total.tokens)].map(times).join(' / ')];
    })));
  const initial = new Map();
  for (const row of results) if (row.validation?.state === 'verified' && row.outputs) {
    if (!initial.has(row.url)) initial.set(row.url, {});
    Object.assign(initial.get(row.url), row.outputs);
  }
  parts.push('## 초기 스냅숏', table(['사이트', 'mote 글자 / 토큰', 'Playwright 글자 / 토큰', 'agent-browser 글자 / 토큰', '도구 ÷ mote: Playwright / agent-browser 토큰'],
    [...initial].map(([url, output]) => [url, ...tools.map(name => size(output[name])),
      [ratio(output.playwright?.tokens, output.mote?.tokens), ratio(output['agent-browser']?.tokens, output.mote?.tokens)].map(times).join(' / ')])));
  return parts.join('\n\n') + '\n';
}
