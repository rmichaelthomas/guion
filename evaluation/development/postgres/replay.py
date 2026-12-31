"""Plays a PostgreSQL server's part to std:postgres and prints what came of it, for comparison with
expected/transcripts.txt.

    python3 replay.py GUION

1. Every transcript, whole; then once for each byte the server sent, with a pause at that byte; then once for each
   byte, with the connection ended there; then with bytes changed.
2. Answers no server should give, written here by hand.
3. SCRAM-SHA-256 with a server written here from RFC 5802 and Python's hashlib, right and wrong.

The first line of each group says what the client made of it. Whatever the server does, the client must give an answer
or an error that is its own, and soon.
"""

import base64
import concurrent.futures
import hashlib
import hmac
import json
import pathlib
import random
import re
import socket
import struct
import subprocess
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
GUION = sys.argv[1]
OWN_CODES = {
    "E_POSTGRES_CLOSED", "E_POSTGRES_PROTOCOL", "E_POSTGRES_LIMIT", "E_POSTGRES_STATE", "E_POSTGRES_SERVER",
    "E_POSTGRES_AUTH", "E_POSTGRES_TLS", "E_POSTGRES_ROLLED_BACK", "E_NET_IO",
}
LINGER = "hh" if sys.platform == "win32" else "ii"
NAME = re.compile(rb"guion_[0-9a-f]{16}")


class Wrong(Exception):
    pass


def finish(conn):
    """Says no more, and waits until the client has closed."""
    conn.shutdown(socket.SHUT_WR)
    while conn.recv(65536):
        pass


def read_exactly(conn, count):
    data = b""
    while len(data) < count:
        more = conn.recv(count - len(data))
        if not more:
            return None
        data += more
    return data


def play(scenario, servers, mode="disable", password=""):
    """Makes one connection for each function of `servers` and gives the client's line for each."""
    listener = socket.create_server(("127.0.0.1", 0), backlog=8)
    port = listener.getsockname()[1]
    problems = []

    def serve():
        for index, server in enumerate(servers):
            conn, _ = listener.accept()
            # Thousands of talks follow each other. A reset once the client is done keeps no port waiting.
            conn.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack(LINGER, 1, 0))
            conn.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            try:
                server(conn)
            except OSError:
                # Gone already, or (where bytes were changed) silent for too long.
                pass
            except Wrong as wrong:
                problems.append(f"{scenario} {index}: {wrong}")
            conn.close()

    thread = threading.Thread(target=serve, daemon=True)
    thread.start()
    ran = subprocess.run(
        [GUION, "run", "--no-cache", "--allow-connect", f"127.0.0.1:{port}", str(HERE / "play.gu"),
         scenario, str(port), str(len(servers)), mode, password],
        capture_output=True, text=True, timeout=120)
    if ran.returncode != 0:
        raise SystemExit(f"{scenario}: the client stopped: {ran.stderr[-600:]}")
    if problems:
        raise SystemExit("\n".join(problems[:5]))
    lines = [json.loads(line) for line in ran.stdout.splitlines()]
    if len(lines) != len(servers):
        raise SystemExit(f"{scenario}: {len(lines)} answers to {len(servers)} connections")
    return lines


def code(line):
    found = re.match(r"! (\S+)", line.split(" | ")[-1])
    return found.group(1) if found else ""


def replayed(turns, pause=None, end=None, change=None):
    """A server that says what the transcript says, with a pause or the end at a byte, or with bytes changed."""

    def server(conn):
        # A changed answer can leave both sides waiting: this one gives up first.
        conn.settimeout(0.02 if change else 10)
        at = 0
        for turn in turns:
            wanted = bytes.fromhex(turn["client"])
            got = read_exactly(conn, len(wanted))
            if got is None:
                return
            if change is None and NAME.sub(b"guion_", got) != NAME.sub(b"guion_", wanted):
                raise Wrong(f"sent {got!r}, not {wanted!r}")
            answer = bytearray.fromhex(turn["server"])
            for place, value in change or []:
                if at <= place < at + len(answer):
                    answer[place - at] = value
            if end is not None and end < at + len(answer):
                conn.sendall(answer[:end - at])
                finish(conn)
                return
            if pause is not None and at < pause < at + len(answer):
                conn.sendall(answer[:pause - at])
                time.sleep(0.0003)
                conn.sendall(answer[pause - at:])
            else:
                conn.sendall(answer)
            at += len(answer)
        # The client closes first, once it has said goodbye.
        conn.recv(1)

    return server


