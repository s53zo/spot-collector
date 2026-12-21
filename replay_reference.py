"""Generate deterministic chronological CW traces and Python reference decisions."""
import argparse
import calendar
from collections import Counter
import json
from pathlib import Path
import sys
import time
import zipfile

from spot_processing import SpotProcessor


def reports(paths):
    last = -1
    for path in paths:
        with zipfile.ZipFile(path) as archive:
            members = [s for s in archive.namelist() if s.endswith('.csv')]
            if len(members) != 1:
                raise ValueError('Expected one CSV per daily RBN archive')
            with archive.open(members[0]) as stream:
                day = None
                for row in stream:
                    fields = row.rstrip().split(b',')
                    if len(fields) != 13 or fields[12] != b'CW':
                        continue
                    dt = fields[10]
                    if day != dt[:10]:
                        day = dt[:10]
                        midnight = calendar.timegm(time.strptime(day.decode(), '%Y-%m-%d'))
                    epoch = midnight + int(dt[11:13])*3600 + int(dt[14:16])*60 + int(dt[17:])
                    if epoch < last:
                        raise ValueError('Supply archives in chronological order')
                    last = epoch
                    wire = (b'DX de ' + fields[0] + b'-#: ' + fields[3] + b' ' + fields[5] +
                            b' CW ' + fields[9] + b' dB ' + fields[11] + b' WPM ' + fields[8] +
                            b' ' + dt[11:13] + dt[14:16] + b'Z')
                    yield epoch, wire


def reference(stream, output):
    engine = SpotProcessor(clock=lambda: now)
    reasons = Counter()
    start = time.monotonic()
    for n, line in enumerate(stream, 1):
        timestamp, wire = line.rstrip(b'\n').split(b'\t', 1)
        now = int(timestamp)
        result = engine.process('rbn', 'rbn', wire)
        decision = engine.last_evaluation or {}
        reason = decision.get('reason', 'pass' if result else 'rejected')
        reasons[reason] += 1
        output.write(('%s\t%s\t%d\t' % (reason, decision.get('frequency_basis', '-'),
                                         bool(decision.get('held')))).encode() +
                     b''.join(result) + b'\n')
        if n % 100000 == 0:
            print(n, round(n / (time.monotonic() - start)), file=sys.stderr, flush=True)
    print(json.dumps(dict(seconds=time.monotonic()-start, counts=engine.counts,
                          reasons=reasons)), file=sys.stderr)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archives', type=Path, nargs='*', help='omit to score TSV from stdin')
    args = parser.parse_args()
    if args.archives:
        for epoch, wire in reports(args.archives):
            sys.stdout.buffer.write(str(epoch).encode() + b'\t' + wire + b'\n')
    else:
        reference(sys.stdin.buffer, sys.stdout.buffer)
