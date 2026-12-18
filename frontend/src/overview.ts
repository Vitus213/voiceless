import { api, humanError } from './api.js';
import { backendLabel, btn, pageHead, storage } from './controls.js';
import { h, toast } from './dom.js';
import { live } from './console.js';
import { locale, t } from './i18n';

type Counts = { characters: number; records: number; duration_seconds: number };
type Stats = {
  totals: Counts;
  today: string;
  window_totals: Counts;
  weeks: { current: Counts; previous: Counts };
  manual_typing_calendar: { today: string; voice_characters_today: number };
  days: number;
  daily: (Counts & { date: string })[];
  streak_current: number;
  streak_longest: number;
  active_days: number;
  providers: Record<string, number>;
  manual_typing: Record<string, { manual_chars: number; paste_chars?: number }>;
};
type RecentRecord = {
  created_at: string;
  final_text: string;
  character_count: number | null;
  asr_provider: string | null;
};
type CalendarDay = { date: Date; key: string; voice: Counts };

const DAY_MS = 86_400_000;
const RANGES = [90, 182, 365];
const ZERO_COUNTS: Counts = { characters: 0, records: 0, duration_seconds: 0 };
const number = new Intl.NumberFormat(locale);
const calendarMonth = new Intl.DateTimeFormat(locale, { month: 'short', timeZone: 'UTC' });
const clock = new Intl.DateTimeFormat(locale, {
  month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit',
  hourCycle: 'h23', timeZone: 'UTC',
});

function duration(seconds: number) {
  const rounded = Number.isFinite(seconds) ? Math.max(0, Math.round(seconds)) : 0;
  const minutes = Math.floor(rounded / 60);
  const ss = String(rounded % 60).padStart(2, '0');
  if (minutes < 60) return `${minutes}:${ss}`;
  return `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, '0')}:${ss}`;
}

const chars = (count: number) => t(`${number.format(count)} 字`);
const dictations = (count: number) => t(`${number.format(count)} 次`);
const days = (count: number) => t(`${number.format(count)} 天`);

function card(title: string, ...children: (HTMLElement | null)[]) {
  return h('section', { class: 'inset overview-card', 'aria-label': title },
    h('h2', { text: title }), ...children);
}

function readout(label: string, value: string) {
  return h('div', {}, h('dt', { text: label }), h('dd', { text: value }));
}

function cards(stats: Stats, today: CalendarDay) {
  const { current: week, previous } = stats.weeks;
  const lastWeek = previous.characters;
  // Match Rust's rounding when a decrease is exactly half a percent.
  const change = lastWeek ? 100 * (week.characters - lastWeek) / lastWeek : 0;
  const roundedChange = Math.sign(change) * Math.round(Math.abs(change));
  const signedChange = roundedChange > 0 ? `+${roundedChange}` : String(roundedChange);
  const hostDay = stats.manual_typing_calendar;
  const typing = stats.manual_typing[hostDay.today];
  const manual = typing?.manual_chars;
  // Pasted characters are their own readout under the manual one. A day with a
  // bucket but no `paste_chars` (an older bridge) reads as zero, like the other counters.
  const paste = typing ? (typing.paste_chars ?? 0) : undefined;
  const input = hostDay.voice_characters_today + (manual ?? 0);
  const share = manual !== undefined && input ? `${Math.round(100 * hostDay.voice_characters_today / input)}%` : '—';
  const totals = stats.totals;
  const speed = totals.duration_seconds > 5 ? Math.round(60 * totals.characters / totals.duration_seconds) : null;
  const savedMinutes = Math.round(Math.max(0, totals.characters / 45 - totals.duration_seconds / 60));
  return [
    card(t('今日'), h('dl', { class: 'overview-readouts' },
      readout(t('语音（浏览器时区）'), chars(today.voice.characters)),
      readout(t('手动打字（主机时区）'), manual === undefined ? '—' : chars(manual)),
      readout(t('粘贴（主机时区）'), paste === undefined ? '—' : chars(paste)),
      readout(t('语音占比（主机时区）'), share)),
    h('p', { class: 'overview-secondary', text: `${dictations(today.voice.records)} · ${duration(today.voice.duration_seconds)}` }),
    h('p', { class: 'overview-secondary', text: t(`主机日期 ${hostDay.today}`) })),
    card(t('近 7 天'), h('p', { class: 'overview-value', text: chars(week.characters) }),
      h('p', { class: 'overview-secondary' }, dictations(week.records),
        h('span', {
          class: roundedChange > 0 ? 'chip ok' : 'chip',
          text: lastWeek ? t(`较前 7 天 ${signedChange}%`) : t(`前 7 天 ${chars(lastWeek)}`),
        }))),
    card(t('连续天数'), h('p', { class: 'overview-value', text: days(stats.streak_current) }),
      h('p', { class: 'overview-secondary' }, t(`最长 ${number.format(stats.streak_longest)} 天`), ' · ',
        t(`活跃 ${number.format(stats.active_days)} 天`))),
    card(t('累计'), h('p', { class: 'overview-value', text: chars(totals.characters) }),
      h('p', { class: 'overview-secondary', text: `${duration(totals.duration_seconds)} · ${speed === null ? t('字/分：—') : t(`${number.format(speed)} 字/分`)}` }),
      savedMinutes > 0 ? h('p', { class: 'overview-secondary', text: t(`预计节省 ${number.format(savedMinutes)} 分钟`) }) : null),
  ];
}

