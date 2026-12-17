// The waterline is y = 0. Bow faces -Z. All colors are display RGB.
export function boatMesh() {
	const mesh = [];
	const { sin, cos, PI } = Math;
	const mix = (a, b, t) => a.map((v, i) => v + t * (b[i] - v));
	const white = [1, .965, .86], blue = [.12, .22, .32], gold = [1, .72, .39];
	const steel = [.49, .55, .59], rope = [.71, .61, .49];

	// Each sample returns a position and the color at that point.
	function strip(n, sample) {
		let [a, b] = sample(0);
		for (let i = 1; i <= n; i++) {
			const [c, d] = sample(i / n);
			mesh.push(...a, ...b, ...c, ...c, ...b, ...d);
			a = c;
			b = d;
		}
	}

	function rod(a, b, radius, color, shade = color) {
		const axis = b.map((v, i) => v - a[i]);
		const len = Math.hypot(...axis);
		const [x, y, z] = axis.map(v => v / len);
		const h = Math.hypot(x, z);
		const u = h ? [z / h, 0, -x / h] : [1, 0, 0];
		const v = [y * u[2], z * u[0] - x * u[2], -y * u[0]];
		strip(6, t => {
			const angle = t * 2 * PI;
			const offset = u.map((f, i) => radius * (f * cos(angle) + v[i] * sin(angle)));
			const tint = mix(color, shade, .5 + .5 * cos(angle));
			return [a, b].map(p => [...p.map((f, i) => f + offset[i]), ...tint]);
		});
	}

	// Hull sections from stem to transom, including a narrow gold boot stripe.
	function hull(t, side, y, color) {
		const sheer = .045 + .014 * (2 * t - 1) ** 2;
		const beam = .071 * sin(t * 2.43);
		return [beam * side, y * sheer, (t - .5) * (.423 + .037 * y), ...color];
	}
	const chines = [
		[.57, -.52, [.025, .065, .115]], [.84, .12, [.06, .18, .28]],
		[.89, .26, [.045, .12, .22]], [.9, .27, gold], [.91, .34, gold],
		[.92, .35, [.05, .14, .24]], [.99, .78, [.085, .215, .36]],
		[1, .8, [.59, .73, .84]], [1, .95, white], [.98, 1, gold],
	];
	for (let i = 1; i < chines.length; i++) {
		const band = chines.slice(i - 1, i + 1);
		for (const side of [-1, 1]) {
			strip(20, t => band.map(([w, y, c]) => hull(t, side * w, y, c)));
		}
		strip(1, t => band.map(([w, y, c]) => hull(1, (2 * t - 1) * w, y, c)));
	}
	for (let i = -7; i < 7; i++) {
		const teak = i % 2 ? [.72, .39, .19] : [.83, .51, .27];
		const tint = i === -7 || i === 6 ? white : teak;
		strip(20, t => [i, i + 1].map(k => hull(t, .98 * k / 7, 1, tint)));
	}

	// Rounded coachroof, wraparound windows, skylight and recessed cockpit.
	function fitting(z, length, levels) {
		const ring = ([w, y, c], t) => {
			const a = t * PI * 2;
			const round = v => Math.sign(v) * Math.sqrt(Math.abs(v));
			return [w * round(cos(a)), y, z + length * w / levels[0][0] * round(sin(a)), ...c];
		};
		for (let i = 1; i < levels.length; i++) {
			strip(16, t => [ring(levels[i - 1], t), ring(levels[i], t)]);
		}
	}
	fitting(-.014, .094, [
		[.044, .044, steel], [.043, .058, white], [.042, .059, blue],
		[.038, .069, [.16, .33, .42]], [.037, .07, white], [.032, .075, white], [0, .078, white],
	]);
	fitting(-.07, .018, [[.019, .074, blue], [.016, .079, blue], [0, .079, steel]]);
	fitting(.14, .067, [
		[.042, .045, blue], [.041, .061, white], [.034, .062, white],
		[.03, .061, gold], [.027, .058, [.32, .16, .09]], [0, .058, [.45, .21, .12]],
	]);

	const heel = [0, .075, -.04], head = [0, .51, -.022];
	const tack = [0, .113, -.038], clew = [-.044, .117, .17];
	const bow = [0, .059, -.225];
	rod(heel, head, .0045, white, blue);
	rod(tack, clew, .0055, gold, blue);
	rod(head, bow, .002, rope, steel);
	rod(head, [0, .059, .219], .002, steel, blue);
	rod(clew, [0, .06, .18], .002, rope);
	for (const side of [-1, 1]) {
		const spreader = [side * .043, .316, -.029];
		rod([0, .316, -.029], spreader, .002, white, steel);
		rod(head, spreader, .002, steel, rope);
		rod(spreader, [side * .061, .046, .018], .002, steel, rope);
		rod([side * .031, .064, .094], [side * .031, .064, .181], .004, gold, rope);
	}

	// Loft the cloth between tack, clew and head. Draft peaks forward of
	// mid-chord, and the upper panels twist away from the boom.
	function sail(a, b, top, panels, depth) {
		function cloth(u, v, seam) {
			const p = mix(mix(a, b, u), top, v);
			const billow = sin(PI * u) * (1 - .34 * u);
			p[0] -= (1 - v) * (depth * billow * (1 + .72 * v) + .037 * u * v);
			p[1] += .008 * billow * (1 - v);
			p[2] += .017 * u * sin(v * PI);
			const glow = .6 * billow + .18 * sin(PI * v) + .19 * (1 - u);
			let tint = mix([.88, .75, .63], [1, .993, .959], glow);
			tint = mix(tint, white, .48 * u ** 6);
			if (seam) tint = mix(tint, [.57, .39, .23], .49);
			return [...p, ...tint];
		}
		for (let i = 0; i < panels; i++) {
			const lo = i / panels, hi = (i + 1) / panels;
			const hem = lo + .0022 / (top[1] - a[1]);
			strip(12, u => [cloth(u, lo, true), cloth(u, hem, true)]);
			for (let j = 0; j < 3; j++) {
				strip(12, u => [j, j + 1].map(k => cloth(u, hem + (hi - hem) * k / 3, false)));
			}
		}
	}
	sail([0, .12, -.034], [-.044, .124, .167], [0, .495, -.017], 8, .045);
	sail([0, .069, -.217], [-.008, .107, -.078], [0, .45, -.052], 6, .032);
	return new Float32Array(mesh);
}
