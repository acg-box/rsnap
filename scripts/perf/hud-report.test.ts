import assert from 'node:assert/strict';
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { reportHud } from './hud-report.ts';

const quick = (s: string) => s.replace(',rust,', ',quick,');
const frame = (step: number, index: number) =>
  [
    0,
    'rust',
    false,
    100 + step / 4 + 0.01 + index * 0.001,
    16 + (step % 4),
    16 + (step % 4),
    -1,
  ].join(',');

await test('counts new pixels across sweep boundaries and rejects an incomplete trace', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'rsnap-motion-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const write = (name: string, rows: string[]) => writeFileSync(join(dir, name), rows.join('\n'));
  write('trace.csv', [
    'display_hz,input_hz,positions,passes,first_x,min_refresh_interval_s,max_refresh_interval_s',
    '2,4,4,2,16,0.5,0.5',
  ]);
  write('input.csv', [
    'round,host,expanded,step,handler_us,input_ms,host_seconds,x',
    ...Array.from({ length: 8 }, (_, i) =>
      [0, 'rust', false, i, 0, 250 * i, 100 + i / 4, 16 + (i % 4)].join(','),
    ),
  ]);
  const header = 'round,host,expanded,display_time,halo_x,hud_x,loupe_x';
  const frames = [header, ...[0, 2, 2, 4, 7].map(frame)];
  write('presented.csv', frames);
  write('host-cpu.csv', ['round,host,expanded,host_idle_pct', '0,rust,false,42.00']);
  reportHud([dir], dir);
  assert.match(
    readFileSync(join(dir, 'replay-load.csv'), 'utf8'),
    /0,0,rust,false,42.00,250.000,250.000,0/,
  );
  assert.match(readFileSync(join(dir, 'motion.csv'), 'utf8'), /halo,4,8,1\.7,25\.0,/);
  const motion = readFileSync(join(dir, 'motion.csv'), 'utf8')
    .split('\n')
    .find((row) => row.includes(',halo,'));
  assert.deepEqual(motion?.split(',').slice(-3), ['502.00', '14.00', '1']);
  write('display-witness.csv', [header, frame(2, 1), '0,rust,false,101.26,17,17,-1', frame(7, 4)]);
  reportHud([dir], dir, true);
  assert.match(readFileSync(join(dir, 'observer-comparison.csv'), 'utf8'), /halo,2,1,2,2/);
  write('display-witness.csv', [
    header,
    '0,rust,false,100.0101,16,16,-1',
    frame(2, 1).replace(',18,18,-1', ',17,17,-1'),
    frame(2, 2),
    frame(7, 4),
  ]);
  reportHud([dir], dir, true);
  const halo = readFileSync(join(dir, 'observer-comparison.csv'), 'utf8')
    .split('\n')
    .find((row) => row.includes(',halo,'));
  // The second exact match repeats a position. The terminal observation follows the input interval.
  assert.deepEqual(halo?.split(',').slice(-2), ['2', '1']);
  write('presented.csv', frames.slice(0, -1));
  assert.throws(() => reportHud([dir], dir), /Missing final position/);

  // Quick Screenshot has a halo but no HUD or loupe.
  write('input.csv', readFileSync(join(dir, 'input.csv'), 'utf8').split('\n').map(quick));
  write(
    'presented.csv',
    [...frames, frame(7, 5)].map((row) => quick(row).replace(/,\d+,-1$/, ',-1,-1')),
  );
  reportHud([dir], dir);
  const result = readFileSync(join(dir, 'motion.csv'), 'utf8').trim().split('\n');
  assert.equal(result.length, 2);
  assert.equal(result[1]?.split(',').at(-1), '1');
  assert.match(result[1] ?? '', /^quick,false,halo,4,8,/);
});

await test('checks cadence, latency and consecutive repeats separately', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'rsnap-check-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const check = (
    hz: number,
    delay: number,
    missing: number[],
    repeats = false,
    slowHz: number | null = hz,
    duplicateRows = false,
  ) => {
    const input = ['round,host,expanded,step,handler_us,input_ms,host_seconds,x'];
    const frames = ['round,host,expanded,display_time,halo_x,hud_x,loupe_x'];
    let x = 0;
    for (let step = 0; step <= 100; step++) {
      const time = step / hz;
      input.push([0, 'quick', false, step, 0, time * 1000, time, step].join(','));
      if (!missing.includes(step)) x = step;
      else if (!repeats) continue;
      const row = [0, 'quick', false, time + delay / 1000, x, -1, -1].join(',');
      frames.push(row);
      if (duplicateRows && missing.includes(step)) frames.push(row);
    }
    writeFileSync(
      join(dir, 'trace.csv'),
      'display_hz,input_hz,positions,passes,first_x' +
        (slowHz === null ? '' : ',min_refresh_interval_s,max_refresh_interval_s') +
        '\n' +
        [hz, hz, 101, 1, 0, ...(slowHz === null ? [] : [1 / hz, 1 / slowHz])].join(','),
    );
    writeFileSync(join(dir, 'input.csv'), input.join('\n'));
    writeFileSync(join(dir, 'presented.csv'), frames.join('\n'));
    const passed = reportHud([dir], dir);
    const result = readFileSync(join(dir, 'acceptance.csv'), 'utf8').trim().split('\n')[1] ?? '';
    assert.equal(passed.has('quick,false,halo'), result.includes(',pass,'));
    return result;
  };
  assert.match(check(165, 7, [25, 75], true), /,161.70,1,pass,$/);
  assert.match(check(240, 5, [25, 50, 75]), /,235.20,0,fail,fps$/);
  assert.match(check(165, 10, []), /,fail,latency$/);
  assert.match(check(165, 7, [25, 26], true), /,2,fail,repeats$/);
  assert.match(check(165, 7, [25, 26]), /,0,review,gap$/);
  const skipped = Array.from({ length: 50 }, (_, i) => 2 * i + 1);
  assert.match(check(165, 7, skipped, false, 48), /,0,review,refresh-opportunities-unknown$/);
  const motion = () =>
    readFileSync(join(dir, 'motion.csv'), 'utf8').trim().split('\n')[1]?.split(',');
  assert.equal(motion()?.[5], '82.5');
  assert.equal(motion()?.[6], '');
  assert.equal(motion()?.[9], '7.00');
  assert.match(check(165, 7, [25, 26], true, 48), /,2,fail,repeats/);
  assert.match(check(165, 7, [25], true, 48, true), /,1,pass,$/);
  assert.match(check(165, 11, skipped, false, 48), /,fail,latency/);

  // A five-column trace records only the nominal rate.
  assert.match(check(165, 7, skipped, false, null), /,review,refresh-opportunities-unknown$/);
  assert.equal(motion()?.[6], '');
  const legacy = mkdtempSync(join(tmpdir(), 'rsnap-legacy-mode-'));
  t.after(() => rmSync(legacy, { recursive: true, force: true }));
  cpSync(dir, legacy, { recursive: true });
  check(165, 7, [], false, 48);
  assert.throws(() => reportHud([dir, legacy], dir), /Mixed display modes/);
  cpSync(dir, legacy, { recursive: true });
  check(165, 7, []);
  assert.throws(() => reportHud([dir, legacy], dir), /Mixed display modes/);
  check(120, 7, []);
  assert.throws(() => reportHud([dir, legacy], dir), /Mixed display modes/);
});
