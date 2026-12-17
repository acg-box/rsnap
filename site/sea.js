// The camera travels with the hull. Positive local Z runs from bow to stern.
// Each swell has an across and aft wave number, height, angular speed and phase.
// The high-frequency ripples are rendered separately and do not steer the hull.
const swells = [
	[0.52, 5.38, 0.073, 2.32, 2.45],
	[-1.84, 3.36, 0.026, 1.64, -0.1],
	[3.11, 8.54, 0.012, 3.14, 1.62],
	[-5.3, 12.7, 0.005, 4.26, 0.36],
];

// Slow the passage of swells and the wake. Wind ripples and reflected
// light keep their own pace, independent of the boat's progress.
const swellSpeed = 0.6;
export const waveCount = swells.length;

export function sampleSea(time, waves, hull) {
	const swellTime = time * swellSpeed;
	for (let i = 0; i < waveCount; i++) {
		const [across, aft, amplitude, speed, phase] = swells[i];
		const base = i * 4;
		waves[base] = across;
		waves[base + 1] = aft;
		waves[base + 2] = amplitude;
		// The whitecap texture spans two crests, so repeat after two full waves.
		waves[base + 3] = (phase - swellTime * speed) % (4 * Math.PI);
	}

	// Fit a waterline to the hull footprint, with a short inertial lag.
	// Sampling the smooth swells makes the pose independent of the frame rate.
	function height(x, z) {
		let y = 0;
		for (let i = 0; i < waves.length; i += 4) {
			const lag = swells[i / 4][3] * 0.085;
			y += waves[i + 2] * Math.cos(x * waves[i] + z * waves[i + 1] + waves[i + 3] + lag);
		}
		return y;
	}
	const bow = height(0, -0.18);
	const stern = height(0, 0.18);
	const port = height(-0.065, 0);
	const starboard = height(0.065, 0);
	hull[0] = (bow + stern + port + starboard + 2 * height(0, 0)) / 6;
	hull[1] = 0.066 * Math.tanh((starboard - port) / 0.016);
	hull[2] = 0.27 * Math.tanh((stern - bow) / 0.135);
}

// All distances are relative to half the slab width. Local Y is the aft
// coordinate of the XZ plane. The water moves past a stationary origin.
const seaField = `
	uniform sampler2D water;
	uniform vec4 waves[${waveCount}];
	const float swellSpeed = ${swellSpeed};
	const mat2 boatFrame = mat2(0.925, -0.38, 0.38, 0.925);

	float phaseAt(vec2 local, vec4 wave) {
		return dot(local, wave.xy) + wave.w;
	}

	// Cross seas bend a crest on either side of the boat's track.
	float swellPhase(vec2 local) {
		float t = time * swellSpeed;
		float bend = sin(3.7 * local.x - 0.78 * t) + 0.52 * sin(6.1 * local.x + 1.19 * t);
		return phaseAt(local, waves[0]) + smoothstep(0.08, 0.92, abs(local.x)) * bend * 0.62;
	}

	// Align the two whitecaps in the texture with consecutive swell crests.
	vec2 current(vec2 local) {
		float phase = swellPhase(local);
		float chop = sin(phaseAt(local, waves[2]));
		return vec2(0.50 + 0.36 * local.x + 0.016 * chop + 0.021 * sin(phase * 0.5 - time * swellSpeed * 0.31),
		            0.21 + (0.88 / ${4 * Math.PI}) * phase + 0.009 * chop);
	}

	vec3 breaker(vec2 uv, float lod) {
		uv.y = 0.88 * fract(uv.y / 0.88);
		vec3 front = textureLod(water, uv, lod).rgb;
		if (uv.y >= 0.12) return front;
		vec3 next = textureLod(water, uv + vec2(0, 0.88), lod).rgb;
		return mix(next, front, smoothstep(0.0, 0.12, uv.y));
	}
`;

