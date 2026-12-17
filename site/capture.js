import { boatMesh } from './boat.js';
import {
	waveCount, sampleSea, ocean, seaMesh, seaVertex, seaFragment,
	boatVertex, boatFragment, sprayVertex, sprayFragment,
} from './sea.js';

// Project three parallel panes and the point cloud through the same camera.
// Coordinates are in a 1200 x 900 view, with +z towards the viewer.
const camera = `
	uniform float time;
	uniform vec2 tilt;

	vec4 project(vec3 p) {
		float yaw = -0.50 + tilt.x * 0.1 + 0.035 * sin(time * 0.48);
		float pitch = 0.06 + tilt.y * 0.060;
		p.xz = mat2(cos(yaw), -sin(yaw), sin(yaw), cos(yaw)) * p.xz;
		p.yz = mat2(cos(pitch), sin(pitch), -sin(pitch), cos(pitch)) * p.yz;
		p.y += 0.085 * p.x + 8.0 * sin(time * 0.69);
		float w = 1.0 - p.z / 1140.0;
		return vec4(p.xy / vec2(600, 450) - vec2(0.14, 0.075) * w, 0, w);
	}
`;

const glassVertex = `
	out vec2 point;
	flat out float layer;

	void main() {
		layer = blend > 0.74 ? 0.0 : float(2 - gl_InstanceID);
		point = vec2((gl_VertexID & 1) * 2 - 1, (gl_VertexID & 2) - 1);
		point = point * vec2(470, 380) - vec2(0, 50);
		vec3 pane = vec3(point, 0) + layer * vec3(18, 59, -117);
		vec4 waterPlane = seaProject(vec3(point.x / 355.0, 0.114, -point.y / 184.0));
		gl_Position = mix(project(pane), waterPlane, smoothstep(0.01, 0.93, blend));
	}
`;

const glassFragment = `
	in vec2 point;
	uniform float blend;
	flat in float layer;
	uniform float time;
	uniform vec2 tilt;

	// Signed distance to a rounded rectangle, including the curved corners.
	float edge(vec2 p, vec2 size, float radius) {
		vec2 q = abs(p) - size + radius;
		return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
	}

	void main() {
		vec2 p = point;
		float d = edge(p, vec2(390, 216), 30.0);
		float aa = max(0.6, fwidth(d));
		float inside = 1.0 - smoothstep(-aa, aa, d);
		float angle = (p.x + p.y * 0.74) * 0.012 + layer * 0.75 + tilt.x;
		float shine = pow(0.5 + 0.5 * sin(angle + 0.42 * sin(time)), 6.0);
		vec3 ice = mix(vec3(0.44, 0.40, 1.0), vec3(0.09, 0.77, 1.0), 0.5 + 0.5 * cos(angle * 1.55));
		ice += shine * vec3(0.8, 0.73, 0.82);
		float rim = exp(-abs(d + 1.4) / (1.1 + aa * 0.28));
		float bevel = exp(-abs(d + 5.0) / 2.0);
		float falloff = exp(-abs(d) / 23.0) * (1.0 - smoothstep(35.0, 78.0, d));
		vec3 color = ice * (rim * 1.55 + bevel * 0.19 + falloff * (0.055 + 0.18 * shine + 0.12 * inside));
		float corner = exp(-length(abs(p) - vec2(379, 205)) / 26.0);
		color += vec3(0.36, 0.65, 1.0) * corner * (0.63 * inside + 1.09 * rim);
		color += vec3(0.04, 0.095, 0.21) * inside * (0.66 + 0.34 * sin(angle * 0.65));

		vec3 corners = vec3(0);
		if (layer == 0.0) {
			float scan = p.x - 310.0 * sin(time * 0.7 - 0.5) - tilt.x * 64.0;
			color += vec3(0.14, 0.42, 0.92) * inside * exp(-abs(scan) / 54.0)
				* (0.205 + 0.055 * cos(p.x * 1.5) + 0.7 * exp(-abs(d) / 13.0));

			// Restrict the inset stroke to four short, round-ended brackets.
			vec2 q = abs(p) - vec2(316, 145);
			float bracket = abs(edge(p, vec2(355, 184), 20.0 - 8.0 * blend));
			if (min(q.x, q.y) < 0.0) bracket = length(vec2(bracket, min(q.x, q.y)));
			corners += vec3(0.95, 1.0, 1.0) * (1.0 - smoothstep(4.0 + 1.5*blend - aa, 4.0 + 1.5*blend + aa, bracket));
			corners += vec3(0.4, 0.7, 1.0) * exp(-bracket / 11.0) * 0.83;
		}

		// The reflection diffuses with distance from the lower bevel.
		float gap = -p.y - 225.0;
		if (gap > 0.0) {
			float light = exp(-abs(abs(p.x) - 372.0) / (9.0 + gap * 0.28));
			float flare = exp(-abs(p.x + 86.0) / 98.0) + exp(-abs(p.x - 204.0) / 68.0);
			float fade = smoothstep(0.0, 10.0, gap) * exp(-gap / 60.0);
			fade *= (1.0 - smoothstep(390.0, 456.0, abs(p.x))) * (1.0 - smoothstep(105.0, 195.0, gap));
			color += vec3(0.21, 0.53, 1.0) * fade * (1.23 * light + 0.64 * flare + 0.1);
		}
		float strength = (1.0 - smoothstep(0.08, 0.73, blend + layer*0.09*blend)) / (1.0 + layer * 0.60);
		fragColor = vec4(color * strength + corners, inside * 0.79 * strength);
	}
`;

