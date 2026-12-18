import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { expect, test, withConsole } from './console';
import { fakeConsole } from './fake-api';

test.use({ timezoneId: 'UTC' });

const today = () => new Date().toISOString().slice(0, 10);
const transcript = '甲乙丙丁';

async function seedOverview(root: string, includeLegacy = false) {
  const data = join(root, 'data', 'voiceless');
  await mkdir(data, { recursive: true });
  const db = new DatabaseSync(join(data, 'history.sqlite3'));
  try {
    // Let the console migrate a library created by an older release.
    db.exec(`CREATE TABLE recognition_history (
      id TEXT PRIMARY KEY, created_at TEXT NOT NULL, duration_seconds REAL,
      raw_text TEXT NOT NULL, processing_mode TEXT, processed_text TEXT, final_text TEXT NOT NULL,
      status TEXT NOT NULL, character_count INTEGER, asr_provider TEXT, asr_model TEXT, audio_path TEXT
    ); PRAGMA user_version = 2;`);
    const insert = db.prepare(`INSERT INTO recognition_history
      (id, created_at, duration_seconds, raw_text, processing_mode, final_text,
       status, character_count, asr_provider) VALUES (?, ?, ?, '原始文字', 'quick', ?, 'completed', ?, ?)`);
    const previousWeek = new Date(Date.now() - 8 * 86_400_000).toISOString().slice(0, 10);
    insert.run('newest', `${today()}T00:00:00Z`, 8, transcript, 4, 'local-offline');
    insert.run('older', `${previousWeek}T00:00:00Z`, 4, '甲乙', 2, 'cloud-realtime');
    if (includeLegacy) {
      insert.run('legacy', `${today()}T00:01:00Z`, null, '没有字数的旧记录', null, 'legacy-engine');
    }
  } finally {
    db.close();
  }
  await writeFile(join(data, 'typing_stats.json'), JSON.stringify({
    // `paste_chars` is reported on its own and never enters the manual total (1 + 3 = 4).
    days: { [today()]: { ime_chars: 1, direct_chars: 3, commits: 1, paste_chars: 250 } },
  }));
}

test('overview shows local usage, accessible ranges and copies the latest dictation', async ({ page, context }) => {
  await withConsole(async (url) => {
    await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: new URL(url).origin });
    await page.goto(url);
    await expect(page.getByRole('heading', { name: '实时' })).toBeVisible();
    const nav = page.getByRole('navigation', { name: '控制台' });
    const overview = nav.getByRole('link', { name: '总览' });
    await expect(nav.getByRole('link').first()).toHaveAccessibleName('总览');
    await overview.click();
    await expect(page.getByRole('heading', { name: '总览' })).toBeVisible();
    await expect(overview).toHaveAttribute('aria-current', 'page');

    const todayCard = page.getByRole('region', { name: '今日', exact: true });
    await expect(todayCard.getByText('4 字', { exact: true })).toHaveCount(2);
    await expect(todayCard.getByText('50%', { exact: true })).toBeVisible();
    // Pasted characters are their own readout under the manual one, apart from the voice share.
    await expect(todayCard.getByRole('definition')).toHaveText([
      '4 字', '4 字', '250 字', '50%',
    ]);
    await expect(todayCard.getByRole('term')).toHaveText([
      '语音（浏览器时区）', '手动打字（主机时区）', '粘贴（主机时区）', '语音占比（主机时区）',
    ]);
    await expect(page.getByRole('region', { name: '近 7 天', exact: true })).toContainText('+100%');
    await expect(page.getByRole('region', { name: '连续天数' })).toContainText('最长 1 天');
    const total = page.getByRole('region', { name: '累计', exact: true });
    await expect(total).toContainText('6 字');
    await expect(total).toContainText('0:12');
    await expect(total).toContainText('30 字/分');
    await expect(page.getByRole('list', { name: '近 14 天字数' }).getByRole('listitem')).toHaveCount(14);
    await expect(page.getByRole('region', { name: '识别后端占比' })).toContainText('50%');

    const heatmap = page.getByRole('group', { name: '每日活跃热力图' });
    await expect(heatmap.getByRole('button')).toHaveCount(182);
    await page.getByRole('button', { name: '90 天', exact: true }).click();
    await expect(heatmap.getByRole('button')).toHaveCount(90);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole('button', { name: '全年', exact: true }).click();
    await expect(heatmap.getByRole('button')).toHaveCount(365);
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);

    const todayCell = heatmap.getByRole('button', { name: `${today()} · 4 字 · 1 次 · 0:08`, exact: true });
    const cells = heatmap.getByRole('button');
    await cells.nth(363).focus();
    await page.keyboard.press('Tab');
    await expect(todayCell).toBeFocused();
    await expect(todayCell).toHaveAttribute('data-level', '4');

    const recent = page.getByRole('region', { name: '最近听写' });
    await expect(recent.getByText(transcript, { exact: true })).toBeVisible();
    await recent.getByRole('button', { name: '复制', exact: true }).first().click();
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(transcript);
  }, { daemon: false, prepare: seedOverview, env: { TZ: 'UTC' } });
});

