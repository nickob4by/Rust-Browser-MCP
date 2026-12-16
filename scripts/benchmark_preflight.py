"""Compare read-only lead checks against individual tracker.py operations."""
import argparse
import json
from pathlib import Path
from statistics import median
import subprocess
import sys
from time import perf_counter

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('urls', nargs='+')
parser.add_argument('--tracker', type=Path, default=Path.home()/'lead-management')
parser.add_argument('--runs', type=int, default=10)
args = parser.parse_args()


def run(script, *params):
    return json.loads(subprocess.check_output([sys.executable, script, *params]))


def legacy():
    program = args.tracker/'tracker.py'
    assert run(program, 'check')['integrity'] == 'ok'
    results = []
    for url in args.urls:
        record = run(program, 'show', url)
        for key in [url, record['name'], record['aliases'][0]]:
            assert record['id'] in {m['id'] for m in run(program, 'find', key)}
        results.append(record)
    return results


def batch():
    records = run(Path(__file__).with_name('lead_preflight.py'), '--tracker', args.tracker, *args.urls)['leads']
    for record in records:
        assert not record.pop('other_matches')
        record.pop('messenger_url', None)
    return records


assert legacy() == batch()
for fn in (legacy, batch):
    samples = []
    for _ in range(args.runs):
        start = perf_counter()
        fn()
        samples.append((perf_counter()-start)*1000)
    print(fn.__name__, 'median ms:', round(median(samples), 2))