const waveVertex = `
	out vec3 light;
	uniform float halo;
	uniform vec2 grid;
	uniform float pointSize;

	float random(float seed) {
		return fract(sin(seed * 13.79) * 43758.5453);
	}

	void main() {
		// Sample a rippling surface by row, with a soft scatter at its ends.
		vec2 uv = vec2(gl_VertexID, gl_InstanceID) / grid;
		float u = uv.x * 2.0 - 1.0;
		float v = uv.y * 4.0 - 1.0;
		float seed = float(gl_InstanceID * 1024 + gl_VertexID);
		float loose = smoothstep(0.52, 0.90, abs(u));
		float x = u * 800.0 + 16.0 * sin(v * 4.0 + time * 0.52);
		float z = 142.0 * v + 26.0 * sin(x * 0.012 + time * 0.57);
		float phase = x * 0.009 - time * 0.53 + 1.6 * v;
		float y = 53.0 * sin(phase) + 26.0 * cos(phase * 1.6 - v * 3.5 + time * 0.32)
			+ 29.0 * sin(phase * 0.7 + v * 4.1) + 0.125 * x - 9.0;
		y += (random(seed + 0.4) - 0.5) * (0.12 + loose * 90.0);
		x += (random(seed + 0.7) - 0.5) * (0.2 + loose * 96.0);
		gl_Position = project(vec3(x, y, z));
		if (blend > 0.0) {
			vec2 sea = vec2(u, 1.0 - uv.y * 2.0);
			vec4 target = seaProject(vec3(sea.x, tide(sea), sea.y));
			gl_Position = mix(gl_Position, target, smoothstep(0.035, 0.76, blend));
		}
		float screenX = gl_Position.x / gl_Position.w;

		float fade = (1.0 - smoothstep(0.63, 0.985, abs(screenX))) * (1.0 - smoothstep(0.72, 1.0, abs(u)));
		float sparkle = pow(random(seed), 8.0);
		float bright = 0.5 + 0.5 * cos(phase - v * 2.1);
		float size = (1.9 + 0.30 * v + 0.62 * sparkle) * pointSize;
		gl_PointSize = max(1.0, size * (1.0 + 8.0 * halo) / gl_Position.w);
		vec3 blue = mix(vec3(0.015, 0.15, 1.0), vec3(0.015, 0.55, 1.0), bright);
		light = (blue + sparkle * 0.17) * fade * (0.50 + 0.45 * random(seed + 0.2));
		light *= mix(1.0, 0.096, halo);
		light *= 1.0 - smoothstep(0.42, 0.86, blend - u*0.09);
	}
`;

