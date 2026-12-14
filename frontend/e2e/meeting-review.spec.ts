import { createServer } from 'node:http';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { once } from 'node:events';
import { test, expect, withConsole } from './console';

test('meeting-review keeps drafts and consent in transcript order across ranges', async ({ page }) => {
  const id = 'abcde001-2345-6789-abcd-ef0123456789';
  await withConsole<string>(async url => {
    await page.addInitScript(() => localStorage.setItem('voiceless.locale', JSON.stringify('zh')));
    await page.goto(`${url}?meeting=${id}#meeting-review`);
    const range = page.getByRole('combobox', { name: '片段范围' });
    const texts = page.getByLabel('段落文本');
    const speakers = page.getByRole('textbox', { name: /说话人 ·/ });
    const confirmed = page.getByLabel('保存此段的人工标注');
    const select = page.getByLabel('选择此段用于整理');
    const save = page.getByRole('button', { name: '保存校对' });
    const local = page.getByRole('button', { name: '从所选段落提取本地要点' });
    await expect(page.getByLabel('会议标题')).toHaveValue('Long review');
    await expect(texts).toHaveCount(24);
    await texts.first().fill('First correction');
    await speakers.first().fill('Robin');
    await range.focus();
    await range.press('ArrowDown');
    await expect(texts.first()).toHaveValue('Private 24');
    await range.selectOption('48');
    await expect(texts).toHaveCount(3);
    await texts.last().fill('Final correction');
    await speakers.last().fill('Temporary');
    await confirmed.last().uncheck();
    page.once('dialog', dialog => dialog.accept('Morgan'));
    await page.getByRole('button', { name: '重命名说话人 · Alice' }).click();
    await expect(speakers.last()).toHaveValue('Morgan');
    await expect(confirmed.last()).toBeChecked();
    await page.route(`**/api/meetings/${id}/review`, route => route.fulfill({ status: 409, json: { error: 'Concurrent change' } }), { times: 1 });
    await save.click();
    await expect(save).toBeEnabled();
    await range.selectOption('0');
    await expect(texts.first()).toHaveValue('First correction');
    await expect(speakers.first()).toHaveValue('Robin');
    await expect(speakers.nth(1)).toHaveValue('Morgan');
    await range.selectOption('48');
    await expect(texts.last()).toHaveValue('Final correction');
    await select.last().check();
    await expect(local).toBeDisabled();
    await save.click();
    await expect(save).toBeDisabled();
    await expect(range).toHaveValue('48');
    await expect(confirmed.last()).not.toBeChecked();
    await select.last().check();
    await range.selectOption('0');
    await select.first().check();
    await texts.first().fill('Uncommitted');
    await expect(local).toBeDisabled();
    await texts.first().fill('First correction');
    await expect(save).toBeDisabled();
    await range.selectOption('all');
    await expect(texts).toHaveCount(51);
    await expect(select.last()).toBeChecked();
    await expect(speakers.nth(33)).toHaveValue('Morgan');
    const consent = page.waitForEvent('dialog');
    const click = page.getByRole('button', { name: '发送所选段落并生成要点' }).click();
    const dialog = await consent;
    const message = dialog.message();
    await dialog.dismiss();
    await click;
    expect(message).toContain('First correction\n\nFinal correction');
    expect(message).not.toContain('Private');
    await local.click();
    await expect(page.getByLabel('校对要点')).toHaveValue('• First correction\n• Final correction');
    const download = page.waitForEvent('download');
    await page.getByRole('button', { name: '导出会议 JSON' }).click();
    const file = await download;
    const saved = JSON.parse(await readFile((await file.path())!, 'utf8'));
    expect(saved.highlights.segments).toEqual(['microphone-0', 'microphone-50']);
    expect(saved.paragraphs).toHaveLength(51);
    expect(saved.paragraphs[0]).toMatchObject({ original: 'Private 0', speaker: 'Robin', text: 'First correction' });
    expect(saved.paragraphs[33]).toMatchObject({ speaker: 'Morgan', speaker_source: 'manual' });
    expect(saved.paragraphs[50]).toMatchObject({ speaker: 'Morgan', text: 'Final correction' });
  }, { daemon: false, prepare: async root => {
    const config = join(root, 'config', 'voiceless');
    await mkdir(config, { recursive: true });
    await writeFile(join(config, 'config.toml'), '[processing]\nprovider = "ollama"\nmodel = "review"\nbase_url = "http://127.0.0.1:1"\n', { mode: 0o600 });
    const meetings = join(root, 'data', 'voiceless', 'meetings');
    for (const [key, date] of [[id, '2026-01-01'], ['abcde002-2345-6789-abcd-ef0123456789', '2026-02-01']]) {
      await mkdir(join(meetings, key), { recursive: true });
      await writeFile(join(meetings, key, 'meeting.json'), JSON.stringify({ version: 1, id: key, state: 'completed', pid: 1, started_at: `${date}T00:00:00Z`,
        tracks: [{ kind: 'microphone', node: 'mic', label: 'Mic', status: 'finalized', committed_bytes: 51*32000 }] }));
    }
    const dir = join(meetings, id);
    await writeFile(join(dir, 'review.json'), JSON.stringify({ meeting_id: id, revision: 1, title: 'Long review', sources: [], highlights: null,
      paragraphs: Array.from({ length: 51 }, (_, i) => ({ id: `microphone-${i}`, track: 'microphone', start: 16000*i, end: 16000*(i+1), original: `Private ${i}`, text: `Private ${i}`, speaker: 'Alice', speaker_source: 'local-pitch' })) }));
  } });
});

