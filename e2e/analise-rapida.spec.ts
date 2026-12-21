import { test, expect } from '@playwright/test';

// Otimizacao "Analise Rapida": prefetch ao digitar URL valida completa
// (debounce 600ms), dedupe por URL em voo/jah analisada, Colar imediato,
// botao X limpa analyzedFor. Mocks contam chamadas ao backend (fetch /api/*
// no modo nao-Tauri); delay simula latencia do yt-dlp enxuto.

const VIDEO_URL = 'https://www.youtube.com/watch?v=dQw4w9WgXcQ';
const VIDEO_TITLE = 'Vídeo Prefetch Teste';
const PLAYLIST_URL = 'https://www.youtube.com/playlist?list=PLrAXtmErZgO';

function mockAnalyze(page: any, delayMs = 250) {
  const calls = { video: 0, playlist: 0, firstVideoAt: 0 };
  page.route('**/api/analyze', async (route: any) => {
    calls.video++;
    if (!calls.firstVideoAt) calls.firstVideoAt = Date.now();
    await new Promise((r) => setTimeout(r, delayMs));
    await route.fulfill({
      json: { title: VIDEO_TITLE, resolutions: ['1080', '720'], opts: {}, strategy: 'Direct' },
    });
  });
  page.route('**/api/analyze-playlist', async (route: any) => {
    calls.playlist++;
    await new Promise((r) => setTimeout(r, delayMs));
    await route.fulfill({
      json: {
        title: 'Playlist Prefetch',
        videos: [
          { title: 'Item 1', url: 'https://youtube.com/watch?v=1' },
          { title: 'Item 2', url: 'https://youtube.com/watch?v=2' },
        ],
      },
    });
  });
  return calls;
}

test.describe('Análise rápida - prefetch frontend', () => {
  test('digitar URL completa dispara análise sozinha (debounce ~600ms) e clique posterior não duplica', async ({ page }) => {
    const calls = mockAnalyze(page);
    await page.goto('/');
    const input = page.locator('input.search-input');
    const t0 = Date.now();
    await input.fill(VIDEO_URL);

    await expect(page.locator('input.meta-input')).toHaveValue(VIDEO_TITLE, { timeout: 5000 });
    expect(calls.video).toBe(1);
    // debounce: primeira chamada só após ~600ms da digitação; resultado bem antes do clique
    expect(calls.firstVideoAt - t0).toBeGreaterThanOrEqual(500);
    expect(Date.now() - t0).toBeLessThan(4000);

    await page.locator('.btn-primary:has-text("Analisar")').click();
    await page.waitForTimeout(1000);
    expect(calls.video).toBe(1);
    await page.screenshot({ path: 'e2e-screenshots/12-prefetch-video.png', fullPage: true });
  });

  test('ID incompleto não dispara; completar o ID dispara', async ({ page }) => {
    const calls = mockAnalyze(page);
    await page.goto('/');
    await page.locator('input.search-input').fill('https://youtu.be/dQw4w9');
    await page.waitForTimeout(1100);
    expect(calls.video).toBe(0);

    await page.locator('input.search-input').fill(VIDEO_URL);
    await expect(page.locator('input.meta-input')).toHaveValue(VIDEO_TITLE, { timeout: 5000 });
    expect(calls.video).toBe(1);
  });

  test('botão Colar analisa na hora e o timer do debounce não repete nem apaga o resultado', async ({ page }) => {
    await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
    const calls = mockAnalyze(page, 150);
    await page.goto('/');
    await page.locator('input.search-input').click();
    await page.evaluate((u) => navigator.clipboard.writeText(u), VIDEO_URL);
    await page.locator('button:has-text("Colar")').click();

    await expect(page.locator('input.meta-input')).toHaveValue(VIDEO_TITLE, { timeout: 5000 });
    expect(calls.video).toBe(1);
    // regressão stale-closure: timer de 600ms do render do paste não pode reanalisar
    await page.waitForTimeout(1200);
    expect(calls.video).toBe(1);
    await expect(page.locator('input.meta-input')).toHaveValue(VIDEO_TITLE);
  });

  test('X limpa analyzedFor: recolar a mesma URL analisa de novo', async ({ page }) => {
    const calls = mockAnalyze(page, 100);
    await page.goto('/');
    const input = page.locator('input.search-input');
    await input.fill(VIDEO_URL);
    await expect(page.locator('input.meta-input')).toHaveValue(VIDEO_TITLE, { timeout: 5000 });
    expect(calls.video).toBe(1);

    await page.getByRole('button', { name: 'Limpar campo' }).click();
    await input.fill(VIDEO_URL);
    await page.waitForTimeout(1200);
    expect(calls.video).toBe(2);
  });

  test('playlist: URL completa dispara análise sozinha, sem clique', async ({ page }) => {
    const calls = mockAnalyze(page, 150);
    await page.goto('/');
    await page.getByRole('tab', { name: /Playlist/ }).click();
    await page.locator('input.search-input').fill(PLAYLIST_URL);

    await expect(page.locator('h3:has-text("Playlist Prefetch")')).toBeVisible({ timeout: 5000 });
    expect(calls.playlist).toBe(1);
    await expect(page.locator('.playlist-item-row input[type="checkbox"]')).toHaveCount(2);
    await page.screenshot({ path: 'e2e-screenshots/13-prefetch-playlist.png', fullPage: true });
  });
});
