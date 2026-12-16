"""Simulate a worker crash between requests without touching any browser."""
import io
import json
from pathlib import Path
import sys
import tempfile
from stdio_host import serve


with tempfile.TemporaryDirectory() as folder:
    marker = Path(folder) / 'calls'
    source, sink = io.BytesIO(), io.BytesIO()
    for number in (1, 2, 3):
        source.write(json.dumps(dict(jsonrpc='2.0', id=number, method='ping')).encode()+b'\n')
    source.seek(0)
    worker = """
import os, json, sys
for line in sys.stdin:
    i=json.loads(line)['id']
    with open(sys.argv[1], 'a') as out:
        out.write(str(i))
    if i==2:
        os._exit(1)
    print(json.dumps(dict(jsonrpc='2.0', id=i, result=os.getpid())), flush=True)
"""
    serve([sys.executable, '-c', worker, str(marker)], source, sink)
    first, failed, last = map(json.loads, sink.getvalue().splitlines())
    assert marker.read_text() == '123'
    assert failed['id'] == 2 and 'No replay' in failed['error']['message']
    assert first['result'] != last['result']
    print('PASS: worker recovery, response correlation and no replay')