function calendarDays(stats: Stats): CalendarDay[] {
  // Walk the server's calendar labels without applying a second UTC offset.
  const today = Date.parse(`${stats.today}T00:00:00Z`);
  const byDate = new Map(stats.daily.map((day) => [day.date, day]));
  return Array.from({ length: stats.days }, (_, index) => {
    const date = new Date(today - (stats.days - 1 - index) * DAY_MS);
    const key = date.toISOString().slice(0, 10);
    return { date, key, voice: byDate.get(key) ?? ZERO_COUNTS };
  });
}

function heatLevel(characters: number, maximum: number) {
  if (characters <= 0) return 0;
  const ratio = characters / maximum;
  if (ratio <= 0.25) return 1;
  if (ratio <= 0.52) return 2;
  if (ratio <= 0.78) return 3;
  return 4;
}

function heatmap(calendar: CalendarDay[], totals: Counts) {
  const chart: HTMLElement = h('div', { class: 'overview-heat-weeks', role: 'group', 'aria-label': t('每日活跃热力图') });
  const padding = calendar[0].date.getUTCDay();
  const maximum = calendar.reduce((max, day) => Math.max(max, day.voice.characters), 1);
  const summary = `${chars(totals.characters)} · ${dictations(totals.records)}`;
  const detail: HTMLElement = h('p', { class: 'overview-secondary', text: summary });
  let lastMonth = -3;
  let week: HTMLElement = h('div', { class: 'overview-heat-week' });
  chart.append(week);
  for (let index = 0; index < padding + calendar.length; index++) {
    const column = Math.floor(index / 7);
    if (index && index % 7 === 0) {
      week = h('div', { class: 'overview-heat-week' });
      chart.append(week);
    }
    const day = calendar[index - padding];
    if (!day) {
      week.append(h('span', { 'aria-hidden': 'true' }));
      continue;
    }
    if ((index === padding || day.date.getUTCDate() === 1) && column >= lastMonth + 3) {
      lastMonth = column;
      week.append(h('span', { class: 'overview-heat-month', 'aria-hidden': 'true', text: calendarMonth.format(day.date) }));
    }
    const characters = day.voice.characters;
    const label = t(`${day.key} · ${number.format(characters)} 字 · ${number.format(day.voice.records)} 次 · ${duration(day.voice.duration_seconds)}`);
    week.append(h('button', {
      class: 'overview-heat-cell', type: 'button', 'data-level': heatLevel(characters, maximum),
      'aria-label': label, 'aria-pressed': 'false', title: label,
    }));
  }

  let pinned: HTMLButtonElement | null = null;
  function showDetail(event: Event) {
    if (event.target instanceof HTMLButtonElement) detail.textContent = event.target.title;
  }
  function resetDetail() {
    const focused = chart.querySelector<HTMLButtonElement>('button:focus-visible');
    detail.textContent = focused?.title ?? pinned?.title ?? summary;
  }
  chart.addEventListener('pointerover', showDetail);
  chart.addEventListener('focusin', showDetail);
  chart.addEventListener('pointerleave', resetDetail);
  chart.addEventListener('focusout', resetDetail);
  chart.addEventListener('click', (event) => {
    if (!(event.target instanceof HTMLButtonElement)) return;
    pinned?.setAttribute('aria-pressed', 'false');
    pinned = pinned === event.target ? null : event.target;
    pinned?.setAttribute('aria-pressed', 'true');
    detail.textContent = pinned?.title ?? summary;
  });

  const weekdays = h('div', { class: 'overview-heat-weekdays', 'aria-hidden': 'true' },
    ['', t('周一'), '', t('周三'), '', t('周五'), ''].map((text) => h('span', { text })));
  const layout = h('div', { class: 'overview-heat-layout' }, weekdays, chart);
  return [layout, detail, h('p', { class: 'overview-secondary', text: t('颜色表示浏览器时区的每日语音字数。') })];
}

