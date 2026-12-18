import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

interface Event {
  at: number;
  hostTime: number;
}
interface Track {
  repeatRun: number;
  maxRepeatRun: number;
  repeats: number;
  step: number;
  lastPts: number;
  lastObservation: { pts: number; x: number };
  steps: Set<number>;
  positionsAtDisplayTime: Map<number, number>;
  maxActiveGap: number;
  gaps: number[];
  latency: number[];
}
interface Totals {
  displayHz: number;
  minInterval: number;
  maxInterval: number;
  maxRepeatRun: number;
  repeats: number;
  shown: number;
  submitted: number;
  seconds: number;
  refreshes: number;
  gaps: number[];
  latency: number[];
  maxActiveGap: number;
  maxFinalLatency: number;
}

function rows(path: string) {
  return readFileSync(path, 'utf8')
    .trim()
    .split('\n')
    .slice(1)
    .map((line) => line.split(','));
}
function percentile(values: number[], p: number) {
  return values.toSorted((a, b) => a - b)[Math.ceil(values.length * p) - 1];
}

function readTracks(
  path: string,
  inputs: Map<string, Event[]>,
  first: number,
  width: number,
  compareStreams: boolean,
) {
  const tracks = new Map<string, Track>();
  for (const [round, host, expanded, at, ...marks] of rows(path)) {
    const trial = [round, host, expanded].join(',');
    const events = inputs.get(trial);
    const last = events?.at(-1);
    if (!events || !last) throw new Error('Missing input in ' + trial);
    const pts = Number(at);
    if (pts < Number(events[0]?.hostTime)) continue;
    marks.slice(0, 3).forEach((mark, index) => {
      const x = Number(mark) - first;
      const key = trial + ',' + index;
      const previous = tracks.get(key);
      if (previous && pts <= previous.lastObservation.pts) return;
      if (x < 0 || x >= width) {
        if (previous) {
          previous.lastObservation = { pts, x };
          previous.repeatRun = 0;
        }
        return;
      }
      const track: Track = previous ?? {
        step: -1,
        repeatRun: 0,
        maxRepeatRun: 0,
        repeats: 0,
        lastPts: 0,
        lastObservation: { pts, x },
        steps: new Set<number>(),
        positionsAtDisplayTime: new Map<number, number>(),
        maxActiveGap: 0,
        gaps: [],
        latency: [],
      };
      const sameMark = track.lastObservation.x === x;
      track.lastObservation = { pts, x };
      if (compareStreams && pts <= last.hostTime && pts >= Number(events[x]?.hostTime))
        track.positionsAtDisplayTime.set(pts, x);
      // A sweep repeats each x. Only a position already delivered at display time can be visible.
      if (track.step >= 0 && track.step % width === x) {
        // The observer remains active while the final position settles.
        if (track.step < events.length - 1 && sameMark) {
          track.repeats++;
          const nextInput = events[track.step + 1];
          const nextSweep = events[track.step + width];
          const pending = nextInput && nextInput.hostTime <= pts;
          // A whole sweep can return to the same coordinate between observations.
          track.repeatRun =
            pending && !(nextSweep && nextSweep.hostTime <= pts) ? track.repeatRun + 1 : 0;
          track.maxRepeatRun = Math.max(track.maxRepeatRun, track.repeatRun);
        }
        return;
      }
      let step = x;
      for (let next = x + width; next < events.length; next += width) {
        if (Number(events[next]?.hostTime) > pts) break;
        step = next;
      }
      if (step <= track.step || step >= events.length || Number(events[step]?.hostTime) > pts)
        return;
      if (track.steps.size) {
        const gap = 1000 * (pts - track.lastPts);
        track.gaps.push(gap);
        if (pts <= last.hostTime) track.maxActiveGap = Math.max(track.maxActiveGap, gap);
      }
      const age = 1000 * (pts - Number(events[step]?.hostTime));
      if (Number.isFinite(age)) track.latency.push(age);
      track.repeatRun = 0;
      track.step = step;
      track.lastPts = pts;
      track.steps.add(step);
      tracks.set(key, track);
    });
  }
  return tracks;
}

