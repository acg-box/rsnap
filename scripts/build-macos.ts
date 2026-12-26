// Build and stage the Rust application for local development.
import { execFileSync, spawn } from 'node:child_process';
import { chmod, copyFile, mkdir, mkdtemp, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isRecord, requireCondition, validateSparklePin } from './release/release-contract.ts';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const run = (cmd: string, args: string[]) =>
  execFileSync(cmd, args, { cwd: root, stdio: 'inherit' });
const metadata: unknown = JSON.parse(
  execFileSync('cargo', ['metadata', '--locked', '--no-deps', '--format-version', '1'], {
    cwd: root,
    encoding: 'utf8',
  }),
);
requireCondition(
  isRecord(metadata) &&
    typeof metadata.target_directory === 'string' &&
    Array.isArray(metadata.packages),
  'Invalid Cargo metadata',
);
const target = metadata.target_directory;
const packages: unknown[] = metadata.packages;
const appPackage = packages.find((p) => isRecord(p) && p.name === 'rsnap');
requireCondition(
  isRecord(appPackage) && typeof appPackage.version === 'string',
  'Missing Rsnap package version',
);
const version = process.env.RSNAP_NATIVE_HOST_APP_VERSION || appPackage.version;
const release = process.argv.includes('--release') || !!process.env.RSNAP_RELEASE_TAG;
const mode = (process.argv[2] || 'run').replace(/^--/, '');
const smoke = mode === 'smoke';
const destination = smoke
  ? join(target, 'rsnap-smoke-host')
  : resolve(process.env.RSNAP_NATIVE_HOST_STAGE_DIR || join(target, 'rsnap-native-host'));
if (!['smoke', 'stage', 'run', 'verify', 'debug', 'logs', 'telemetry'].includes(mode))
  throw new Error('Expected smoke, stage, run, verify, debug, logs, or telemetry.');
