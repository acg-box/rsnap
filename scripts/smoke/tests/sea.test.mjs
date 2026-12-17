import assert from 'node:assert/strict';
import test from 'node:test';
import { sampleSea, waveCount } from '../../../site/sea.js';

test('The hull rises and pitches with waves that pass from bow to stern', () => {
	const waves = new Float32Array(waveCount * 4);
	const hull = new Float32Array(3);

	// Read the unmodified surface along the keel from the GPU parameters.
	function height(z) {
		let sum = 0;
		for (let i = 0; i < waves.length; i += 4) {
			sum += waves[i + 2] * Math.cos(waves[i + 1] * z + waves[i + 3]);
		}
		return sum;
	}

	let phaseTravel = 0;
	let climbed = false;
	let descended = false;
	let lastPitch = 0;
	let lastStep = 0;
	for (let frame = 0; frame <= 30 * 60; frame++) {
		const previousPhase = waves[3];
		sampleSea(frame / 60, waves, hull);
		if (frame > 0) {
			// Use the signed phase difference across the texture wrap.
			const delta = previousPhase - waves[3];
			const advance = Math.atan2(Math.sin(delta), Math.cos(delta));
			phaseTravel += advance;
			assert.ok(advance / waves[1] > 0, 'The dominant crest must move aft');
		}
		const [heave, , pitch] = hull;
		const bow = height(-0.18);
		const stern = height(0.18);

		assert.ok(Math.abs(heave - height(0)) < 0.05, 'Hull must follow the water level');
		if (Math.abs(bow - stern) > 0.06) {
			assert.ok(pitch * (stern - bow) > 0, 'Higher water must lift that end of the boat');
		}
		climbed ||= pitch < -0.1;
		descended ||= pitch > 0.1;
		const step = pitch - lastPitch;
		if (frame > 1) assert.ok(Math.abs(step - lastStep) < 0.003, 'Pitch changed abruptly');
		lastStep = step;
		lastPitch = pitch;
	}
	const secondsPerCrest = 30 * 2 * Math.PI / phaseTravel;
	assert.ok(secondsPerCrest > 4 && secondsPerCrest < 5, 'Keep a steady cruising pace');
	assert.ok(climbed && descended);
});