const waveFragment = `
	in vec3 light;
	void main() {
		vec2 p = gl_PointCoord * 2.0 - 1.0;
		fragColor = vec4(light * exp(-3.8 * dot(p, p)), 0.0);
	}
`;

function compile(gl, type, source) {
	const shader = gl.createShader(type);
	gl.shaderSource(shader, '#version 300 es\nprecision highp float;\n' + source);
	gl.compileShader(shader);
	if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader));
	return shader;
}

function createPass(gl, vertex, fragment, uniforms) {
	const program = gl.createProgram();
	gl.attachShader(program, compile(gl, gl.VERTEX_SHADER, camera + ocean + vertex));
	gl.attachShader(program, compile(gl, gl.FRAGMENT_SHADER, 'out vec4 fragColor;\n' + fragment));
	gl.linkProgram(program);
	if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
		throw new Error(gl.getProgramInfoLog(program));
	}
	const pass = { program };
	for (const name of ['time', 'tilt', 'blend', 'waves', 'hull', ...uniforms]) {
		pass[name] = gl.getUniformLocation(program, name);
	}
	return pass;
}

function geometry(gl, vertices, components, indices) {
	const vao = gl.createVertexArray();
	gl.bindVertexArray(vao);
	gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
	gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.STATIC_DRAW);
	gl.enableVertexAttribArray(0);
	gl.enableVertexAttribArray(1);
	gl.vertexAttribPointer(0, 3, gl.FLOAT, false, components*4, 0);
	gl.vertexAttribPointer(1, components-3, gl.FLOAT, false, components*4, 12);
	if (indices) {
		gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
		gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
	}
	gl.bindVertexArray(null);
	return () => {
		gl.bindVertexArray(vao);
		if (indices) gl.drawElements(gl.TRIANGLES, indices.length, gl.UNSIGNED_SHORT, 0);
		else gl.drawArrays(gl.TRIANGLES, 0, vertices.length / components);
		gl.bindVertexArray(null);
	};
}