const pin = validateSparklePin(
  JSON.parse(await readFile(join(root, 'apps/rsnap/packaging/sparkle.json'), 'utf8')),
);
// Cargo cache cleanup can remove executables from its target directory.
const sparkle = join(root, 'build', 'sparkle', pin.version);
const checksum = pin.sha256;
const framework = join(sparkle, 'Sparkle.framework');
async function hasCachedSparkle() {
  try {
    return (await readFile(join(sparkle, '.archive-sha256'), 'utf8')).trim() === checksum;
  } catch (e) {
    if (!(isRecord(e) && e.code === 'ENOENT')) throw e;
    return false;
  }
}
async function prepareSparkle() {
  if (await hasCachedSparkle()) return;

  const cache = dirname(sparkle);
  await mkdir(cache, { recursive: true });
  const tmp = await mkdtemp(join(cache, '.download-'));
  try {
    const archive = join(tmp, 'sparkle.tar.xz');
    run('curl', [
      '--fail',
      '--location',
      '--retry',
      '2',
      '--silent',
      '--show-error',
      '--output',
      archive,
      pin.source + '/releases/download/' + pin.version + '/Sparkle-' + pin.version + '.tar.xz',
    ]);
    if (
      createHash('sha256')
        .update(await readFile(archive))
        .digest('hex') !== checksum
    )
      throw new Error('Sparkle download checksum mismatch.');
    const unpacked = join(tmp, 'framework');
    await mkdir(unpacked);
    run('tar', ['-xf', archive, '-C', unpacked]);
    await writeFile(join(unpacked, '.archive-sha256'), checksum);
    try {
      await rename(unpacked, sparkle);
    } catch (e) {
      if (
        !(isRecord(e) && (e.code === 'ENOTEMPTY' || e.code === 'EEXIST')) ||
        !(await hasCachedSparkle())
      )
        throw e;
    }
  } finally {
    await rm(tmp, { recursive: true, force: true });
  }
}
await prepareSparkle();
run('cargo', ['build', '--locked', '-p', 'rsnap', ...(release ? ['--release'] : [])]);
await mkdir(destination, { recursive: true });
const staging = await mkdtemp(join(destination, '.stage-'));
const bundle = join(staging, 'Rsnap.app');
const contents = join(bundle, 'Contents');
const exe = 'RsnapNativeHost';
const minimumMacOS = '14.0';
const app = join(destination, 'Rsnap.app');
try {
  for (const dir of ['MacOS', 'Resources', 'Frameworks'])
    await mkdir(join(contents, dir), { recursive: true });
  await copyFile(
    join(target, release ? 'release' : 'debug', 'rsnap'),
    join(contents, 'MacOS', exe),
  );
  await chmod(join(contents, 'MacOS', exe), 0o755);
  if (release) run('xcrun', ['strip', '-x', join(contents, 'MacOS', exe)]);
  run('xcrun', [
    'actool',
    join(root, 'apps/rsnap/assets/app-icon/composer/AppIcon.icon'),
    '--compile',
    join(contents, 'Resources'),
    '--app-icon',
    'AppIcon',
    '--platform',
    'macosx',
    '--minimum-deployment-target',
    minimumMacOS,
    '--output-partial-info-plist',
    join(staging, 'icon.plist'),
    '--output-format',
    'human-readable-text',
  ]);
  run('xcrun', [
    'xcstringstool',
    'compile',
    join(root, 'apps/rsnap/assets/Localizable.xcstrings'),
    '--output-directory',
    join(contents, 'Resources'),
    '--serialization-format',
    'binary',
  ]);
  run('ditto', [framework, join(contents, 'Frameworks', basename(framework))]);
  const info = {
    CFBundleDevelopmentRegion: 'en',
    CFBundleExecutable: exe,
    CFBundleIdentifier: smoke ? 'box.acg.rsnap.smoke' : 'box.acg.rsnap',
    CFBundleName: 'Rsnap',
    CFBundleDisplayName: 'Rsnap',
    CFBundlePackageType: 'APPL',
    CFBundleShortVersionString: version,
    CFBundleVersion: version,
    CFBundleIconFile: 'AppIcon',
    CFBundleIconName: 'AppIcon',
    LSMinimumSystemVersion: minimumMacOS,
    // Keep Rsnap out of the Dock before AppKit starts. Settings opts in at runtime.
    LSUIElement: true,
    NSHighResolutionCapable: true,
    SUFeedURL:
      process.env.RSNAP_SPARKLE_APPCAST_URL ||
      'https://github.com/acg-box/rsnap/releases/latest/download/appcast.xml',
    SUPublicEDKey:
      process.env.RSNAP_SPARKLE_PUBLIC_ED_KEY ||
      (await readFile(join(root, 'apps/rsnap/packaging/sparkle-public-ed-key.txt'), 'utf8')).trim(),
    SUEnableAutomaticChecks: !smoke,
    SUScheduledCheckInterval: 86400,
    SUAutomaticallyUpdate: !smoke,
    SUAllowsAutomaticUpdates: true,
  };
  const plist = join(contents, 'Info.plist');
  await writeFile(plist, JSON.stringify(info));
  run('plutil', ['-convert', 'xml1', plist]);
  const identity =
    process.env.RSNAP_NATIVE_HOST_SIGN_IDENTITY ||
    execFileSync('security', ['find-identity', '-v', '-p', 'codesigning'], {
      encoding: 'utf8',
    }).match(/"(Apple Development: [^"]+)"/)?.[1];
  if (!identity)
    throw new Error(
      'No development signing identity. Set RSNAP_NATIVE_HOST_SIGN_IDENTITY for this build.',
    );
  run(join(root, 'scripts/release/sign-macos-app.sh'), [
    '--app',
    bundle,
    '--mode',
    'development',
    '--identity',
    identity,
  ]);
  const old = join(staging, 'previous.app');
  try {
    await rename(app, old);
  } catch (e) {
    if (!(isRecord(e) && e.code === 'ENOENT')) throw e;
  }
  try {
    await rename(bundle, app);
  } catch (e) {
    await rename(old, app);
    throw e;
  }
} finally {
  await rm(staging, { recursive: true, force: true });
}
if (['run', 'logs', 'telemetry'].includes(mode)) run('/usr/bin/open', [app]);
if (mode === 'logs' || mode === 'telemetry')
  run('/usr/bin/log', [
    'stream',
    '--info',
    '--style',
    'compact',
    '--predicate',
    'subsystem == "box.acg.rsnap"',
  ]);
if (mode === 'verify') {
  run('codesign', ['--verify', '--strict', '--deep', app]);
  run(join(app, 'Contents', 'MacOS', exe), ['--verify-updater']);
  const child = spawn(join(app, 'Contents', 'MacOS', exe), [], {
    env: { ...process.env, RSNAP_VERIFY_LAUNCH: '1' },
    stdio: 'inherit',
  });
  const stopped = new Promise<void>((accept, reject) => {
    child.once('error', reject);
    child.once('exit', () => accept());
  });
  try {
    await Promise.race([stopped, new Promise<void>((accept) => setTimeout(accept, 900))]);
    if (child.exitCode !== null || child.signalCode !== null)
      throw new Error('The staged application exited during startup.');
  } finally {
    child.kill('SIGTERM');
    await stopped;
  }
}
if (mode.endsWith('debug')) run('lldb', ['--', join(app, 'Contents', 'MacOS', exe)]);
console.log(app);