export const ocean = `
	uniform float blend;
	uniform vec3 hull;
	${seaField}

	float tide(vec2 p) {
		vec2 local = boatFrame * p;
		float height = waves[0].z * cos(swellPhase(local));
		for (int i = 1; i < ${waveCount}; i++) {
			height += waves[i].z * cos(phaseAt(local, waves[i]));
		}
		return height;
	}

	// Water climbing the moving bow forms two white sheets of spray.
	float impact() {
		float bow = hull.x - 0.18 * hull.z;
		float height = tide(-transpose(boatFrame)[1] * 0.18);
		return smoothstep(-0.015, 0.036, height - bow);
	}

	float surface(vec2 p, float crest) {
		vec2 local = boatFrame * p;
		float ripple = 0.007 * sin(dot(local, vec2(14.0, 20.0)) - time * 6.4)
			+ 0.004 * sin(dot(local, vec2(-25.0, 27.0)) - time * 9.3);
		float height = tide(p) + ripple + 0.051 * (crest - 0.23);
		// Limit penetration only along the hull. Crests can still wash up its sides.
		float edge = length(local / vec2(0.075, 0.233));
		float keel = hull.x + dot(hull.yz, local);
		float contact = keel + 0.019 * tanh((height - keel) / 0.031);
		return mix(contact, height, smoothstep(0.94, 1.53, edge));
	}

	vec4 seaProject(vec3 p) {
		float a = 0.48 + 0.081 * tilt.x;
		float b = 0.535 - 0.053 * tilt.y;
		p.xz = mat2(cos(a), sin(a), -sin(a), cos(a)) * p.xz;
		p.yz = mat2(cos(b), sin(b), -sin(b), cos(b)) * p.yz;
		float w = 1.0 - p.z * 0.143;
		vec2 pixel = p.xy * 300.0 + vec2(27, 68.0) * w;
		return vec4(pixel / vec2(600, 450), -p.z * 0.32, w);
	}
	vec4 tiltToSea(vec3 p) {
		vec4 from = project(vec3(p.x * 355.0, -p.z * 184.0, p.y * 210.0));
		return mix(from, seaProject(p), smoothstep(0.01, 0.93, blend));
	}
`;

export const seaVertex = `
	layout(location=0) in vec3 vertex;
	layout(location=1) in float face;
	out vec3 world;
	flat out float kind;
	void main() {
		kind = face;
		world = vertex;
		if (face < 2.5 && vertex.y > -0.1) {
			float crest = breaker(current(boatFrame * vertex.xz), 2.5).g;
			world.y = surface(vertex.xz, crest);
		}
		gl_Position = tiltToSea(world);
	}
`;

