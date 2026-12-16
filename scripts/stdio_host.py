"""Keep the MCP host pipe open across worker exits. Never replay a submitted call."""
import json
from pathlib import Path
from subprocess import PIPE, Popen
import sys

BINARY = Path(__file__).resolve().parents[1] / 'target/release/rust-browser-mcp.exe'


def serve(command, source, sink):
    child = None
    try:
        for line in source:
            if not line.strip():
                continue
            request = {}
            try:
                msg = json.loads(line)
                if not isinstance(msg, dict):
                    raise ValueError("Expected JSON object")
                request = msg
                if child is None or child.poll() is not None:
                    if child:
                        child.stdin.close()
                        child.stdout.close()
                    child = Popen(command, stdin=PIPE, stdout=PIPE)
                child.stdin.write(line.rstrip(b'\r\n') + b'\n')
                child.stdin.flush()
                if 'id' not in request:
                    continue
                response = child.stdout.readline()
                if not response or json.loads(response).get('id') != request['id']:
                    raise OSError('Lost worker response')
            except (OSError, ValueError, AttributeError):
                if child:
                    child.kill()
                    child.wait()
                    child.stdin.close()
                    child.stdout.close()
                    child = None
                if 'id' not in request:
                    continue
                response = (json.dumps(dict(jsonrpc='2.0', id=request['id'], error=dict(
                    code=-32603, message='Worker unavailable. Outcome unknown. No replay. Check browser_status and reconcile before any write.'
                ))) + '\n').encode()
            sink.write(response)
            sink.flush()
    finally:
        if child:
            child.stdin.close()
            child.stdout.close()
            child.wait()


if __name__ == '__main__':
    serve([str(BINARY), '--mcp-stdio', *sys.argv[1:]], sys.stdin.buffer, sys.stdout.buffer)
