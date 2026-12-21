#!/usr/bin/env python3
"""Replay CQ WW CW on an isolated local copy of Spot Collector.

    python3 stress_replay.py 10000 --relay-dir /opt/spot-collector
    python3 stress_replay.py 10000 --peak --seconds 30

Use the bundled sample or supply --archive 20261129.zip from
https://data.reversebeacon.net/rbn_history/20261129.zip
Only spot_processing is read from the configuration. No live feeds are used.
"""
import argparse
import asyncio
import gzip
import importlib.util
import itertools
import json
import multiprocessing
from pathlib import Path
import resource
import socket
import sys
import threading
import time
import zipfile

HERE = Path(__file__).resolve().parent
SAMPLE = 'cqww-20261129-103544.txt.gz'
PEAK = 566
LOGIN = b'login: '


def positive(text):
    number = int(text)
    if number < 1:
        raise argparse.ArgumentTypeError('must be positive')
    return number


def archive_lines(path):
    """Build timestamp-free RBN wire lines from the original daily archive."""
    with zipfile.ZipFile(path) as archive, archive.open('20261129.csv') as rows:
        next(rows)
        for row in rows:
            if not row.rstrip().endswith(b',CW'):
                continue
            fields = row.rstrip().split(b',')
            if len(fields) != 13 or fields[10] < b'2026-11-29 10:35:44':
                continue
            yield (b'DX de ' + fields[0] + b'-#: ' + fields[3] + b' ' + fields[5]
                   + b' CW ' + fields[9] + b' dB ' + fields[11] + b' WPM ' + fields[8])


def load_sample(args):
    size = PEAK if args.peak else 100000
    if args.archive:
        lines = list(itertools.islice(archive_lines(args.archive), size))
    else:
        path = HERE / SAMPLE
        if not path.exists():
            raise SystemExit('Place ' + SAMPLE + ' beside the script or use --archive 20261129.zip')
        with gzip.open(path, 'rb') as source:
            lines = [row.rstrip() for row in itertools.islice(source, size)]
    if len(lines) != size or any(not row.startswith(b'DX de ') for row in lines):
        raise SystemExit('Incomplete or invalid replay sample')
    return lines


def tcp_pair():
    """Pass connected TCP sockets to the worker without leaving a server open."""
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        listener.listen(1)
        client = socket.create_connection(listener.getsockname(), timeout=30)
        server, _ = listener.accept()
    for sock in (client, server):
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    return client, server


