"""Read the local tracker once. Pass canonical Facebook URLs as separate arguments."""
import argparse
import json
from pathlib import Path
import re
import sqlite3
import sys


def preflight(tracker, urls):
    with sqlite3.connect(tracker.DB.as_uri() + '?mode=ro', uri=True) as db:
        db.row_factory = sqlite3.Row
        db.execute('BEGIN')
        if db.execute('PRAGMA integrity_check').fetchall()[0][0] != 'ok' or db.execute('PRAGMA foreign_key_check').fetchone():
            raise ValueError('Tracker integrity failure')
        result = {'active_mutex': tracker.active_mutex(db), 'leads': []}
        seen = set()
        for url in urls:
            lid = tracker.alias(db, url)
            if not lid or lid in seen:
                raise ValueError('Unknown or repeated lead')
            seen.add(lid)
            lead = tracker.info(db, lid)
            if lead['url'] != url:
                raise ValueError('Use canonical Facebook URL')
            # Match tracker find across name, source, website and normalized aliases.
            other = set()
            for term in filter(None, [url, lead['name'], lead['source'], lead['website'],
                                      lead['facebook_id'], *lead['aliases']]):
                matches = db.execute('SELECT id FROM leads WHERE id=? OR name LIKE ? OR source=? OR website=?',
                                     (tracker.alias(db, term), '%'+term+'%', term, term))
                other.update(row[0] for row in matches if row[0] != lid)
            threads = set()
            for event in lead['activity']:
                if event['event'] == 'Sent' and event['url'] == url and event['resolves']:
                    match = re.match(r'^Messenger thread ([0-9]{1,32}) confirmed Message sent by You at ', event['details'])
                    if match:
                        threads.add(match[1])
            if len(threads) > 1:
                raise ValueError('Conflicting confirmed conversations')
            if threads:
                thread = threads.pop()
                owner = tracker.alias(db, thread)
                if owner is not None and owner != lid:
                    raise ValueError('Conversation alias collision')
                if owner == lid:
                    lead['messenger_url'] = 'https://www.messenger.com/t/' + thread + '/'
            lead['other_matches'] = sorted(other)
            result['leads'].append(lead)
        return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('urls', nargs='+')
    parser.add_argument('--tracker', type=Path, default=Path.home()/'lead-management')
    args = parser.parse_args()
    sys.path.insert(0, str(args.tracker.resolve()))
    import tracker
    print(json.dumps(preflight(tracker, args.urls)))
