// Phase-2 SCRIPTABLE gates (audit rows 6, 8, 22 + diagnostico:50).
// Stdlib only, no build: node --test tools/release-gates.test.mjs
// Root override for mutation proofs in a temp copy:
//   YTDOWNLOADER_ROOT=<temp-root> node --test tools/release-gates.test.mjs
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { checkYtdlpVersion, EXPECTED_YTDLP_VERSION, extractYtdlpVersion } from './check-ytdlp-version.mjs';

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

// --- indentation-aware block extraction (stdlib only, no YAML dep) ---
// A substring anywhere in the file (comment, echo, dead branch) must not
// satisfy the release gate: assertions are scoped to the actual YAML blocks.
function stripHashComments(text) {
  return text.split(/\r?\n/).map((line) => {
    let quote = null;
    for (let i = 0; i < line.length; i++) {
      const ch = line[i];
      if (quote) { if (ch === quote) quote = null; }
      else if (ch === '"' || ch === "'") quote = ch;
      else if (ch === '#') return line.slice(0, i).replace(/\s+$/, '');
    }
    return line;
  });
}

const indentOf = (l) => l.match(/^ */)[0].length;

function blockRange(lines, idx) {
  const base = indentOf(lines[idx]);
  let end = idx + 1;
  while (end < lines.length) {
    if (lines[end].trim() !== '' && indentOf(lines[end]) <= base) break;
    end++;
  }
  return [idx + 1, end];
}

function findKey(lines, start, end, re) {
  for (let i = start; i < end; i++) if (re.test(lines[i])) return i;
  return -1;
}

test('release pipeline static gate: workflow + bump script (block-scoped)', () => {
  const lines = stripHashComments(readText('.github/workflows/release.yml'));

  // (a) top-level permissions: block must contain contents: write
  const permIdx = findKey(lines, 0, lines.length, /^permissions:\s*$/);
  assert.ok(permIdx >= 0, 'release.yml must have a top-level permissions: block');
  const [permStart, permEnd] = blockRange(lines, permIdx);
  assert.ok(
    lines.slice(permStart, permEnd).some((l) => /^\s*contents:\s*write\s*$/.test(l)),
    'top-level permissions: block must contain contents: write',
  );

  // (b) on.push.tags must contain v* (any quote style, block or flow list)
  const onIdx = findKey(lines, 0, lines.length, /^on:\s*$/);
  assert.ok(onIdx >= 0, 'release.yml must have a top-level on: block');
  const [onStart, onEnd] = blockRange(lines, onIdx);
  const pushIdx = findKey(lines, onStart, onEnd, /^\s*push:\s*$/);
  assert.ok(pushIdx >= 0, 'on: block must contain push:');
  const [pushStart, pushEnd] = blockRange(lines, pushIdx);
  const tagsIdx = findKey(lines, pushStart, pushEnd, /^\s*tags:\s*(.*)$/);
  assert.ok(tagsIdx >= 0, 'on.push must contain tags:');
  const tagsRest = lines[tagsIdx].match(/^\s*tags:\s*(.*)$/)[1].trim();
  const tagOk = tagsRest.startsWith('[')
    ? /['"]?v\*['"]?/.test(tagsRest)
    : lines.slice(...blockRange(lines, tagsIdx)).some((l) => /^\s*-\s*['"]?v\*['"]?\s*$/.test(l));
  assert.ok(tagOk, 'on.push.tags must contain v*');

  // (c) publish globs + tauri build must execute inside actual run: blocks,
  // on a real command line (Get-ChildItem / gh release), not an echo.
  const runLines = [];
  lines.forEach((l, i) => {
    const m = l.match(/^\s*(?:-\s*)?run:\s*(.*)$/);
    if (!m) return;
    const rest = m[1].trim();
    if (rest === '' || rest === '|' || rest === '>') {
      const [s, e] = blockRange(lines, i);
      runLines.push(...lines.slice(s, e));
    } else {
      runLines.push(rest);
    }
  });
  assert.ok(runLines.length > 0, 'release.yml must contain run: blocks');
  const isEchoOnly = (l) => /^\s*(echo|Write-Host)\b/.test(l);
  assert.ok(
    runLines.some((l) => /npx\s+tauri\s+build/.test(l) && !isEchoOnly(l)),
    'a run: block must execute npx tauri build',
  );
  for (const [label, glob] of [['NSIS', 'bundle/nsis/*.exe'], ['MSI', 'bundle/msi/*.msi']]) {
    assert.ok(
      runLines.some((l) => l.includes(glob) && /(Get-ChildItem|gh\s+release)/.test(l) && !isEchoOnly(l)),
      `a run: block must publish the ${label} glob via Get-ChildItem/gh release`,
    );
  }

  // bump-version.ps1: parsed Join-Path assignments AND parsed git add tokens
  // must each equal the expected versioned-file set (not whole-file substring).
  const bumpLines = stripHashComments(readText('bump-version.ps1'));
  const bump = bumpLines.join('\n');
  const assignPaths = [...bump.matchAll(/\$\w+\s*=\s*Join-Path\s+\$PSScriptRoot\s+"([^"]+)"/g)]
    .map((m) => m[1].replace(/\\/g, '/'));
  const gitAddLine = bumpLines.find((l) => /^\s*git\s+add\s+/.test(l));
  assert.ok(gitAddLine, 'bump-version.ps1 must stage files with git add');
  const gitAddPaths = gitAddLine.trim().split(/\s+/).slice(2)
    .map((t) => t.replace(/^["']|["']$/g, '').replace(/\\/g, '/'));
  const expected = ['frontend/package.json', 'frontend/src/App.tsx', 'package.json', 'src-tauri/Cargo.toml', 'src-tauri/tauri.conf.json'];
  assert.deepEqual(
    [...new Set(assignPaths)].sort(), expected,
    `bump Join-Path assignments diverge from versioned set: ${JSON.stringify(assignPaths)}`,
  );
  assert.deepEqual(
    [...new Set(gitAddPaths)].sort(), expected,
    `bump git add list diverges from versioned set: ${JSON.stringify(gitAddPaths)}`,
  );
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
    // Version scan tolerates a leading v and warning noise around the version.
    assert.equal(extractYtdlpVersion('v2026.08.19'), EXPECTED_YTDLP_VERSION);
    assert.equal(extractYtdlpVersion('WARNING something\n2026.08.19\n'), EXPECTED_YTDLP_VERSION);
    assert.equal(extractYtdlpVersion('no version here'), null);
    // Injection must not bypass the existence gate (fail-closed).
    const absent = checkYtdlpVersion({ binPath: path.join(dir, 'nope.exe'), runVersion: () => EXPECTED_YTDLP_VERSION });
    assert.equal(absent.ok, false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