async def run_relay(root, policy, upstream, downstream, result):
    sys.path.insert(0, str(root))
    spec = importlib.util.spec_from_file_location('replay_relay', root / 'spot-collector.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    source = dict(name='replay', role='rbn', direction='in', address='127.0.0.1:1')
    relay = module.TelnetRelay([source], {}, 0, 'TEST', LOGIN.decode(),
                               processing_config=policy, debug_verbose=False)
    relay.handshake_sent['replay'] = True
    reader, writer = await asyncio.open_connection(sock=upstream)
    client_reader, client_writer = await asyncio.open_connection(sock=downstream)
    handler = asyncio.create_task(relay.handle_client(client_reader, client_writer))
    relay.local_call_release_task = asyncio.create_task(relay._local_call_release_loop())
    try:
        # The parent waits for the logger's login prompt before starting the timer.
        await reader.readexactly(1)
        start = time.monotonic()
        cpu_start = time.process_time()
        await relay.relay_server_data(reader, writer, 'replay')
        elapsed = time.monotonic() - start
        # The sender processes this sentinel after the last selected spot.
        queue = relay.client_queues.get(client_writer)
        sender = relay.client_sender_tasks.get(client_writer)
        if queue is not None and sender is not None and not sender.done():
            await asyncio.wait_for(queue.put(None), 10)
            await asyncio.wait_for(sender, 10)
        cpu = time.process_time() - cpu_start
        wall = time.monotonic() - start
        counts = relay.processor.counts
        received = counts['received_lines']
        expected = counts['delivered_spots'] + received - counts['parsed_spots']
        rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
        result.send(dict(processed=received, expected=expected, elapsed=elapsed,
                         cpu=100 * cpu / wall, drops=relay.client_drop_count,
                         memory=rss / (1048576 if sys.platform == 'darwin' else 1024),
                         contest=relay.processor.config.get('contest_cw', False)))
    finally:
        writer.close()
        client_writer.close()
        handler.cancel()
        await asyncio.gather(handler, return_exceptions=True)
        await relay.stop()


def worker(*args):
    asyncio.run(run_relay(*args))


def count_output(sock, received):
    while True:
        chunk = sock.recv(65536)
        if not chunk:
            return
        received[0] += chunk.count(b'\n')


def send_input(sock, lines, rate, total):
    """Use absolute deadlines so scheduler jitter does not accumulate."""
    cycle = itertools.cycle(lines)
    batch = min(100, max(1, rate // 1000))
    start = time.monotonic()
    sock.sendall(b'!')  # start marker consumed before the relay's Telnet decoder
    for offset in range(0, total, batch):
        delay = start + offset / rate - time.monotonic()
        if delay > 0:
            time.sleep(delay)
        stamp = time.strftime(' %H%MZ\r\n', time.gmtime()).encode('ascii')
        sock.sendall(b''.join(next(cycle) + stamp for _ in range(min(batch, total - offset))))
    # Include the last pacing interval, especially for low rates.
    delay = start + total / rate - time.monotonic()
    if delay > 0:
        time.sleep(delay)
    sock.shutdown(socket.SHUT_WR)
    return time.monotonic() - start


def run(args, lines, root, policy):
    ctx = multiprocessing.get_context('spawn')
    rx, tx = ctx.Pipe(duplex=False)
    feed, upstream = tcp_pair()
    logger, downstream = tcp_pair()
    proc = ctx.Process(target=worker, args=(root, policy, upstream, downstream, tx))
    proc.start()
    upstream.close()
    downstream.close()
    tx.close()
    received = [0]
    total = args.rate * args.seconds
    try:
        if logger.recv(len(LOGIN), socket.MSG_WAITALL) != LOGIN:
            raise RuntimeError('Test logger could not connect to the isolated relay')
        logger.settimeout(None)
        thread = threading.Thread(target=count_output, args=(logger, received), daemon=True)
        thread.start()
        sent_time = send_input(feed, lines, args.rate, total)
        if not rx.poll(max(60, args.seconds * 3)):
            raise RuntimeError('Relay timed out draining the input backlog')
        stats = rx.recv()
        thread.join(10)
        if thread.is_alive():
            raise RuntimeError('Logger did not finish draining')
        proc.join(5)
        if proc.exitcode != 0:
            raise RuntimeError('Relay worker did not exit cleanly')
    finally:
        feed.close()
        logger.close()
        rx.close()
        if proc.is_alive():
            proc.terminate()
            proc.join()
    elapsed = stats['elapsed']
    extra = max(0, elapsed - args.seconds)
    passed = (stats['processed'] == total and received[0] == stats['expected']
              and not stats['drops'] and extra <= args.seconds * 0.01)
    print('Contest CW filter:', 'on' if stats['contest'] else 'off')
    print('Actual sender:     {:,.1f} spots/s'.format(total / sent_time))
    print('Relay throughput:  {:,.1f} spots/s ({:,} inputs in {:.3f} s)'.format(
        stats['processed'] / elapsed, stats['processed'], elapsed))
    print('Relay CPU:         {:.1f}% of one core'.format(stats['cpu']))
    print('Peak relay RSS:    {:.1f} MiB'.format(stats['memory']))
    print('Extra input time:  {:.3f} s'.format(extra))
    print('Logger received:   {:,} / {:,} expected lines'.format(received[0], stats['expected']))
    print('Disconnects:      ', stats['drops'])
    print('PASS' if passed else 'FAIL', '(complete delivery, no drops, within 1% of target duration)')
    return 0 if passed else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('rate', type=positive, help='target incoming spots per second')
    parser.add_argument('--seconds', default=10, type=positive, help='duration in seconds (default 10)')
    parser.add_argument('--peak', action='store_true', help='cycle just the busiest 566 reports')
    parser.add_argument('--archive', type=Path, help='original 20261129.zip instead of the bundled sample')
    parser.add_argument('--relay-dir', type=Path, help='directory containing spot-collector.py')
    parser.add_argument('--config', type=Path, help='JSON file to read spot_processing from')
    args = parser.parse_args()
    roots = [args.relay_dir] if args.relay_dir else [HERE, Path.cwd(), Path('/opt/spot-collector')]
    root = next((p.resolve() for p in roots if (p / 'spot-collector.py').is_file()), None)
    if not root:
        parser.error('specify --relay-dir pointing to your Spot Collector installation')
    config = args.config or root / 'spot-collector.json'
    policy = json.loads(config.read_text(encoding='utf-8')).get('spot_processing', {})
    lines = load_sample(args)
    print('Isolated replay of {} at {:,} spots/s for {} s, cycling {:,} reports'.format(
        root, args.rate, args.seconds, len(lines)), flush=True)
    return run(args, lines, root, policy)


if __name__ == '__main__':
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
    except (OSError, EOFError, ValueError, RuntimeError) as error:
        sys.exit('Replay failed: ' + (str(error) or 'worker exited, see error above'))
