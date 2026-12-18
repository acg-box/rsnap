// Replay the Swift v0.3.8 and Rust capture views in the same nonactivating macOS window.
import { execFileSync } from 'node:child_process';
import {
  existsSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { reportHud } from './perf/hud-report.ts';
import { isRecord } from './release/release-contract.ts';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const output = resolve(process.argv[2] ?? join(root, 'target/telemetry/hud-comparison'));
const flags = process.argv.slice(3);
execFileSync('python3', [join(root, 'scripts/smoke/lib/session-unlocked.py')], {
  stdio: 'inherit',
});
execFileSync(
  'cargo',
  ['build', '--release', '--locked', '-p', 'rsnap', '--features', 'hud-bench'],
  { cwd: root, stdio: 'inherit' },
);
const metadata: unknown = JSON.parse(
  execFileSync('cargo', ['metadata', '--no-deps', '--format-version', '1'], {
    cwd: root,
    encoding: 'utf8',
  }),
);
if (!isRecord(metadata) || typeof metadata.target_directory !== 'string')
  throw new Error('Missing Cargo target directory');
const target = metadata.target_directory;
const binary = join(target, 'release/rsnap');
if (flags.includes('--check')) {
  if (flags.some((flag) => !['--check', '--rust-only'].includes(flag)))
    throw new Error('--check runs the full Rust suite and takes no scenario flags');
  mkdirSync(output, { recursive: true });
  const glass = ['-hudGlassEnabled', 'YES', '-hudGlassMode', 'liquid_glass', '-liquidGlassStyle'];
  const run = (args: string[]) =>
    execFileSync(binary, args, { cwd: root, stdio: 'inherit', timeout: 60_000 });
  const traces = [];
  for (const mode of ['quick', 'live']) {
    const dir = join(output, mode);
    run([
      '--bench-hud-window',
      'compare',
      dir,
      '--rust-only',
      '--appkit-input',
      '--window-hover',
      mode === 'quick' ? '--quick' : '--live-source',
      ...glass,
      'clear',
    ]);
    traces.push(dir);
  }
  const passed = reportHud(traces, output);
  for (const style of ['clear', 'regular'])
    run(['--verify-glass-window', join(output, style), ...glass, style]);
  const required = [
    'quick,false,halo',
    'rust,false,halo',
    'rust,false,hud',
    'rust,true,halo',
    'rust,true,hud',
    'rust,true,loupe',
  ];
  process.exit(required.every((key) => passed.has(key)) ? 0 : 1);
}
function replay(legacy?: string) {
  execFileSync(binary, ['--bench-hud-window', 'compare', output, ...flags], {
    cwd: root,
    stdio: 'inherit',
    timeout: 240_000,
    env: legacy ? { ...process.env, DYLD_INSERT_LIBRARIES: legacy } : process.env,
  });
  reportHud([output], output, flags.includes('--display-witness'));
}
if (
  flags.some((flag) =>
    ['--rust-only', '--appkit-input', '--window-hover', '--window-boundary'].includes(flag),
  )
) {
  replay();
  process.exit(0);
}
const scratch = mkdtempSync(join(tmpdir(), 'rsnap-v038-hud-'));
const sources = join(scratch, 'native/macos-host/Sources');
const kit = join(sources, 'RsnapNativeHostKit');
const run = (cmd: string, args: string[], cwd: string = scratch) =>
  execFileSync(cmd, args, { cwd, stdio: 'inherit' });
function patch(file: string, before: string, after: string) {
  const path = join(kit, file);
  const text = readFileSync(path, 'utf8');
  if (text.split(before).length !== 2) throw new Error('Unexpected tagged source in ' + file);
  writeFileSync(path, text.replace(before, after));
}
function swiftFiles(path: string) {
  return readdirSync(path)
    .filter((name) => name.endsWith('.swift'))
    .toSorted()
    .map((name) => join(path, name));
}
try {
  mkdirSync(output, { recursive: true });
  run('git', ['archive', '--output', join(scratch, 'source.tar'), 'v0.3.8'], root);
  run('tar', ['-xf', 'source.tar']);
  // The real cursor and sample provider belong to the desktop. Supply the trace and shared test image.
  patch(
    'CaptureHostView.swift',
    'func currentGlobalMousePoint() -> CGPoint? {',
    'func currentGlobalMousePoint() -> CGPoint? {\n if LegacyBenchmark.view === self { return LegacyBenchmark.pointer }',
  );
  patch(
    'LivePreview.swift',
    'controller?.liveChromeSnapshot(\n\t\t\t\tpoint: point,',
    'if LegacyBenchmark.view === self { return LegacyBenchmark.sample(wantsLoupePatch) }\n return controller?.liveChromeSnapshot(\n\t\t\t\tpoint: point,',
  );
  const renderer = join(kit, 'LiveOverlayRenderer.swift');
  writeFileSync(
    renderer,
    readFileSync(renderer, 'utf8') +
      readFileSync(join(root, 'scripts/perf/fixtures/legacy-marks.swift'), 'utf8'),
  );
  run('cargo', [
    'build',
    '--release',
    '--locked',
    '--target-dir',
    join(scratch, 'target'),
    '-p',
    'rsnap-host-ffi',
  ]);
  const pin: unknown = JSON.parse(
    readFileSync(join(root, 'apps/rsnap/packaging/sparkle.json'), 'utf8'),
  );
  if (!isRecord(pin) || typeof pin.version !== 'string') throw new Error('Missing Sparkle version');
  const fw = join(root, 'build', 'sparkle', pin.version);
  if (!existsSync(join(fw, 'Sparkle.framework'))) {
    execFileSync(join(root, 'scripts/build_and_run.sh'), ['stage'], {
      cwd: root,
      stdio: 'inherit',
      env: {
        ...process.env,
        RSNAP_NATIVE_HOST_STAGE_DIR: join(scratch, 'stage'),
        RSNAP_NATIVE_HOST_SIGN_IDENTITY: '-',
      },
    });
  }
  const swiftFlags = [
    'swiftc',
    '-O',
    '-whole-module-optimization',
    '-package-name',
    'RsnapNativeHost',
    '-swift-version',
    '6',
    '-target',
    process.arch === 'arm64' ? 'arm64-apple-macos14' : 'x86_64-apple-macos14',
    '-I',
    join(sources, 'CRsnapHostFFI'),
  ];
  run('xcrun', [
    ...swiftFlags,
    '-emit-module',
    '-emit-library',
    '-module-name',
    'RsnapHostBridge',
    ...swiftFiles(join(sources, 'RsnapHostBridge')),
    '-L',
    join(scratch, 'target/release'),
    '-lrsnap_host_ffi',
    '-o',
    join(scratch, 'libRsnapHostBridge.dylib'),
  ]);
  const legacy = join(scratch, 'legacy.dylib');
  run('xcrun', [
    ...swiftFlags,
    '-emit-library',
    '-module-name',
    'RsnapNativeHostKit',
    '-I',
    scratch,
    '-F',
    fw,
    '-L',
    scratch,
    '-lRsnapHostBridge',
    '-Xlinker',
    '-rpath',
    '-Xlinker',
    fw,
    ...swiftFiles(kit),
    join(root, 'scripts/perf/fixtures/legacy-hud.swift'),
    '-o',
    legacy,
  ]);
  replay(legacy);
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