/** Count one new optical position per component. Repeated captures of that position do not count. */
export function reportHud(directories: string[], output: string, compareStreams = false) {
  const totals = new Map<string, Totals>();
  const replay = [
    'directory,round,host,expanded,host_idle_pct,input_gap_p95_ms,input_gap_max_ms,input_gaps_over_refresh',
  ];
  const comparison = [
    'directory,round,host,expanded,component,window_only,display_only,both,seconds,same_time_frames,same_time_different_position',
  ];
  for (const [directoryIndex, dir] of directories.entries()) {
    const cpuFile = join(dir, 'host-cpu.csv');
    const idle = new Map<string, string | undefined>();
    if (existsSync(cpuFile))
      for (const [round, host, expanded, pct] of rows(cpuFile))
        idle.set([round, host, expanded].join(','), pct);
    const metadata = join(dir, 'trace.csv');
    // The original comparison stored a single 120-position sweep at 120 Hz.
    const [
      displayHz = NaN,
      inputHz = NaN,
      width = NaN,
      passes = NaN,
      first = NaN,
      minInterval = NaN,
      maxInterval = NaN,
    ] = existsSync(metadata) ? (rows(metadata)[0] ?? []).map(Number) : [NaN, 120, 120, 1, 16];
    if (!(inputHz > 0 && width > 0 && passes > 0))
      throw new Error('Invalid pointer trace in ' + dir);
    // NSScreen reports equal intervals for a fixed mode. Older traces omit both.
    const fixedHz = minInterval > 0 && minInterval === maxInterval ? 1 / minInterval : NaN;
    const inputs = new Map<string, Event[]>();
    for (const [round, host, expanded, step, , at, hostTime, x] of rows(join(dir, 'input.csv'))) {
      const key = [round, host, expanded].join(',');
      const events = inputs.get(key) ?? [];
      if (
        Number(step) !== events.length ||
        (x !== undefined && Number(x) !== first + (events.length % width))
      )
        throw new Error('Discontinuous input in ' + key);
      events.push({ at: Number(at), hostTime: Number(hostTime) });
      inputs.set(key, events);
    }
    const tracks = readTracks(join(dir, 'presented.csv'), inputs, first, width, compareStreams);
    const witness = compareStreams
      ? readTracks(join(dir, 'display-witness.csv'), inputs, first, width, true)
      : undefined;
    for (const [trial, events] of inputs) {
      const last = events.at(-1);
      if (!last || events.length !== width * passes)
        throw new Error('Incomplete pointer trace in ' + trial);
      const [, host, expanded] = trial.split(',');
      const gaps = events
        .slice(1)
        .map((event, i) => (event.hostTime - Number(events[i]?.hostTime)) * 1000);
      replay.push(
        [
          directoryIndex,
          trial,
          idle.get(trial),
          gaps.length ? percentile(gaps, 0.95)?.toFixed(3) : '',
          gaps.length ? Math.max(...gaps).toFixed(3) : '',
          fixedHz > 0 ? gaps.filter((ms) => ms > 1000 / fixedHz).length : '',
        ].join(','),
      );
      const seconds = (last.at - Number(events[0]?.at)) / 1000 + 1 / inputHz;
      const components =
        host === 'quick'
          ? ['halo']
          : expanded === 'true'
            ? ['halo', 'hud', 'loupe']
            : ['halo', 'hud'];
      components.forEach((component, index) => {
        const track = tracks.get(trial + ',' + index);
        if (!track || track.step !== events.length - 1)
          throw new Error('Missing final position for ' + trial + ' ' + component);
        const key = [host, expanded, component].join(',');
        const total = totals.get(key) ?? {
          displayHz,
          minInterval,
          maxInterval,
          maxRepeatRun: 0,
          shown: 0,
          repeats: 0,
          submitted: 0,
          seconds: 0,
          refreshes: 0,
          gaps: [],
          latency: [],
          maxActiveGap: 0,
          maxFinalLatency: 0,
        };
        if (witness) {
          const other = witness.get(trial + ',' + index);
          if (!other || other.step !== events.length - 1)
            throw new Error(
              'Missing final display witness position for ' + trial + ' ' + component,
            );
          const both = track.steps.intersection(other.steps).size;
          let sharedTimes = 0;
          let differentPositions = 0;
          for (const [timestamp, position] of track.positionsAtDisplayTime) {
            const otherPosition = other.positionsAtDisplayTime.get(timestamp);
            if (otherPosition === undefined) continue;
            sharedTimes++;
            if (position !== otherPosition) differentPositions++;
          }
          comparison.push(
            [
              directoryIndex,
              trial,
              component,
              track.steps.size - both,
              other.steps.size - both,
              both,
              seconds,
              sharedTimes,
              differentPositions,
            ].join(','),
          );
        }
        if (
          !Object.is(total.displayHz, displayHz) ||
          !Object.is(total.minInterval, minInterval) ||
          !Object.is(total.maxInterval, maxInterval)
        )
          throw new Error('Mixed display modes for ' + key + '. Report them separately.');
        total.maxRepeatRun = Math.max(total.maxRepeatRun, track.maxRepeatRun);
        total.shown += track.steps.size;
        total.repeats += track.repeats;
        total.submitted += events.length;
        // Each sweep begins with an anchor. Only the intervals between
        // visible positions measure cadence. Do not count the anchor as an extra refresh.
        const span = track.gaps.reduce((sum, gap) => sum + gap, 0) / 1000;
        total.seconds += span;
        total.refreshes += Math.round(span * fixedHz);
        total.gaps.push(...track.gaps);
        total.latency.push(...track.latency);
        total.maxActiveGap = Math.max(total.maxActiveGap, track.maxActiveGap);
        total.maxFinalLatency = Math.max(
          total.maxFinalLatency,
          1000 * (track.lastPts - last.hostTime),
        );
        totals.set(key, total);
      });
    }
  }
  const checks = [
    'host,expanded,component,display_hz,min_fps,max_consecutive_repeats,status,reason',
  ];
  const passed = new Set<string>();
  const lines = [
    'host,expanded,component,shown,submitted,fps,missed_refresh_pct,p95_gap_ms,max_gap_ms,p95_input_to_pixel_ms,max_active_gap_ms,max_final_input_to_pixel_ms,repeated_complete',
  ];
  for (const [key, row] of totals) {
    const fps = row.gaps.length / row.seconds;
    const latency = percentile(row.latency, 0.95);
    const gap = Math.max(...row.gaps);
    const fixed = row.minInterval > 0 && row.minInterval === row.maxInterval;
    const targetHz = fixed ? 1 / row.minInterval : row.displayHz;
    const minFps = targetHz * 0.98;
    const reasons = [];
    // Discard floating-point noise at the thresholds before formatting the report.
    const belowTarget = Number((fps - minFps).toFixed(6)) < 0;
    if (belowTarget && fixed) reasons.push('fps');
    if (latency !== undefined && Number(latency.toFixed(6)) >= 10) reasons.push('latency');
    if (row.maxRepeatRun >= 2) reasons.push('repeats');
    let status = reasons.length ? 'fail' : 'pass';
    if (!(row.displayHz > 0) || !Number.isFinite(fps) || latency === undefined) {
      if (status === 'pass') status = 'review';
      reasons.push('insufficient-data');
    } else if (!fixed && belowTarget) {
      if (status === 'pass') status = 'review';
      reasons.push('refresh-opportunities-unknown');
    } else if (fixed && Math.round((gap * targetHz) / 1000) >= 3 && row.maxRepeatRun < 2) {
      // An observation gap can also mean that the recorder missed a frame.
      if (status === 'pass') status = 'review';
      reasons.push('gap');
    }
    if (status === 'pass') passed.add(key);
    checks.push(
      [
        key,
        row.displayHz || '',
        row.displayHz > 0 ? minFps.toFixed(2) : '',
        row.maxRepeatRun,
        status,
        reasons.join('+'),
      ].join(','),
    );
    const missed =
      row.refreshes > 0 ? Math.max(0, 100 * (1 - row.gaps.length / row.refreshes)) : NaN;
    lines.push(
      [
        key,
        row.shown,
        row.submitted,
        Number.isFinite(fps) ? fps.toFixed(1) : '',
        Number.isFinite(missed) ? missed.toFixed(1) : '',
        percentile(row.gaps, 0.95)?.toFixed(2),
        row.gaps.length ? gap.toFixed(2) : '',
        latency?.toFixed(2),
        row.maxActiveGap.toFixed(2),
        row.maxFinalLatency.toFixed(2),
        row.repeats,
      ].join(','),
    );
  }
  if (compareStreams)
    writeFileSync(join(output, 'observer-comparison.csv'), comparison.join('\n') + '\n');
  writeFileSync(join(output, 'motion.csv'), lines.join('\n') + '\n');
  writeFileSync(join(output, 'replay-load.csv'), replay.join('\n') + '\n');
  writeFileSync(join(output, 'acceptance.csv'), checks.join('\n') + '\n');
  console.log(lines.join('\n'));
  console.log(checks.join('\n'));
  return passed;
}