def transcripts():
    paths = sorted((HERE / "transcripts").glob("*.json"))
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for report in pool.map(transcript, paths):
            print(report)


def transcript(path):
    name = path.stem
    turns = json.loads(path.read_text())
    size = sum(len(turn["server"]) // 2 for turn in turns)
    whole = play(name, [replayed(turns)])[0]
    cut = play(name, [replayed(turns, pause=at) for at in range(1, size)])
    if set(cut) != {whole}:
        raise SystemExit(f"{name}: a pause changes the answer: {set(cut) - {whole}}")
    ended = play(name, [replayed(turns, end=at) for at in range(size)])
    for at, line in enumerate(ended):
        if code(line) not in OWN_CODES or line == whole:
            raise SystemExit(f"{name}: ended at byte {at}: {line}")
    chance = random.Random(name)
    changes = []
    for _ in range(100):
        changes.append([(chance.randrange(size), chance.choice([0, 1, 127, 128, 255, chance.randrange(256)]))
                        for _ in range(chance.choice([1, 1, 2, 5]))])
    for change, line in zip(changes, play(name, [replayed(turns, change=c) for c in changes])):
        if code(line) not in OWN_CODES | {""}:
            raise SystemExit(f"{name}: changed {change}: {line}")
    return (f"{name}: {json.dumps(whole, ensure_ascii=False)}\n"
            f"  {size - 1} pauses, {size} ends, {len(changes)} changes")


def message(kind, body=b""):
    return kind + struct.pack(">i", len(body) + 4) + body


READY = message(b"Z", b"I")
WELCOME = message(b"R", struct.pack(">i", 0)) + message(b"S", b"server_encoding\0UTF8\0") + message(
    b"K", struct.pack(">ii", 7, 9)) + READY
SIGNED_IN = message(b"E", b"SFATAL\0C00000\0Mthe client is signed in\0\0")
COLUMN = message(b"T", struct.pack(">h", 1) + b"a\0" + struct.pack(">ihihih", 0, 0, 23, 4, -1, 0))


def startup(conn):
    size = struct.unpack(">i", read_exactly(conn, 4))[0]
    return read_exactly(conn, size - 4)


def says(first, then=None, tls=None):
    """Answers the greeting with `first` and the first statement with `then`, and closes the connection."""

    def server(conn):
        conn.settimeout(10)
        if tls is not None:
            if read_exactly(conn, 8) != struct.pack(">ii", 8, 80877103):
                raise Wrong("no request for TLS")
            conn.sendall(tls)
        if first is not None:
            startup(conn)
            conn.sendall(first)
        if then is not None:
            conn.recv(65536)
            conn.sendall(then)
        finish(conn)

    return server


def by_hand():
    def auth(way, more=b""):
        return message(b"R", struct.pack(">i", way) + more)

    greeting = {
        "another protocol": b"HTTP/1.1 400 Bad Request\r\n\r\n",
        "nothing": b"",
        "a length below 4": b"R\0\0\0\3",
        "a length of 2 GB": b"E\x7f\xff\xff\xff",
        "a length of 4 GB": b"E\xff\xff\xff\xff",
        "a password in the clear, none given": auth(3),
        "Kerberos": auth(2),
        "GSSAPI": auth(7),
        "SSPI": auth(9),
        "a request of no kind": message(b"R", b"\0"),
        "SCRAM's second message first": auth(11, b"r=a,s=YQ==,i=1"),
        "SCRAM's last message first": auth(12, b"v=YQ=="),
        "ready before signed in": READY,
        "a key before signed in": message(b"K", b"\0" * 8),
        "a short key": auth(0) + message(b"K", b"\0" * 4),
        "an error without an end": message(b"E", b"SFATAL"),
        "an error with half a field": message(b"E", b"SFATAL\0M\0"),
        "a fatal error": message(b"E", b"SFATAL\0C53300\0Mtoo many\0\0"),
        "another encoding": auth(0) + message(b"S", b"client_encoding\0LATIN1\0"),
        "a parameter without a value": auth(0) + message(b"S", b"client_encoding\0"),
        "a newer protocol refused, then welcome": message(b"v", struct.pack(">ii", 0, 0)) + WELCOME + SIGNED_IN,
    }
    for (name, _), line in zip(greeting.items(), play("query", [says(data) for data in greeting.values()])):
        print(f"greeting, {name}: {line}")
    row = message(b"D", struct.pack(">hi", 1, 1) + b"5")
    statement = {
        "a row before its columns": message(b"1") + row + READY,
        "a row of too many values": COLUMN + message(b"D", struct.pack(">hii", 2, -1, -1)) + READY,
        "a value past the end of its row": COLUMN + message(b"D", struct.pack(">hi", 1, 100) + b"5") + READY,
        "a value of a negative length": COLUMN + message(b"D", struct.pack(">hi", 1, -2) + b"5") + READY,
        "a row with more after its values": COLUMN + message(b"D", struct.pack(">hi", 1, 1) + b"55") + READY,
        "an empty row message": COLUMN + message(b"D") + READY,
        "a row of 1 GB": COLUMN + b"D\x3f\xff\xff\xff",
        "columns that are not there": message(b"T", struct.pack(">h", 9)),
        "columns without a count": message(b"T"),
        "a column's name without an end": message(b"T", struct.pack(">h", 1) + b"abc"),
        "a command without an end": COLUMN + message(b"C", b"SELECT"),
        "a state that is none": COLUMN + message(b"C", b"SELECT 0\0") + message(b"Z", b"?"),
        "a state of two bytes": message(b"Z", b"II"),
        "a message of no kind": message(b"?"),
        "a request to sign in": message(b"R", struct.pack(">i", 0)),
        "a piece of a COPY": message(b"d", b"a") + READY,
        "an error, then nothing": message(b"E", b"SFATAL\0C57P01\0Mgoing away\0\0"),
        "a notice that cannot be read": message(b"N", b"Mhalf"),
        "a notification that cannot be read": message(b"A", b"\0\0\0\1a"),
        "a position that is no number": message(b"E", b"SERROR\0C42601\0Mwrong\0Px\0\0"),
        "types that are not there": message(b"t", struct.pack(">h", 3)),
    }
    for (name, _), line in zip(statement.items(), play("query", [says(WELCOME, data) for data in statement.values()])):
        print(f"statement, {name}: {line}")
    for mode, answer, then in [
        ("prefer", b"N", b""), ("require", b"N", None), ("verify-full", b"N", None), ("require", b"E", None),
        ("prefer", b"H", None), ("prefer", b"", None), ("require", b"S", None), ("require", b"S" + WELCOME, None),
        ("prefer", b"N", auth(3)), ("prefer", b"N", auth(5, b"ab")), ("prefer", b"N", auth(5, b"abcd") + auth(3)), ("prefer", b"N", auth(10, b"SCRAM-SHA-256-PLUS\0\0")), ("prefer", b"N", auth(10, b"PLAIN\0\0")),
    ]:
        line = play("query", [says(then, tls=answer)], mode, "secret")[0]
        print(f"TLS {mode}, answer {answer[:1].decode()!r}{' and more' if len(answer) > 1 else ''}: {line}")


def scram(password="pencil", change=None, skip_proof=False):
    """The server's side of SCRAM-SHA-256 (RFC 5802, section 3; RFC 7677). `change` damages one of its messages."""
    change = change or (lambda which, text: text)

    def server(conn):
        conn.settimeout(10)
        startup(conn)
        conn.sendall(message(b"R", struct.pack(">i", 10) + b"SCRAM-SHA-256\0\0"))
        head = read_exactly(conn, 5)
        body = read_exactly(conn, struct.unpack(">i", head[1:])[0] - 4)
        mechanism, rest = body.split(b"\0", 1)
        first = rest[4:]
        if head[:1] != b"p" or mechanism != b"SCRAM-SHA-256" or struct.unpack(">i", rest[:4])[0] != len(first):
            raise Wrong(f"not a first message: {body!r}")
        if not first.startswith(b"n,,n=,r="):
            raise Wrong(f"not a first message: {first!r}")
        bare = first[3:].decode()
        nonce = bare[5:] + "3rfcNHYJY1ZVvWVs7j"
        salt = b"0123456789abcdef"
        challenge = change("first", f"r={nonce},s={base64.b64encode(salt).decode()},i=4096")
        conn.sendall(message(b"R", struct.pack(">i", 11) + challenge.encode()))
        head = read_exactly(conn, 5)
        if head is None:
            return
        final = read_exactly(conn, struct.unpack(">i", head[1:])[0] - 4).decode()
        without, proof = final.rsplit(",p=", 1)
        if without != f"c=biws,r={nonce}":
            raise Wrong(f"not a last message: {final}")
        salted = hashlib.pbkdf2_hmac("sha256", password.encode(), salt, 4096)
        client_key = hmac.digest(salted, b"Client Key", "sha256")
        signed = f"{bare},{challenge},{without}".encode()
        signature = hmac.digest(hashlib.sha256(client_key).digest(), signed, "sha256")
        if base64.b64decode(proof) != bytes(a ^ b for a, b in zip(client_key, signature)):
            conn.sendall(message(b"E", b"SFATAL\0C28P01\0Mwrong password\0\0"))
            finish(conn)
            return
        proven = hmac.digest(hmac.digest(salted, b"Server Key", "sha256"), signed, "sha256")
        if not skip_proof:
            conn.sendall(message(b"R", struct.pack(">i", 12) + change("last", f"v={base64.b64encode(proven).decode()}").encode()))
        conn.sendall(WELCOME + SIGNED_IN)
        finish(conn)

    return server


def signing_in():
    # What each password is after SASLprep, or as it was where SASLprep refuses it.
    for given, kept in [
        ("pencil", "pencil"), ("I\u00adX", "IX"), ("\u00aa", "a"), ("\u2168", "IX"), ("a\u00a0b", "a b"),
        ("\u0627\u0031", "\u0627\u0031"), ("e\u0301", "\u00e9"), ("\u00aa\u0007", "\u00aa\u0007"),
        ("\u00aa\U0001f600", "\u00aa\U0001f600"), ("\u05d0\u00aa", "\u05d0\u00aa"), ("\u00ad", "\u00ad"),
        ("\u00aa\ue000", "\u00aa\ue000"), ("p\u00e4ss, =", "p\u00e4ss, ="),
    ]:
        line = play("query", [scram(kept)], "disable", given)[0]
        print(f"SCRAM, {given.encode('unicode_escape').decode()}: {line}")

    def first(edit):
        return lambda which, text: edit(text) if which == "first" else text

    def last(edit):
        return lambda which, text: edit(text) if which == "last" else text

    for name, change in {
        "another nonce": first(lambda t: "r=other" + t[t.index(","):]),
        "our nonce and nothing more": first(lambda t: t.replace("3rfcNHYJY1ZVvWVs7j", "")),
        "no rounds": first(lambda t: t.replace("i=4096", "i=0")),
        "a thousand million rounds": first(lambda t: t.replace("i=4096", "i=1000000000")),
        "rounds that are no number": first(lambda t: t.replace("i=4096", "i=x")),
        "a salt that is not base64": first(lambda t: re.sub("s=[^,]*", "s=!", t)),
        "no salt": first(lambda t: re.sub("s=[^,]*", "s=", t)),
        "an extension": first(lambda t: "m=must," + t),
        "nothing": first(lambda t: ""),
        "a wrong proof": last(lambda t: "v=" + base64.b64encode(b"\0" * 32).decode()),
        "a short proof": last(lambda t: "v=YQ=="),
        "an error for a proof": last(lambda t: "e=other-error"),
        "no text in the last message": last(lambda t: ""),
    }.items():
        print(f"SCRAM, {name}: {play('query', [scram(change=change)], 'disable', 'pencil')[0]}")
    print(f"SCRAM, no proof: {play('query', [scram(skip_proof=True)], 'disable', 'pencil')[0]}")
    print(f"SCRAM, wrong password: {play('query', [scram('other')], 'disable', 'pencil')[0]}")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    transcripts()
    by_hand()
    signing_in()