export const seaFragment = `
	uniform float time;
	in vec3 world;
	flat in float kind;
	uniform float blend;
	${seaField}

	float sq(float x) { return x * x; }
	float glow(float x) { return exp(-abs(x)); }

	// The folds are intersections of refracted light bands at different depths.
	float caustic(vec2 pos) {
		vec2 p = pos * 9.0;
		p += 1.8 * textureLod(water, pos * 0.18 + 0.5, 3.4).gb;
		float shimmer = 0.0;
		for (int i = 0; i < 3; i++) {
			float shift = float(i) * 2.1 + time * 0.38;
			p += 0.6 * sin(p.yx + vec2(shift, -shift));
			float line = sin(p.x + shift) + cos(p.y - 0.8 * shift) + 0.4 * sin(1.86 * p.y + p.x);
			shimmer += glow(5.0 * line);
			p = mat2(0.94, -0.73, 0.73, 0.94) * p;
		}
		return shimmer;
	}

	vec3 oceanTop(vec3 p) {
		vec2 boat = boatFrame * p.xz;
		vec2 uv = current(boat);
		vec2 fineUV = boat * vec2(0.93, 1.15) + vec2(time * 0.032, -time * 0.319);
		vec3 ripples = texture(water, fineUV).rgb;
		float footprint = max(length(dFdx(uv)), length(dFdy(uv)));
		float lod = clamp(log2(float(textureSize(water, 0).x) * footprint), 0.0, 3.25);
		vec3 tex = breaker(uv + 0.007 * (ripples.gb - vec2(0.23, 0.36)), lod);
		float trail = breaker(uv + vec2(0, 0.032), 2.4).g;
		vec3 n = normalize(cross(dFdx(p), dFdy(p)));
		if (n.y < 0.0) n = -n;
		float crest = smoothstep(0.28, 0.87, tex.g);
		float wash = smoothstep(0.36, 0.78, trail) * (0.24 + ripples.g) * (1.0 - crest);
		vec3 color = tex * vec3(0.89, 0.83, 1.19) * (0.76 + 0.66 * ripples.g);
		color += vec3(0.49, 0.77, 1.0) * wash * 0.47;
		color += vec3(0.0, 0.115, 0.31) * smoothstep(0.016, 0.11, p.y) * (1.0 - crest);
		float glint = smoothstep(0.44, 0.78, ripples.g + 0.1*n.x) * smoothstep(0.29, 0.6, tex.g);
		color += vec3(1.0, 0.96, 0.84) * glint * 0.56;
		color += 0.10 * vec3(0.08, 0.35, 0.94) * (1.0 + n.x - n.z);
		color += vec3(0.8, 1.12, 1.0) * (0.27 * crest + 0.048 * n.x);
		float sun = exp(-sq((p.x + 0.86 - 0.14*p.z) * 3.4) - sq((p.z + 0.62) * 1.48));
		color += vec3(1.0, 0.73, 0.47) * sun * (0.17 + 2.5 * max(0.0, tex.g - 0.18) + 1.7 * max(0.0, ripples.g - 0.33));
		float sunDot = max(0.0, dot(n, normalize(vec3(-0.16, 1.0, -0.20))));
		color += vec3(1.0, 0.97, 0.87) * pow(sunDot, 46.0) * (sun + 0.06) * ripples.g * 1.7;

		// The boat trails two sheets of foam. Its sails cast a warm broken reflection.
		float aft = boat.y + 0.22;
		float spread = 0.006 + 0.209 * pow(max(0.0, aft), 0.83);
		float turbulence = texture(water, vec2(4.2 * boat.x, 1.75 * aft - time * swellSpeed * 0.57)).g;
		float churn = smoothstep(0.27, 0.52, aft) * exp(-max(aft-0.52,0.0)*2.6);
		churn *= exp(-sq(boat.x / (0.047 + max(aft,0.0) * 0.044))) * (0.26 + 1.5 * turbulence);
		color += vec3(0.44,0.86,0.95) * churn;
		float wake = abs(boat.x + (ripples.g - 0.24) * (0.025 + abs(aft) * 0.12));
		float foam = glow((wake - spread) / (0.012 + abs(aft) * 0.022)) + 0.58 * glow((wake - spread * 0.76) / 0.014);
		foam *= smoothstep(0.0, 0.11, aft) * (1.0 - smoothstep(0.28, 1.53, aft));
		float bowFoam = glow((wake - 0.008 - 0.34 * aft) / 0.022);
		bowFoam *= smoothstep(-0.01, 0.06, aft) * (1.0 - smoothstep(0.12, 0.4, aft));
		color += vec3(0.76, 0.93, 1.0) * (foam + bowFoam) * (0.55 + turbulence * 1.88);
		color += vec3(1.0, 0.80, 0.58) * exp(-sq((p.x - p.z*0.57 + (ripples.g-0.25)*0.33)*16.0) - sq((p.z-0.15)*4.5)) * 0.55;
		color *= 1.0 - 0.68 * exp(-sq(boat.x*10.0)-sq(boat.y*4.6));
		return color;
	}

	void main() {
		vec3 p = world;
		vec3 color;
		float opacity = 1.0;
		if (kind < 0.5) {
			color = oceanTop(p);
			float edge = 1.0 - max(abs(p.x), abs(p.z));
			color += vec3(0.49, 0.91, 1.0) * 0.68 * glow(edge * 290.0);
		} else if (kind < 2.5) {
			float x = kind < 1.5 ? p.x : p.z;
			float depth = clamp(-p.y / 0.43, 0.0, 1.0);
			vec2 at = vec2(x, p.y * 0.81);
			float rays = texture(water, vec2(x * 0.83, p.y * 0.16 + time * 0.026)).g;
			float caustics = caustic(at + vec2(0.4, 0.1) * depth);
			float edge = min(abs(abs(x) - 1.0), abs(0.43 + p.y));
			color = vec3(0.005, 0.045, 0.105) + vec3(0.0, 0.31, 0.61) * rays * (0.48 + depth * 1.7);
			color += vec3(0.025, 0.37, 0.68) * caustics * (0.05 + depth*depth);
			color += vec3(0.0, 0.36, 0.64) * pow(depth, 6.0) * (0.34 + caustics + rays);
			color += vec3(0.67, 0.87, 1.0) * glow(245.0 * edge) * (0.46 + depth * 0.48);
		} else {
			float radius = max(abs(p.x), abs(p.z));
			float falloff = glow((radius - 0.98) * 5.5);
			float brightness = caustic(p.xz * 0.81);
			color = vec3(0.08, 0.52, 0.94) * (0.24 + 1.12 * brightness) * falloff;
			opacity = 0.54 * falloff * (1.0 - smoothstep(1.13, 1.56, radius));
		}
		float reveal = smoothstep(0.3, 0.87, blend - 0.08*p.x - 0.018*p.z);
		fragColor = vec4(color * reveal * opacity, opacity * reveal);
	}
`;