test('changing periods with the keyboard preserves recent results and ignores a late response', async ({ page, consoleUrl }) => {
  const pending = Promise.withResolvers<void>();
  await page.route('**/api/stats?days=90&*', async (route) => {
    const response = await route.fetch();
    await pending.promise;
    await route.fulfill({ response });
  });
  await page.goto(`${consoleUrl}#overview`);
  const recent = page.getByRole('region', { name: '最近听写' });
  await expect(recent).toBeVisible();
  let reads = 0;
  page.on('request', request => { if (request.url().includes('/api/records?')) reads++; });
  const slow = page.waitForRequest('**/api/stats?days=90&*');
  await page.getByRole('button', { name: '90 天' }).press('Enter');
  await slow;
  const year = page.getByRole('button', { name: '全年' });
  await year.press('Space');
  const cells = page.getByRole('group', { name: '每日活跃热力图' }).getByRole('button');
  await expect(cells).toHaveCount(365);
  const finished = page.waitForResponse('**/api/stats?days=90&*');
  pending.resolve();
  await (await finished).finished();
  await expect(year).toBeFocused();
  await expect(cells).toHaveCount(365);
  expect(reads).toBe(0);
});
test('overview reads a legacy record whose stored character count is NULL', async ({ page }) => {
  await withConsole(async (url) => {
    const results = page.waitForResponse(response => new URL(response.url()).pathname === '/api/records');
    await page.goto(`${url}#overview`);
    await expect(page.getByRole('region', { name: '最近听写' }).getByText('没有字数的旧记录')).toBeVisible();
    const { records } = await (await results).json();
    expect(records[0]).toMatchObject({ id: 'legacy', character_count: 0 });
    expect(records[0]).not.toHaveProperty('raw_text');
    await expect(page.getByRole('region', { name: '累计' })).toContainText('6 字');
  }, { daemon: false, prepare: (root) => seedOverview(root, true), env: { TZ: 'UTC' } });
});

test('overview renders statistics when recent records fail', async ({ page }) => {
  await withConsole(async (url) => {
    await page.route('**/api/records?*', (route) => route.fulfill({ status: 500, json: { error: 'records unavailable' } }));
    await page.goto(`${url}#overview`);
    await expect(page.getByRole('region', { name: '累计' })).toContainText('6 字');
    await expect(page.getByRole('region', { name: '最近听写' })).toContainText('records unavailable');
  }, { daemon: false, prepare: seedOverview, env: { TZ: 'UTC' } });
});

