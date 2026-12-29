"""Count synthetic FIM traffic without storing source, paths or identifiers."""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
import select
import socket
import threading
import time

PREFIX = 'fn add(a: i32, b: i32) -> i32 {\n    '
SUFFIX = '\n}\n'


def relay(client, upstream, metrics):
    """Forward one duplex exchange byte-for-byte, including cancellation."""
    start = time.monotonic()
    expected = None
    request, response = bytearray(), bytearray()
    while True:
        remaining = 7 - (time.monotonic() - start)
        if remaining <= 0:
            metrics['timeout'] += 1
            return
        ready, _, _ = select.select([client, upstream], [], [], remaining)
        if client in ready:
            chunk = client.recv(65536)
            if not chunk:
                metrics['client_closed'] += 1
                return
            request.extend(chunk)
            if len(request) > 65536:
                metrics['oversized'] += 1
                return
            if request.endswith(b'\n'):
                message = json.loads(request)
                metrics['requests'] += 1
                if message.get('language') == 'rust':
                    metrics['rust'] += 1
                if message.get('suffix') == SUFFIX and message.get('op') == 'complete':
                    expected = {PREFIX: 'a + b', PREFIX + 'a': ' + b'}.get(message.get('prefix'))
                    if expected:
                        metrics['whole' if expected == 'a + b' else 'typed'] += 1
            upstream.sendall(chunk)
        if upstream in ready:
            chunk = upstream.recv(65536)
            if not chunk:
                metrics['server_closed'] += 1
                return
            response.extend(chunk)
            if len(response) > 65536:
                metrics['oversized'] += 1
                return
            client.sendall(chunk)
            if response.endswith(b'\n'):
                answer = json.loads(response)
                if not answer:
                    metrics['empty'] += 1
                elif answer == expected:
                    metrics['exact'] += 1
                else:
                    metrics['different'] += 1
                metrics['max_ms'] = max(metrics['max_ms'], round(1000 * (time.monotonic() - start)))
                return


@contextmanager
def observe(home, service):
    if home == service:
        yield
        return
    results = []
    stop = threading.Event()

    def forward(connection):
        counts = Counter()
        try:
            with connection, socket.socket(socket.AF_UNIX) as peer:
                connection.settimeout(7)
                peer.settimeout(7)
                peer.connect(str(service / 'tsugu.sock'))
                relay(connection, peer, counts)
        except (OSError, ValueError, TypeError, AttributeError):
            counts['interrupted'] += 1
        return counts

    with socket.socket(socket.AF_UNIX) as listener, ThreadPoolExecutor(max_workers=6) as pool:
        listener.bind(str(home / 'tsugu.sock'))
        listener.listen(10)
        listener.settimeout(.1)

        def accept():
            while not stop.is_set():
                try:
                    conn, _ = listener.accept()
                except socket.timeout:
                    continue
                results.append(pool.submit(forward, conn))

        worker = threading.Thread(target=accept)
        worker.start()
        try:
            yield
        finally:
            stop.set()
            worker.join()
            totals = Counter()
            for future in results:
                counts = future.result()
                totals['max_ms'] = max(totals['max_ms'], counts.pop('max_ms', 0))
                totals.update(counts)
            print(json.dumps({'fim_transport': dict(totals)}, sort_keys=True), flush=True)
    if totals['exact'] < 2 or not totals['whole'] or not totals['typed']:
        raise SystemExit('Missing observed FIM round trips.')


def self_test():
    for typed in (True, False):
        request = json.dumps(dict(op='complete', prefix=PREFIX + ('a' if typed else ''),
                                  suffix=SUFFIX, language='rust')).encode() + b'\n'
        response = json.dumps(' + b' if typed else 'a + b').encode() + b'\n'
        metrics = Counter()
        left, client = socket.socketpair()
        upstream, right = socket.socketpair()
        with left, client, upstream, right, ThreadPoolExecutor(max_workers=1) as pool:
            future = pool.submit(relay, client, upstream, metrics)
            left.sendall(request)
            with right.makefile('rb') as source:
                if source.readline() != request:
                    raise AssertionError('request forwarding')
            right.sendall(response[:2])
            right.sendall(response[2:])
            with left.makefile('rb') as source:
                if source.readline() != response:
                    raise AssertionError('reply forwarding')
            future.result(timeout=2)
            if metrics['exact'] != 1 or metrics['typed' if typed else 'whole'] != 1:
                raise AssertionError('classification')
    print('FIM transport observer passed both round trips.')


if __name__ == '__main__':
    self_test()
