import { h } from './dom.js';
import { t } from './i18n';

export const pageSize = 24;

export function transcriptRange(onchange: () => void) {
  const select = h('select', { class: 'inpt', 'aria-label': t('片段范围'), onchange }) as HTMLSelectElement;
  function update(count: number, value = select.value) {
    select.hidden = count <= pageSize;
    select.replaceChildren();
    if (select.hidden) return;
    for (let i = 0; i < count; i += pageSize) {
      select.append(new Option(`${i + 1}–${Math.min(i + pageSize, count)} / ${count}`, String(i)));
    }
    select.append(new Option(t('显示全文'), 'all'));
    if (value === 'all' || (value && Number(value) < count)) select.value = value;
  }
  return { select, update, get full() { return select.value === 'all'; }, get offset() { return Number(select.value) || 0; } };
}