// A real console over an isolated capture journal and a previously saved
// review. The provider binds loopback only and receives no credentials.
test('meeting-review corrects saved paragraphs and sends only the explicitly selected excerpt', async ({ page }) => {
  const requests: string[] = [];
  const service = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    requests.push(Buffer.concat(chunks).toString());
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ message: { content: 'Reviewed remote result' } }));
  });
  const ready = once(service, 'listening');
  service.listen(0, '127.0.0.1');
  await ready;
  try {
    const address = service.address();
    if (!address || typeof address === 'string') throw Error('Missing loopback provider');
    const endpoint = `http://127.0.0.1:${address.port}`;
    const id = 'abcdef01-2345-6789-abcd-ef0123456789';
    await withConsole<string>(async url => {
      await page.addInitScript(() => localStorage.setItem('voiceless.locale', JSON.stringify('zh')));
      await page.goto(`${url}#meeting-review`);
      const title = page.getByLabel('会议标题');
      await expect(title).toHaveValue('Draft');
      const audio = page.locator('audio');
      await page.getByRole('button', { name: '麦克风 0:01.00–0:02.00' }).click();
      await expect.poll(() => audio.evaluate(el => (el as HTMLAudioElement).currentTime)).toBeGreaterThanOrEqual(1);
      await title.fill('Private project title');
      await page.getByLabel('段落文本').nth(1).fill('Approved excerpt');
      await page.getByRole('textbox', { name: '说话人 · 人工标注' }).nth(1).fill('Robin');
      await page.getByRole('button', { name: '保存校对' }).click();
      await expect(page.getByRole('button', { name: '保存校对' })).toBeDisabled();
      const select = page.getByLabel('选择此段用于整理').nth(1);
      await select.check();
      await page.getByRole('button', { name: '从所选段落提取本地要点' }).click();
      await expect(page.getByLabel('校对要点')).toHaveValue('• Approved excerpt');
      const code = await page.evaluate(async ({ id, endpoint }) => {
        const path = `/api/meetings/${id}/review`;
        const headers = { 'X-Voiceless-Token': document.querySelector<HTMLMetaElement>('meta[name="voiceless-token"]')!.content, 'Content-Type': 'application/json' };
        const { review } = await (await fetch(path, { headers })).json();
        return (await fetch(path, { method: 'POST', headers, body: JSON.stringify({ revision: review.revision, action: 'remote', segments: ['microphone-1'], consent: false, destination: { provider: 'ollama', endpoint, model: 'review' } }) })).status;
      }, { id, endpoint });
      expect(code).toBe(403);
      expect(requests).toEqual([]);
      await select.check();
      page.once('dialog', d => d.dismiss());
      await page.getByRole('button', { name: '发送所选段落并生成要点' }).click();
      expect(requests).toEqual([]);
      page.once('dialog', async d => { expect(d.message()).toContain('Approved excerpt'); expect(d.message()).toContain(endpoint); await d.accept(); });
      await page.getByRole('button', { name: '发送所选段落并生成要点' }).click();
      const highlights = page.getByLabel('校对要点');
      await expect(highlights).toHaveValue('Reviewed remote result');
      expect(requests).toHaveLength(1);
      expect(requests[0]).toContain('Approved excerpt');
      for (const privateText of ['Private project title', 'Private paragraph', 'Before editing', 'Alice']) expect(requests[0]).not.toContain(privateText);
      await highlights.fill('Final highlights');
      await page.getByRole('button', { name: '保存校对' }).click();
      const download = page.waitForEvent('download');
      await page.getByRole('button', { name: '导出会议 JSON' }).click();
      const file = await download;
      const saved = JSON.parse(await readFile((await file.path())!, 'utf8'));
      expect(saved.highlights).toMatchObject({ text: 'Final highlights', generated: 'Reviewed remote result', segments: ['microphone-1'], destination: { endpoint } });
      expect(saved.paragraphs[1]).toMatchObject({ start: 16000, original: 'Before editing', text: 'Approved excerpt', speaker: 'Robin', speaker_source: 'manual' });
      const source = await audio.getAttribute('src');
      const slice = await page.request.get(new URL(source!, url).href, { headers: { Range: 'bytes=32044-32045' } });
      expect(slice.status()).toBe(206);
      expect(await slice.body()).toEqual(Buffer.from([0x34, 0x12]));
    }, { daemon: false, prepare: async root => {
      const dir = join(root, 'data', 'voiceless', 'meetings', id);
      const config = join(root, 'config', 'voiceless');
      await mkdir(dir, { recursive: true, mode: 0o700 });
      await mkdir(config, { recursive: true });
      await writeFile(join(config, 'config.toml'), `[processing]\nprovider = "ollama"\nmodel = "review"\nbase_url = "${endpoint}"\n`, { mode: 0o600 });
      const bytes = 64000;
      const wav = Buffer.alloc(44 + bytes);
      wav.write('RIFF'); wav.writeUInt32LE(bytes+36,4); wav.write('WAVEfmt ',8); wav.writeUInt32LE(16,16);
      wav.writeUInt16LE(1,20); wav.writeUInt16LE(1,22); wav.writeUInt32LE(16000,24); wav.writeUInt32LE(32000,28);
      wav.writeUInt16LE(2,32); wav.writeUInt16LE(16,34); wav.write('data',36); wav.writeUInt32LE(bytes,40); wav.writeUInt16LE(0x1234,32044);
      await writeFile(join(dir,'microphone.wav'), wav, {mode:0o600});
      await writeFile(join(dir,'meeting.json'), JSON.stringify({version:1,id,state:'completed',pid:1,started_at:'2026-01-01T00:00:00Z',tracks:[{kind:'microphone',node:'mic',label:'Mic',status:'finalized',committed_bytes:bytes}]}));
      await writeFile(join(dir,'review.json'), JSON.stringify({ meeting_id:id,revision:1,title:'Draft',sources:[{track:'microphone',job:'seed',model:'fixture',transport:'local'}],highlights:null,
        paragraphs:['Private paragraph','Before editing'].map((text,i) => ({id:`microphone-${i}`,track:'microphone',start:16000*i,end:16000*(i+1),original:text,text,speaker:'Alice',speaker_source:'manual'})) }), {mode:0o600});
    } });
  } finally {
    const closed = once(service, 'close');
    service.close();
    await closed;
  }
});
