import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { reportHud } from './hud-report.ts';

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
	write('trace.csv', ['display_hz,input_hz,positions,passes,first_x', '2,4,4,2,16']);
	write('input.csv', [
		'round,host,expanded,step,handler_us,input_ms,host_seconds,x',
		...Array.from({ length: 8 }, (_, i) =>
			[0, 'rust', false, i, 0, 250 * i, 100 + i / 4, 16 + (i % 4)].join(','),
		),
	]);
	const header = 'round,host,expanded,display_time,halo_x,hud_x,loupe_x';
	const frames = [header, ...[0, 2, 2, 4, 7].map(frame)];
	write('presented.csv', frames);
	reportHud([dir], dir);
	assert.match(readFileSync(join(dir, 'motion.csv'), 'utf8'), /halo,4,8,2\.0,0\.0,/);
	const motion = readFileSync(join(dir, 'motion.csv'), 'utf8')
		.split('\n')
		.find((row) => row.includes(',halo,'));
	assert.deepEqual(motion?.split(',').slice(-2), ['502.00', '14.00']);
	write('display-witness.csv', [
		header,
		frame(2, 1),
		'0,rust,false,101.26,17,17,-1',
		frame(7, 4),
	]);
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
});