function trend(calendar: CalendarDay[]) {
  const recent = calendar.slice(-14);
  const maximum = Math.max(1, ...recent.map((day) => day.voice.characters));
  const title = t('近 14 天字数');
  const chart = h('ol', { class: 'overview-trend', 'aria-label': title }, recent.map(({ date, key, voice }) => {
    const height = voice.characters > 0 ? Math.max(8, Math.round(100 * voice.characters / maximum)) : 0;
    const label = t(`${key} · ${number.format(voice.characters)} 字 · ${number.format(voice.records)} 次`);
    return h('li', { 'aria-label': label, title: label },
      h('div', { class: 'overview-trend-track', 'aria-hidden': 'true' }, h('span', { style: { height: `${height}%` } })),
      h('span', { 'aria-hidden': 'true', text: date.getUTCDate() }));
  }));
  return card(title, chart);
}

function breakdown(providers: Stats['providers']) {
  const title = t('识别后端占比');
  const entries = Object.entries(providers).sort(([a, countA], [b, countB]) => countB - countA || (a < b ? -1 : 1));
  if (!entries.length) return card(title, h('p', { class: 'overview-secondary', text: t('暂无统计') }));
  const total = entries.reduce((sum, [, count]) => sum + count, 0);
  return card(title, h('ul', { class: 'overview-providers' }, entries.map(([provider, count]) => {
    const share = Math.round(100 * count / total);
    return h('li', {}, h('div', {}, h('span', { text: backendLabel(provider) }),
      h('span', { text: `${dictations(count)} · ${share}%` })),
    h('span', { class: 'overview-provider-track', 'aria-hidden': 'true' },
      h('span', { style: { width: `${Math.max(5, share)}%` } })));
  })));
}

function recentDictation(records: RecentRecord[], offset: number) {
  const title = t('最近听写');
  return card(title, h('a', { class: 'overview-history', href: '#history', text: t('查看历史') }),
    records.length ? h('ul', { class: 'overview-recent' }, records.map((record) => {
      const time = new Date(Date.parse(record.created_at) + offset * 60_000);
      const label = Number.isNaN(time.getTime()) ? '' : clock.format(time);
      const copy = btn('copy', t('复制'), { async onclick() {
        try {
          await navigator.clipboard.writeText(record.final_text);
          toast(t('已复制'), 'ok');
        } catch {
          toast(t('复制失败，请选中文字后手动复制'), 'warn');
        }
      } });
      return h('li', {}, h('div', {},
        h('p', { class: 'overview-transcript', title: record.final_text, text: record.final_text }),
        h('p', { class: 'overview-secondary' },
          label ? h('time', { datetime: record.created_at, text: `${label} · ` }) : null,
          `${chars(record.character_count ?? 0)} · ${backendLabel(record.asr_provider)}`)), copy);
    })) : h('p', { class: 'overview-secondary', text: t('暂无记录') }));
}

