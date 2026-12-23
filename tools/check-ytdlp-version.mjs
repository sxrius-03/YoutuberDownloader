// Fail-closed preflight: bundled yt-dlp --version must equal the probed
// version recorded in docs/licoes-projetos/youtubedownloader.md #### 9
// (bundled bin/yt-dlp.exe 2026.08.19). Missing binary or exec error is FAIL,
// never a silent pass.
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const EXPECTED_YTDLP_VERSION = '2026.08.19';

export function defaultRunVersion(binPath) {
  // One retry: a transient AV lock on the PyInstaller exe must not flake the
  // gate, but a second failure still propagates (fail-closed in the caller).
  try {
    const out = execFileSync(binPath, ['--version'], { encoding: 'utf8', timeout: 30000 });
    return out.trim().split(/\s+/)[0];
  } catch {
    const out = execFileSync(binPath, ['--version'], { encoding: 'utf8', timeout: 30000 });
    return out.trim().split(/\s+/)[0];
  }
}

export function checkYtdlpVersion({ binPath, expected = EXPECTED_YTDLP_VERSION, runVersion = defaultRunVersion }) {
  if (!binPath || !existsSync(binPath)) {
    return { ok: false, reason: `bundled yt-dlp missing at ${binPath ?? '(no path)'}`, expected, actual: null };
  }
  let actual;
  try {
    actual = runVersion(binPath);
  } catch (err) {
    return { ok: false, reason: `yt-dlp --version failed: ${err?.message || String(err)}`, expected, actual: null };
  }
  if (actual !== expected) {
    return { ok: false, reason: `bundled yt-dlp version ${actual} != probed ${expected}`, expected, actual };
  }
  return { ok: true, reason: `bundled yt-dlp ${actual} matches probed version`, expected, actual };
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (isMain) {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const binPath = process.env.YTDLP_BIN || path.join(root, 'bin', 'yt-dlp.exe');
  const result = checkYtdlpVersion({ binPath, expected: process.env.YTDLP_EXPECTED || EXPECTED_YTDLP_VERSION });
  console.log(`${result.ok ? 'PASS' : 'FAIL'}: ${result.reason} (bin=${binPath})`);
  process.exit(result.ok ? 0 : 1);
}
