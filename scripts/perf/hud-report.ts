import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

interface Event {
	at: number;
	hostTime: number;
}
interface Track {
	step: number;
	lastPts: number;
	steps: Set<number>;
	positionsAtDisplayTime?: Map<number, number>;
	maxActiveGap: number;
	gaps: number[];
	latency: number[];
}
interface Totals {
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
		if (!events?.length) throw new Error('Missing input in ' + trial);
		const pts = Number(at);
		if (pts < Number(events[0]?.hostTime)) continue;
		marks.slice(0, 3).forEach((mark, index) => {
			const x = Number(mark) - first;
			if (x < 0 || x >= width) return;
			const key = trial + ',' + index;
			const track: Track = tracks.get(key) ?? {
				step: -1,
				lastPts: 0,
				steps: new Set<number>(),
				...(compareStreams && { positionsAtDisplayTime: new Map<number, number>() }),
				maxActiveGap: 0,
				gaps: [],
				latency: [],
			};
			if (
				track.positionsAtDisplayTime &&
				pts <= events[events.length - 1]!.hostTime &&
				pts >= Number(events[x]?.hostTime)
			)
				track.positionsAtDisplayTime.set(pts, x);
			// A sweep repeats each x. Only a position already delivered at display time can be visible.
			if (track.step >= 0 && track.step % width === x) return;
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
				if (pts <= events[events.length - 1]!.hostTime)
					track.maxActiveGap = Math.max(track.maxActiveGap, gap);
			}
			const age = 1000 * (pts - Number(events[step]?.hostTime));
			if (Number.isFinite(age)) track.latency.push(age);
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
	const comparison = [
		'directory,round,host,expanded,component,window_only,display_only,both,seconds,same_time_frames,same_time_different_position',
	];
	for (const [directoryIndex, dir] of directories.entries()) {
		const metadata = join(dir, 'trace.csv');
		// The original comparison stored a single 120-position sweep at 120 Hz.
		const [displayHz = NaN, inputHz = NaN, width = NaN, passes = NaN, first = NaN] = existsSync(
			metadata,
		)
			? (rows(metadata)[0] ?? []).map(Number)
			: [NaN, 120, 120, 1, 16];
		if (!(inputHz > 0 && width > 0 && passes > 0))
			throw new Error('Invalid pointer trace in ' + dir);
		const inputs = new Map<string, Event[]>();
		for (const [round, host, expanded, step, , at, hostTime, x] of rows(
			join(dir, 'input.csv'),
		)) {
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
			if (events.length !== width * passes)
				throw new Error('Incomplete pointer trace in ' + trial);
			const [, host, expanded] = trial.split(',');
			const seconds =
				(Number(events.at(-1)?.at) - Number(events[0]?.at)) / 1000 + 1 / inputHz;
			const components = expanded === 'true' ? ['halo', 'hud', 'loupe'] : ['halo', 'hud'];
			components.forEach((component, index) => {
				const track = tracks.get(trial + ',' + index);
				if (!track || track.step !== events.length - 1)
					throw new Error('Missing final position for ' + trial + ' ' + component);
				const key = [host, expanded, component].join(',');
				const total = totals.get(key) ?? {
					shown: 0,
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
					for (const [timestamp, position] of track.positionsAtDisplayTime!) {
						const otherPosition = other.positionsAtDisplayTime!.get(timestamp);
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
				total.shown += track.steps.size;
				total.submitted += events.length;
				total.seconds += seconds;
				total.refreshes += seconds * displayHz;
				total.gaps.push(...track.gaps);
				total.latency.push(...track.latency);
				total.maxActiveGap = Math.max(total.maxActiveGap, track.maxActiveGap);
				total.maxFinalLatency = Math.max(
					total.maxFinalLatency,
					1000 * (track.lastPts - events[events.length - 1]!.hostTime),
				);
				totals.set(key, total);
			});
		}
	}
	const lines = [
		'host,expanded,component,shown,submitted,fps,missed_refresh_pct,p95_gap_ms,max_gap_ms,p95_input_to_pixel_ms,max_active_gap_ms,max_final_input_to_pixel_ms',
	];
	for (const [key, row] of totals) {
		const missed = Math.max(0, 100 * (1 - row.shown / row.refreshes));
		lines.push(
			[
				key,
				row.shown,
				row.submitted,
				(row.shown / row.seconds).toFixed(1),
				Number.isFinite(missed) ? missed.toFixed(1) : '',
				percentile(row.gaps, 0.95)?.toFixed(2),
				Math.max(...row.gaps).toFixed(2),
				percentile(row.latency, 0.95)?.toFixed(2),
				row.maxActiveGap.toFixed(2),
				row.maxFinalLatency.toFixed(2),
			].join(','),
		);
	}
	if (compareStreams)
		writeFileSync(join(output, 'observer-comparison.csv'), comparison.join('\n') + '\n');
	writeFileSync(join(output, 'motion.csv'), lines.join('\n') + '\n');
	console.log(lines.join('\n'));
}