// Advect short-lived droplets along ballistic arcs above breaking crests.
export const sprayVertex = `
	uniform float size;
	out float opacity;
	float hash(float i) { return fract(sin(i * 31.719) * 15217.0); }
	void main() {
		float id = float(gl_VertexID);
		float life = time * 1.96 + hash(id);
		float age = fract(life);
		float seed = id + floor(life) * 13.11;
		vec2 start = vec2(hash(seed + 2.8), hash(seed + 7.7)) * 1.94 - 0.97;
		vec2 local = boatFrame * start;
		float crest = breaker(current(local) + vec2(0, age * swellSpeed * 0.08), 2.35).g;
		float speed = hash(seed + 0.71);
		float lift = age * (1.0 - age) * (0.06 + 0.32 * speed);
		vec2 pos = start + transpose(boatFrame)[1] * (0.191 * swellSpeed * age);
		float burst = smoothstep(0.52, 0.83, crest) * smoothstep(0.11, 0.23, length(local));
		if (gl_VertexID < 650) {
			float strength = impact();
			float side = start.x < 0.0 ? -1.0 : 1.0;
			float travel = 0.051 * abs(start.y) + 0.168 * swellSpeed * age;
			local = vec2(side * (0.012 + 0.42 * travel + 0.065 * age * speed), travel - 0.215);
			pos = transpose(boatFrame) * local;
			lift *= 0.25 + 0.68 * strength;
			burst = 0.21 + 0.79 * strength;
			crest = 0.28;
		}
		float edge = max(abs(pos.x), abs(pos.y));
		vec3 p = vec3(pos.x, surface(pos, crest) + lift, pos.y);
		opacity = burst * sin(age * 3.14159) * (1.0 - smoothstep(0.97, 1.025, edge));
		opacity *= smoothstep(0.65, 0.95, blend);
		gl_Position = opacity > 0.01 ? seaProject(p) : vec4(-3, -3, 0, 1);
		gl_PointSize = size * (1.0 + 2.9 * hash(seed + 3.82));
	}
`;

export const sprayFragment = `
	in float opacity;
	void main() {
		vec2 delta = gl_PointCoord - 0.5;
		float amount = opacity * exp(-12.0 * dot(delta,delta));
		fragColor = vec4(vec3(0.8, 0.96, 1.0) * amount, amount);
	}
`;

export const boatVertex = `
	layout(location=0) in vec3 vertex;
	layout(location=1) in vec3 rgb;
	out vec3 color;
	void main() {
		mat2 heading = transpose(boatFrame);
		vec3 along = normalize(vec3(heading[1].x, hull.z, heading[1].y));
		vec3 across = vec3(heading[0].x, hull.y - 0.055, heading[0].y);
		vec3 up = normalize(cross(along, across));
		across = cross(up, along);
		vec3 p = vec3(0, hull.x - 0.003, 0);
		p += mat3(across,up,along) * vertex * smoothstep(0.48, 0.94, blend);
		gl_Position = tiltToSea(p);
		color = rgb;
	}
`;

export const boatFragment = `
	in vec3 color;
	void main() { fragColor = vec4(color, 1.0); }
`;

// Surface and two cut faces share the same boundary vertices.
export function seaMesh() {
	const vertices = [], indices = [];
	function grid(face, w, h, position) {
		const base = vertices.length / 4;
		for (let j = 0; j <= h; j++) {
			for (let i = 0; i <= w; i++) {
				vertices.push(...position(2*i/w - 1, j/h), face);
				if (!j || !i) continue;
				const k = base + j * (w+1) + i;
				indices.push(k-w-2, k-w-1, k, k-w-2, k, k-1);
			}
		}
	}
	grid(0, 148, 148, (x,t) => [x, 0, 2*t-1]);
	grid(1, 148, 1, (x,t) => [x, -0.43*t, 1]);
	grid(2, 148, 1, (z,t) => [1, -0.43*t, z]);
	grid(3, 1, 1, (x,t) => [1.69*x, -0.50, 1.69*(2*t-1)]);
	return [new Float32Array(vertices), new Uint16Array(indices)];
}
