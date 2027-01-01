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
    expected = shape = scope = None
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
                if (message.get('language') == 'rust' and message.get('suffix') == SUFFIX
                        and message.get('op') == 'complete'):
                    expected = {PREFIX: 'a + b', PREFIX + 'a': ' + b'}.get(message.get('prefix'))
                    if expected:
                        scope = message.get('scope')
                        shape = 'whole' if expected == 'a + b' else 'typed'
                        metrics[shape] += 1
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
                elif shape and answer == expected:
                    metrics['exact'] += 1
                    metrics[shape + '_exact'] += 1
                    metrics[shape + '_ms'] += round(1000 * (time.monotonic() - start))
                elif shape and isinstance(answer, str) and expected.startswith(answer):
                    metrics['partial'] += 1
                else:
                    metrics['different'] += 1
                metrics['max_ms'] = max(metrics['max_ms'], round(1000 * (time.monotonic() - start)))
                if shape and answer == expected and isinstance(scope, str) and scope.startswith('editor.'):
                    # Keep only a process-local comparison key. Never emit document IDs.
                    return shape, hash(scope)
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
        exact = None
        try:
            with connection, socket.socket(socket.AF_UNIX) as peer:
                connection.settimeout(7)
                peer.settimeout(7)
                peer.connect(str(service / 'tsugu.sock'))
                exact = relay(connection, peer, counts)
        except (OSError, ValueError, TypeError, AttributeError):
            counts['interrupted'] += 1
        return counts, exact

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
            matches = set()
            for future in results:
                counts, exact = future.result()
                if exact:
                    matches.add(exact)
                totals['max_ms'] = max(totals['max_ms'], counts.pop('max_ms', 0))
                totals.update(counts)
            totals['exact_scopes'] = len({scope for _, scope in matches})
            print(json.dumps({'fim_transport': dict(totals)}, sort_keys=True), flush=True)
    verify(matches)


def verify(matches):
    # A third document must yield both the full hole and the continuation.
    # Repeated replies in the first two documents cannot cover that case.
    typed = {scope for shape, scope in matches if shape == 'typed'}
    whole = {scope for shape, scope in matches if shape == 'whole'}
    if len(typed) < 2 or len(whole) < 2 or len(typed | whole) < 3 or not typed & whole:
        raise SystemExit('Missing observed FIM round trips.')


def self_test():
    matches = set()
    for typed, partial, scope in [(True, False, 'editor.first'), (False, False, 'editor.second'),
                                  (True, True, 'editor.first'), (False, True, 'editor.second'),
                                  (False, False, 'editor.third'), (True, False, 'editor.third')]:
        request = json.dumps(dict(op='complete', scope=scope, prefix=PREFIX + ('a' if typed else ''),
                                  suffix=SUFFIX, language='rust')).encode() + b'\n'
        answer = ' + b' if typed else 'a + b'
        response = json.dumps(answer[:2] if partial else answer).encode() + b'\n'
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
            exact = future.result(timeout=2)
            shape = 'typed' if typed else 'whole'
            if (metrics[shape] != 1 or metrics['partial'] != int(partial)
                    or metrics[shape + '_exact'] != int(not partial)):
                raise AssertionError('classification')
            if exact != (None if partial else (shape, hash(scope))):
                raise AssertionError('scope matching')
            if exact:
                matches.add(exact)
    verify(matches)
    for invalid in [matches - {m} for m in matches] + [
            {('whole', 1), ('typed', 1), ('whole', 2), ('typed', 2)},
            {('whole', 1), ('typed', 2), ('whole', 3), ('typed', 4)}]:
        try:
            verify(invalid)
        except SystemExit:
            continue
        raise AssertionError('missing or split document covered a missing reply')
    print('FIM transport observer distinguished exact, partial and duplicate replies across scopes.')


if __name__ == '__main__':
    self_test()