function mount(canvas, gl, reduced, water) {
	const hero = canvas.closest('.hero');
	const glass = createPass(gl, glassVertex, glassFragment, []);
	const wave = createPass(gl, waveVertex, waveFragment, ['grid', 'pointSize', 'halo']);
	const sea = createPass(gl, seaVertex, seaFragment, []);
	const boat = createPass(gl, boatVertex, boatFragment, []);
	const spray = createPass(gl, sprayVertex, sprayFragment, ['size']);
	const [surface, triangles] = seaMesh();
	const drawSea = geometry(gl, surface, 4, triangles);
	const drawBoat = geometry(gl, boatMesh(), 6);
	gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
	gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, water);
	gl.generateMipmap(gl.TEXTURE_2D);
	gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.MIRRORED_REPEAT);
	gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.MIRRORED_REPEAT);

	let x = 0, y = 0, targetX = 0, targetY = 0;
	let visible = false;
	let frame = 0;
	let last = 0;
	let time = 0;
	let width = canvas.clientWidth;

	// Each scene holds for six seconds. Reverse the same transition on the way back.
	const hold = 6;
	const transition = 1.65;
	const halfCycle = hold + transition;
	const offset = location.hash === '#ocean' ? halfCycle : 0;
	let amount = 0;
	const waves = new Float32Array(waveCount * 4);
	const hull = new Float32Array(3);

	gl.enable(gl.BLEND);
	gl.clearColor(4 / 255, 7 / 255, 13 / 255, 1);

	function use(pass) {
		gl.useProgram(pass.program);
		gl.uniform1f(pass.time, time);
		gl.uniform1f(pass.blend, amount);
		gl.uniform2f(pass.tilt, x, y);
		if (pass.waves) gl.uniform4fv(pass.waves, waves);
		if (pass.hull) gl.uniform3f(pass.hull, hull[0], hull[1], hull[2]);
	}

	function draw(now) {
		// Resize immediately before drawing so we never display a cleared canvas.
		const pixels = Math.min(1800, Math.round(width * Math.max(1.5, devicePixelRatio)));
		if (canvas.width !== pixels) {
			canvas.width = pixels;
			canvas.height = Math.round(pixels * 0.75);
			gl.viewport(0, 0, pixels, canvas.height);
		}

		const dt = last ? Math.min(0.16, (now - last) / 1000) : 0;
		last = now;
		time += dt;
		const phase = (time + offset) % (2 * halfCycle);
		amount = Math.min(1, Math.max(0, (phase - hold) / transition));
		if (phase > halfCycle + hold) amount = (2 * halfCycle - phase) / transition;
		if (amount > 0) sampleSea(time, waves, hull);
		const follow = 1 - Math.exp(-7 * dt);
		x += (targetX - x) * follow;
		y += (targetY - y) * follow;

		gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
		if (amount > 0.20) {
			gl.enable(gl.DEPTH_TEST);
			gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
			use(sea);
			drawSea();
			if (amount > 0.48) {
				use(boat);
				drawBoat();
			}
			if (amount > 0.65) {
				use(spray);
				gl.uniform1f(spray.size, pixels / 1000);
				gl.depthMask(false);
				gl.drawArrays(gl.POINTS, 0, 12500);
				gl.depthMask(true);
			}
			gl.disable(gl.DEPTH_TEST);
		}
		use(glass);
		gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
		gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, amount > 0.74 ? 1 : 3);

		if (amount < 0.96) {
			use(wave);
			gl.blendFunc(gl.ONE, gl.ONE);
			const density = Math.min(1, Math.max(0.55, width / 1080));
			gl.uniform1f(wave.pointSize, pixels / (1200 * density));
			// The broad halos overlap. A quarter of the samples gives the same glow.
			for (const halo of [1, 0]) {
				const resolution = halo ? density / 2 : density;
				const columns = Math.round(320 * resolution);
				const rows = Math.round(112 * resolution);
				gl.uniform1f(wave.halo, halo);
				gl.uniform2f(wave.grid, columns, rows);
				gl.drawArraysInstanced(gl.POINTS, 0, columns, rows);
			}
		}
		if (!canvas.hasAttribute('data-rendered')) canvas.dataset.rendered = '';
		frame = requestAnimationFrame(draw);
	}

	function update() {
		if (visible && !document.hidden && !reduced.matches && !gl.isContextLost()) {
			if (!frame) frame = requestAnimationFrame(draw);
		} else {
			cancelAnimationFrame(frame);
			frame = last = 0;
			delete canvas.dataset.rendered;
		}
	}

	hero.addEventListener('pointermove', event => {
		if (event.pointerType === 'touch' || reduced.matches) return;
		const bounds = hero.getBoundingClientRect();
		targetX = 2 * (event.clientX - bounds.left) / bounds.width - 1;
		targetY = 2 * (event.clientY - bounds.top) / bounds.height - 1;
	});
	hero.addEventListener('pointerleave', () => { targetX = targetY = 0; });
	new ResizeObserver(([entry]) => {
		width = entry.contentRect.width;
		update();
	}).observe(canvas);
	new IntersectionObserver(([entry]) => {
		visible = entry.isIntersecting;
		update();
	}).observe(canvas);
	document.addEventListener('visibilitychange', update);
	reduced.addEventListener('change', update);
	canvas.addEventListener('webglcontextlost', update);
}

const reduced = matchMedia('(prefers-reduced-motion: reduce)');
async function start() {
	const canvas = document.getElementById('capture-field');
	const gl = canvas.getContext('webgl2', { alpha: false, antialias: false, depth: true });
	if (!gl) return;
	const texture = new Image();
	texture.src = new URL('./media/water.webp', import.meta.url);
	try {
		await texture.decode();
	} catch {
		// The glass poster stays visible if the water texture is unavailable.
		return;
	}
	mount(canvas, gl, reduced, texture);
}

if (reduced.matches) reduced.addEventListener('change', start, { once: true });
else start();
