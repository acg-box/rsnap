#!/usr/bin/env node
import { createPrivateKey, createPublicKey, timingSafeEqual } from 'node:crypto';
import { readFileSync } from 'node:fs';

function decode(value: string): Buffer {
  const data = Buffer.from(value, 'base64');
  if (data.toString('base64') !== value) throw new Error('Invalid base64 key.');
  return data;
}

function verify(): void {
  if (process.argv.length !== 3) throw new Error('Expected a public key argument.');
  const expected = decode(process.argv[2] ?? '');
  const secret = decode(readFileSync(0, 'utf8').trim());
  if (expected.length !== 32 || (secret.length !== 32 && secret.length !== 96))
    throw new Error('Invalid Sparkle key length.');
  // RFC 8410 PKCS#8 header for a 32-byte Ed25519 seed.
  const publicKey =
    secret.length === 96
      ? secret.subarray(64)
      : createPublicKey(
          createPrivateKey({
            key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), secret]),
            format: 'der',
            type: 'pkcs8',
          }),
        )
          .export({ format: 'der', type: 'spki' })
          .subarray(-32);
  if (!timingSafeEqual(expected, publicKey)) throw new Error('The Sparkle keys do not match.');
}
try {
  verify();
} catch (e) {
  console.error(e instanceof Error ? e.message : 'Invalid key.');
  process.exitCode = 1;
}
