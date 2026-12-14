#!/usr/bin/env python3
"""Compare Linux console builds on the same synthetic history. No models required."""

import argparse
from contextlib import closing
import http.client
import io
import json
import os
from pathlib import Path
import re
import sqlite3
from statistics import median
import subprocess
import tempfile
import time
import zipfile


RECORD = '00000000-0000-4000-8000-000000000000'
SIZE = 64 * 1024 * 1024


def seed(root):
    audio = root / 'sample.wav'
    with audio.open('wb') as output:
        output.truncate(SIZE)
    with closing(sqlite3.connect(root / 'voiceless/history.sqlite3')) as db, db:
        db.executemany('''
            INSERT INTO recognition_history
            (id, created_at, raw_text, final_text, status, character_count,
             processing_mode, asr_provider, audio_path)
            VALUES (?, strftime('%Y-%m-%dT%H:%M:%SZ','now',?), ?, ?, 'completed',
                    256, 'quick', 'local-offline', ?)
        ''', ((RECORD[:-5] + f'{i:05}', f'-{i % 365} days', '测' * 256, '试' * 256,
               str(audio) if i == 0 else None) for i in range(5000)))


def measure(client, pid):
    def peak():
        status = Path(f'/proc/{pid}/status').read_text()
        return int(re.search(r'VmHWM:\s+(\d+)', status)[1])

    client.request('GET', '/')
    token = re.search(r'name="voiceless-token" content="([a-f0-9]+)"',
                      client.getresponse().read().decode())[1]
    headers = {'X-Voiceless-Token': token, 'Content-Type': 'application/json'}
    result = {'initial_peak_kib': peak()}

    def sample(path, count, body=None, **extra):
        payload = json.dumps(body) if body else None
        times = []
        for _ in range(count):
            start = time.perf_counter_ns()
            client.request('POST' if payload else 'GET', '/api/' + path, payload, headers | extra)
            response = client.getresponse()
            data = response.read()
            times.append((time.perf_counter_ns() - start) / 1e6)
            if response.status != (206 if 'Range' in extra else 200):
                raise RuntimeError(f'{path} returned HTTP {response.status}')
        name = path.partition('?')[0] if not extra else 'audio'
        result[name] = {'median_ms': round(median(times), 3), 'peak_kib': peak()}
        return data

    chunk = sample('audio/' + RECORD, 5, Range='bytes=50000000-50004095')
    assert chunk == bytes(4096)
    stats = json.loads(sample('stats?days=182&tz=480', 7))
    assert stats['totals']['records'] == 5000
    records = json.loads(sample('records?limit=1000', 5))
    assert len(records['records']) == 1000
    correction = json.loads(sample('corrections', 3, {
        'original': '啊' * 1996 + '你好世界', 'corrected': '啊' * 1996 + '你好世间',
    }))
    assert correction['suggestions'] == [{'from': '好世界', 'to': '好世间'}]
    data = sample('history/export', 1, {
        'format': 'json', 'include_audio': True, 'ids': [RECORD], 'filter': {'mode': 'quick'},
    })
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        assert archive.testzip() is None
        document, audio = archive.namelist()
        row, = json.loads(archive.read(document))
        assert row['id'] == RECORD and row['audio_file'] == audio
        assert audio.startswith('audio/0001-') and archive.getinfo(audio).file_size == SIZE
    return result


def run(binary, root):
    env = dict(os.environ, XDG_DATA_HOME=root, XDG_CONFIG_HOME=root, XDG_CACHE_HOME=root)
    with subprocess.Popen([binary, 'history', 'serve', '--port', '0'], env=env,
                          stdout=subprocess.PIPE, text=True) as server:
        try:
            address = server.stdout.readline().split('http://')[1].strip().rstrip('/')
            seed(root)
            with closing(http.client.HTTPConnection(address, timeout=30)) as client:
                return measure(client, server.pid)
        finally:
            server.terminate()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error('Run without -O to keep the response checks enabled.')
    parser.add_argument('binary', nargs='+', type=Path)
    parser.add_argument('--check-export-memory', action='store_true',
                        help='require less than 16 MiB additional peak during the 64 MiB export')
    args = parser.parse_args()
    for binary in args.binary:
        with tempfile.TemporaryDirectory() as root:
            result = run(binary.resolve(), Path(root))
            print(json.dumps({'binary': str(binary), **result}), flush=True)
            if args.check_export_memory:
                growth = result['history/export']['peak_kib'] - result['corrections']['peak_kib']
                assert growth < 16 * 1024, f'export increased server VmHWM by {growth} KiB'
