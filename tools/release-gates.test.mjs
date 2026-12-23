// Phase-2 SCRIPTABLE gates (audit rows 6, 8, 22 + diagnostico:50).
// Stdlib only, no build: node --test tools/release-gates.test.mjs
// Root override for mutation proofs in a temp copy:
//   YTDOWNLOADER_ROOT=<temp-root> node --test tools/release-gates.test.mjs
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { checkYtdlpVersion, EXPECTED_YTDLP_VERSION } from './check-ytdlp-version.mjs';

const ROOT = process.env.YTDOWNLOADER_ROOT || path.resolve(import.meta.dirname, '..');
const readText = (rel) => readFileSync(path.join(ROOT, rel), 'utf8');
const readJson = (rel) => JSON.parse(readText(rel));

function cargoPackage() {
  const toml = readText('src-tauri/Cargo.toml');
  const pkg = toml.split(/^\[package\]/m)[1]?.split(/^\[/m)[0] ?? '';
  const name = pkg.match(/^name\s*=\s*"([^"]+)"/m)?.[1];
  const version = pkg.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
  return { name, version };
}

function cargoLockVersion(name) {
  const lock = readText('src-tauri/Cargo.lock');
  for (const block of lock.split(/\[\[package\]\]/).slice(1)) {
    if (block.match(/^name\s*=\s*"([^"]+)"/m)?.[1] === name) {
      return block.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
    }
  }
  return undefined;
}

test('version parity: every version surface agrees', () => {
  const cargo = cargoPackage();
  assert.ok(cargo.name && cargo.version, 'Cargo.toml [package] name/version missing');
  const appBadge = readText('frontend/src/App.tsx').match(/v\d+\.\d+\.\d+/g) ?? [];
  assert.ok(appBadge.length > 0, 'App.tsx version badge (vX.Y.Z) not found');

  const surfaces = {
    'package.json': readJson('package.json').version,
    'frontend/package.json': readJson('frontend/package.json').version,
    'package-lock.json version': readJson('package-lock.json').version,
    'package-lock.json packages[""]': readJson('package-lock.json').packages?.['']?.version,
    'frontend/package-lock.json version': readJson('frontend/package-lock.json').version,
    'frontend/package-lock.json packages[""]': readJson('frontend/package-lock.json').packages?.['']?.version,
    'src-tauri/Cargo.toml': cargo.version,
    'src-tauri/Cargo.lock': cargoLockVersion(cargo.name),
    'src-tauri/tauri.conf.json': readJson('src-tauri/tauri.conf.json').version,
    'frontend/src/App.tsx badge': appBadge[0].slice(1),
  };
  for (const [badge] of appBadge.map((b) => [b])) {
    assert.equal(badge.slice(1), surfaces['package.json'], `App.tsx badge ${badge} diverges`);
  }
  const distinct = [...new Set(Object.values(surfaces))];
  assert.equal(
    distinct.length, 1,
    `version parity broken: ${JSON.stringify(surfaces, null, 2)}`,
  );
});

test('release pipeline static gate: workflow + bump script', () => {
  const yml = readText('.github/workflows/release.yml');
  assert.match(yml, /tags:\s*\n\s*-\s*'v\*'/, 'release.yml must trigger on v* tags');
  assert.match(yml, /contents:\s*write/, 'release.yml must grant contents: write');
  assert.match(yml, /npx tauri build/, 'release.yml must run tauri build');
  assert.ok(yml.includes('bundle/nsis/*.exe'), 'release.yml must publish the NSIS glob');
  assert.ok(yml.includes('bundle/msi/*.msi'), 'release.yml must publish the MSI glob');

  const bump = readText('bump-version.ps1').replace(/\\/g, '/');
  for (const rel of ['package.json', 'frontend/package.json', 'src-tauri/tauri.conf.json', 'src-tauri/Cargo.toml', 'frontend/src/App.tsx']) {
    assert.ok(bump.includes(rel), `bump-version.ps1 must reference ${rel}`);
  }
});

test('yt-dlp preflight: bundled binary matches probed version', () => {
  const binPath = path.join(ROOT, 'bin', 'yt-dlp.exe');
  const result = checkYtdlpVersion({ binPath });
  assert.ok(result.ok, result.reason);
});

test('yt-dlp preflight: absent binary fails closed', () => {
  const result = checkYtdlpVersion({ binPath: path.join(ROOT, 'bin', 'does-not-exist-yt-dlp.exe') });
  assert.equal(result.ok, false);
  assert.match(result.reason, /missing/);
});

test('yt-dlp preflight: mismatched version fails, matching fixture passes', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'ytdl-fake-'));
  try {
    const fakeBin = path.join(dir, 'yt-dlp.exe');
    writeFileSync(fakeBin, '');
    const wrong = checkYtdlpVersion({ binPath: fakeBin, runVersion: () => '1999.01.01' });
    assert.equal(wrong.ok, false);
    assert.match(wrong.reason, /1999\.01\.01/);
    const right = checkYtdlpVersion({ binPath: fakeBin, runVersion: () => EXPECTED_YTDLP_VERSION });
    assert.equal(right.ok, true, right.reason);
    // Injection must not bypass the existence gate (fail-closed).
    const absent = checkYtdlpVersion({ binPath: path.join(dir, 'nope.exe'), runVersion: () => EXPECTED_YTDLP_VERSION });
    assert.equal(absent.ok, false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
