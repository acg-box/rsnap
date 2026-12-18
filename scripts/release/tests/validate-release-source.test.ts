import assert from 'node:assert/strict';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import test from 'node:test';

import { type Exec, type ExecRequest, type ExecResult } from '../release-contract.ts';
import { type SourceArguments, validateReleaseSource } from '../validate-release-source.ts';

const COMMIT = 'a'.repeat(40);
const SPARKLE_REVISION = 'ab7d71291238df6e0492143b120c9b696a35f603';

const SPARKLE = {
  source: 'https://github.com/sparkle-project/Sparkle',
  version: '2.10.1',
  revision: SPARKLE_REVISION,
  sha256: '1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27',
};
async function fixture(): Promise<string> {
  const root = await mkdtemp(join(tmpdir(), 'rsnap-source-test-'));
  await mkdir(join(root, 'apps/rsnap/packaging'), { recursive: true });
  await writeFile(join(root, 'apps/rsnap/packaging/sparkle.json'), JSON.stringify(SPARKLE));
  return root;
}

function successfulExec(): Exec {
  return async (request: ExecRequest): Promise<ExecResult> => {
    let stdout = '';
    if (request.command === 'cargo') {
      stdout = JSON.stringify({
        workspace_members: ['rsnap 1.2.3 (path+file:///fixture)'],
        packages: [
          {
            id: 'rsnap 1.2.3 (path+file:///fixture)',
            name: 'rsnap',
            version: '1.2.3',
            source: null,
          },
        ],
      });
    } else {
      const key = request.args.join(' ');
      const responses = new Map<string, string>([
        ['cat-file -t refs/tags/v1.2.3', 'tag'],
        ['cat-file -p refs/tags/v1.2.3', `object ${COMMIT}\ntype commit\ntag v1.2.3\n\nfixture`],
        ['rev-parse --verify refs/tags/v1.2.3^{commit}', COMMIT],
        [`rev-parse --verify ${COMMIT}^{commit}`, COMMIT],
        ['rev-parse --verify HEAD^{commit}', COMMIT],
        ['rev-parse --verify refs/remotes/origin/main^{commit}', COMMIT],
        [`merge-base --is-ancestor ${COMMIT} refs/remotes/origin/main`, ''],
      ]);
      const value = responses.get(key);
      assert.notEqual(value, undefined, `unexpected command: ${key}`);
      stdout = value ?? '';
    }
    return {
      status: 0,
      stdout: Buffer.from(stdout),
      stderr: Buffer.alloc(0),
    };
  };
}

function argumentsFor(root: string): SourceArguments {
  return {
    repoRoot: root,
    tag: 'v1.2.3',
    eventCommit: COMMIT,
    repository: 'acg-box/rsnap',
    baseRef: 'refs/remotes/origin/main',
  };
}

function environment(): NodeJS.ProcessEnv {
  return {
    GITHUB_REF: 'refs/tags/v1.2.3',
    GITHUB_REPOSITORY: 'acg-box/rsnap',
    GITHUB_SHA: COMMIT,
  };
}

void test('validates Cargo locked metadata and the exact Sparkle revision', async () => {
  const root = await fixture();
  try {
    const result = await validateReleaseSource(argumentsFor(root), successfulExec(), environment());
    assert.deepEqual(result, {
      canonicalRepository: 'acg-box/rsnap',
      sparkleRevision: SPARKLE_REVISION,
      sparkleVersion: '2.10.1',
      tagCommit: COMMIT,
      version: '1.2.3',
    });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

for (const field of ['source', 'version', 'revision', 'sha256']) {
  void test('rejects a mismatched Sparkle ' + field, async () => {
    const root = await fixture();
    try {
      await writeFile(
        join(root, 'apps/rsnap/packaging/sparkle.json'),
        JSON.stringify({ ...SPARKLE, [field]: 'wrong' }),
      );
      await assert.rejects(
        validateReleaseSource(argumentsFor(root), successfulExec(), environment()),
        /Unexpected Sparkle/,
      );
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });
}

void test('rejects workflow identity that differs from validated arguments', async () => {
  const root = await fixture();
  try {
    await assert.rejects(
      validateReleaseSource(argumentsFor(root), successfulExec(), {
        ...environment(),
        GITHUB_SHA: 'c'.repeat(40),
      }),
      /GITHUB_SHA does not match/,
    );
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

void test('rejects downstream source output drift', async () => {
  const root = await fixture();
  try {
    await assert.rejects(
      validateReleaseSource(
        {
          ...argumentsFor(root),
          expectedVersion: '1.2.4',
        },
        successfulExec(),
        environment(),
      ),
      /rechecked release version/,
    );
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
