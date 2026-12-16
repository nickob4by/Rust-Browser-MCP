"""Run in a disposable WebView2 profile. Requires a local-fixture candidate build."""
import argparse
from contextlib import ExitStack
import http.server
import json
import shutil
import statistics
import subprocess
import tempfile
import threading
import time
from contextlib import contextmanager
from pathlib import Path

URL = 'http://127.0.0.1:18786/t/123/'
TEXT = "Test only \U0001f60a\n\nAvailability?\n\n" + "Example text." * 30 + "\n\nThank you."
HTML = b"""<!doctype html><meta charset=utf-8>
<nav role=navigation><button aria-label="Tester Settings, help and more">Tester</button></nav>
<main role=main><a href=https://www.facebook.com/123/>Fixture</a>
<div role=log></div>
<div id=box style="min-height:40px;min-width:100px" contenteditable=true role=textbox aria-label="Write to Fixture"></div>
<button id=send role=button aria-label="Press enter to send">Send</button></main>
<script>
const box = document.querySelector('#box'), send = document.querySelector('#send');
box.style.display = 'none';
setTimeout(()=>{box.style.display = 'block'; box.className='ready'}, 36);
send.onclick = () => {
  const text=box.innerText;
  box.replaceChildren();
  setTimeout(()=>{
    const row=document.createElement('div');
    row.setAttribute('role','row');
    row.setAttribute('aria-label','Message sent 9:00 AM by You: Test only');
    row.id='sent';
    row.innerText=text;
    document.querySelector('[role=log]').append(row);
  },36);
};
</script>"""


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(HTML.replace(b'/123/', self.path.replace('/t/', '/').encode()) if self.path.startswith('/t/') else b'')

    def log_message(self, *args):
        pass


@contextmanager
def client(exe):
    with subprocess.Popen([exe, '--mcp-stdio', '--port', '18787'], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf8') as proc:
        def call(tool, error=False, **args):
            req = dict(jsonrpc='2.0', id=1, method='tools/call', params=dict(name=tool, arguments=args))
            proc.stdin.write(json.dumps(req)+'\n')
            proc.stdin.flush()
            line = proc.stdout.readline()
            if not line:
                raise RuntimeError((tool, proc.poll(), proc.stderr.read()))
            res = json.loads(line)['result']
            data = res['content'][0]['text']
            if bool(res.get('isError')) != error:
                raise RuntimeError((tool, data))
            return None if error else json.loads(data)
        yield call


def elapsed(start):
    return (time.perf_counter()-start)*1000


def run(exe, modern, count):
    # Refuse normal builds before making any Messenger call.
    if modern and b'http://127.0.0.1:18786/t/' not in Path(exe).read_bytes():
        raise ValueError("Requires --features local-fixture")
    profile = tempfile.mkdtemp(prefix='rbm-bench-')
    gui = subprocess.Popen([exe, '--port', '18787', '--profile', profile, '--no-auto-login-popup'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        with client(exe) as call:
            for _ in range(30):
                status = call('browser_status')
                if status.get('connected'):
                    break
                time.sleep(.2)
            assert status['connected'] and gui.poll() is None
            tid = status['activeTab']['tabId']
            args = dict(tabId=tid, sender='Tester', recipient='Fixture', threadId='123')
            def tab(name, **kw):
                return call('browser_'+name, tabId=tid, **kw)
            def cycle(i):
                args["threadId"] = str(5000+i)
                start = time.perf_counter()
                if modern:
                    state = call('messenger_open_chat', **args)
                    assert state['ready'] and not state['hasDraft']
                else:
                    tab('navigate', url=URL.replace('123', args['threadId']), waitUntil='domcontentloaded')
                    tab('wait_for', selector='.ready')
                    assert 'Tester' in tab('read_page', selector='nav')['text']
                    assert 'Fixture' in tab('read_page', selector='main')['text']
                ready = elapsed(start)
                if modern:
                    assert call('messenger_prepare_message', **args, text=TEXT)['verified']
                    send = dict(**args, text=TEXT, pendingToken=str(i), approved=True)
                    if i == -1:
                        call('messenger_send_verified', **dict(send, approved=False), error=True)
                        call('messenger_send_verified', **dict(send, text='changed'), error=True)
                        call('messenger_get_state', **dict(args, sender='Wrong'), error=True)
                        call('messenger_get_state', **dict(args, recipient='Wrong'), error=True)
                    result = call('messenger_send_verified', **send)
                    assert result.get('status') == 'sent', result
                    if i == -1:
                        call('messenger_send_verified', **send, error=True)
                else:
                    tab('type', selector='#box', text=TEXT, submit=False)
                    assert tab('read_page', selector='#box')['text'].strip() == TEXT
                    tab('click', selector='#send')
                    tab('wait_for', selector='#sent')
                    assert tab('read_page', selector='#sent')['text'].strip() == TEXT
                return ready, elapsed(start)
            cycle(-1)
            samples = [cycle(i) for i in range(count)]
            cold, warm = [], []
            for _ in range(count):
                t = time.perf_counter()
                with client(exe) as other:
                    assert other('browser_status')['connected']
                cold.append(elapsed(t))
                t = time.perf_counter()
                assert call('browser_status')['connected']
                warm.append(elapsed(t))
            return dict(ready=[r for r,_ in samples], total=[t for _,t in samples],
                        cold=cold, persistent=warm)
    finally:
        gui.terminate()
        gui.wait()
        shutil.rmtree(profile, ignore_errors=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('baseline')
    parser.add_argument('candidate')
    parser.add_argument('--runs', type=int, default=15)
    opts = parser.parse_args()
    import socket
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 18787))
    with ExitStack() as stack:
        server = stack.enter_context(http.server.ThreadingHTTPServer(('127.0.0.1', 18786), Handler))
        stack.callback(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        data = {}
        for name in ('baseline', 'candidate'):
            values = run(getattr(opts, name), name == 'candidate', opts.runs)
            data[name] = values
            print(name, {k: round(statistics.median(v), 2) for k,v in values.items()}, flush=True)
        Path('target/messenger-results.json').write_text(json.dumps(data, indent=2))
        server.shutdown()