test('overview refreshes statistics and recent dictations on completion and SSE snapshots', async ({ page, consoleUrl }) => {
  const runtimeId = 'overview-runtime';
  let count = 0;
  const status = { runtime_id: runtimeId, event_sequence: 1, state: 'idle', configured: true };
  const hostDate = new Date(Date.now() + 86_400_000).toISOString().slice(0, 10);
  const fake = await fakeConsole(consoleUrl, {
    token: () => 'overview-token',
    snapshot: () => status,
    answer(path) {
      if (path === '/api/status') return status;
      if (path === '/api/stats') {
        const totals = { records: count, characters: 4 * count, duration_seconds: 8 * count };
        return {
          days: 182, tz_offset_minutes: 0, today: today(), totals, window_totals: totals,
          daily: count ? [{ date: today(), ...totals }] : [],
          streak_current: Number(count > 0), streak_longest: Number(count > 0), active_days: Number(count > 0),
          providers: { aa: 8, bb: 4, cc: 3, dd: 3, constructor: 2 }, modes: {},
          weeks: { current: totals, previous: { records: 0, characters: 0, duration_seconds: 0 } },
          // No `paste_chars` in this payload: an older console reads as zero paste.
          manual_typing: {
            [today()]: { manual_chars: 100 },
            [hostDate]: { manual_chars: 12 },
          },
          manual_typing_calendar: { today: hostDate, voice_characters_today: 4 },
        };
      }
      if (path === '/api/records') return {
        records: count ? [{ id: 'newest', final_text: count === 1 ? transcript : `最新 ${count}`, created_at: `${today()}T00:00:00Z`, character_count: 4 }] : [],
        next_cursor: null,
      };
      return [];
    },
  });
  try {
    const snapshot = page.waitForEvent('response', (response) => new URL(response.url()).pathname === '/api/events');
    await page.goto(`${fake.url}#overview`);
    await snapshot;
    await expect(page.getByRole('heading', { name: '总览' })).toBeVisible();
    const recent = page.getByRole('region', { name: '最近听写' });
    await expect(recent.getByText('暂无记录')).toBeVisible();
    count = 1;
    fake.push({ type: 'completed', runtime_id: runtimeId, event_sequence: 2 });
    await expect(recent.getByText(transcript, { exact: true })).toBeVisible();
    await expect(page.getByRole('region', { name: '今日', exact: true })).toContainText('4 字');

    const reconnected = page.waitForEvent('response', (response) => new URL(response.url()).pathname === '/api/events');
    fake.drop();
    count = 2;
    status.event_sequence = 3;
    await reconnected;
    await expect(recent.getByText('最新 2', { exact: true })).toBeVisible();
    await expect(page.getByRole('region', { name: '今日', exact: true })).toContainText('8 字');

    count = 3;
    status.event_sequence = 4;
    fake.push({ type: 'snapshot', status, default_mode: 'quick' });
    await expect(recent.getByText('最新 3', { exact: true })).toBeVisible();
    const todayCard = page.getByRole('region', { name: '今日', exact: true });
    await expect(todayCard.getByText('12 字', { exact: true })).toHaveCount(2);
    await expect(todayCard).toContainText(hostDate);
    await expect(todayCard).toContainText('25%');
    await expect(todayCard.getByText('0 字', { exact: true })).toHaveCount(1);
    await expect(page.getByRole('group', { name: '每日活跃热力图' }).getByRole('button', {
      name: `${today()} · 12 字 · 3 次 · 0:24`, exact: true,
    })).toBeVisible();
    await expect(page.getByRole('region', { name: '近 7 天', exact: true })).toContainText('前 7 天 0 字');
    const breakdown = page.getByRole('region', { name: '识别后端占比' });
    await expect(breakdown.getByRole('listitem')).toHaveCount(5);
    await expect(breakdown.getByRole('listitem').last()).toContainText('10%');
    await expect(breakdown.getByRole('listitem').last()).toContainText('constructor');
  } finally {
    await fake.close();
  }
});