/** Statistics and the latest dictations share the shell's authenticated event stream. */
export function OverviewPage() {
  const stored = storage.get('overviewDays', 182);
  let range = RANGES.includes(stored) ? stored : 182;
  let request = 0;
  let recentRequest = 0;
  let pending = 0;
  let unsubscribe: (() => void) | undefined;
  const today = h('div', { class: 'overview-today' });
  const metrics = h('div', { class: 'overview-metrics' });
  const heat = h('div');
  const charts = h('div', { class: 'grid-2 overview-charts' });
  const recent = h('div', { class: 'overview-results' });
  const status = h('p', { class: 'overview-secondary', role: 'status', text: t('正在读取统计') });
  const title = t('活跃度');
  const ranges = [t('90 天'), t('半年'), t('全年')];
  const buttons: HTMLButtonElement[] = RANGES.map((value, index) => h('button', {
    type: 'button', class: 'ibtn btn', 'aria-pressed': String(value === range),
    text: ranges[index],
    onclick() {
      if (range === value) return;
      range = value;
      storage.set('overviewDays', value);
      buttons.forEach((button, buttonIndex) => button.setAttribute('aria-pressed', String(buttonIndex === index)));
      refreshStats();
    },
  }));
  const activity = h('section', { class: 'inset overview-card', 'aria-label': title, hidden: true },
    h('div', { class: 'overview-activity-head' }, h('h2', { text: title }),
      h('div', { class: 'overview-ranges', role: 'group', 'aria-label': t('统计范围') }, buttons)), heat);
  const dashboard = h('div', { class: 'overview-dashboard' }, today, recent, metrics, activity, charts);

  function refreshStats() {
    const version = ++request;
    const tz = -new Date().getTimezoneOffset();
    // Refresh either section as soon as its request settles. A slow or failed
    // read of one source should leave the other source available.
    void api(`/api/stats?days=${range}&tz=${tz}`, { quiet: true }).then((stats: Stats) => {
      // An older request may finish after a range change or after navigation.
      if (version !== request) return;
      const calendar = calendarDays(stats);
      const [daily, ...summary] = cards(stats, calendar.at(-1)!);
      today.replaceChildren(daily);
      metrics.replaceChildren(...summary);
      heat.replaceChildren(...heatmap(calendar, stats.window_totals));
      charts.replaceChildren(trend(calendar), breakdown(stats.providers));
      activity.hidden = false;
      status.textContent = '';
    }).catch((error) => {
      if (version === request) status.textContent = t(`读取统计失败：${humanError(error)}`);
    });
  }

  function refresh() {
    refreshStats();
    const version = ++recentRequest;
    const tz = -new Date().getTimezoneOffset();
    void api('/api/records?limit=6&recent=true', { quiet: true }).then(({ records }: { records: RecentRecord[] }) => {
      if (version === recentRequest) recent.replaceChildren(recentDictation(records, tz));
    }).catch((error) => {
      if (version !== recentRequest) return;
      recent.replaceChildren(card(t('最近听写'), h('p', {
        class: 'overview-secondary', role: 'status', text: t(`读取最近听写失败：${humanError(error)}`),
      })));
    });
  }

  function schedule() {
    pending ||= requestAnimationFrame(() => {
      pending = 0;
      refresh();
    });
  }

  return {
    mount(view: HTMLElement) {
      view.append(pageHead(t('总览')), status, dashboard);
      unsubscribe = live.subscribe((event: { type: string }) => {
        if (event.type === 'session' || event.type === 'completed' || event.type === 'snapshot') schedule();
      });
      schedule();
    },
    unmount() {
      cancelAnimationFrame(pending);
      unsubscribe?.();
      request++;
      recentRequest++;
    },
  };
}
