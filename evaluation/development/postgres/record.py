"""Records the transcripts of std:postgres: runs each scenario of play.gu against a real server through a proxy.

    python3 record.py GUION PORT

PORT is that of a server started by server.sh. Writes transcripts/SCENARIO.json: the turns of the talk, each what the
client sent and what the server answered, in hexadecimal.
"""

import json
import pathlib
import socket
import subprocess
import sys
import threading

HERE = pathlib.Path(__file__).resolve().parent
SCENARIOS = ["query", "several", "prepared", "rows", "copy", "transaction", "channel"]


def record(guion, port, scenario):
    listener = socket.create_server(("127.0.0.1", 0))
    said = []
    lock = threading.Lock()

    def carry(source, target, who):
        while data := source.recv(65536):
            with lock:
                if said and said[-1][0] == who:
                    said[-1][1] += data
                else:
                    said.append([who, data])
            target.sendall(data)
        target.shutdown(socket.SHUT_WR)

    def serve():
        client, _ = listener.accept()
        server = socket.create_connection(("127.0.0.1", port))
        back = threading.Thread(target=carry, args=(server, client, "server"))
        back.start()
        carry(client, server, "client")
        back.join()

    proxy = threading.Thread(target=serve)
    proxy.start()
    own = listener.getsockname()[1]
    ran = subprocess.run(
        [guion, "run", "--no-cache", "--allow-connect", f"127.0.0.1:{own}", str(HERE / "play.gu"), scenario, str(own), "1", "disable", ""],
        capture_output=True, text=True, check=True)
    proxy.join()
    turns = []
    for who, data in said:
        if who == "client":
            turns.append({"client": data.hex(), "server": ""})
        else:
            turns[-1]["server"] = data.hex()
    (HERE / "transcripts" / f"{scenario}.json").write_text(json.dumps(turns, indent=1) + "\n")
    print(scenario, len(turns), "turns", sum(len(t["server"]) // 2 for t in turns), "bytes", json.loads(ran.stdout))


if __name__ == "__main__":
    for name in SCENARIOS:
        record(sys.argv[1], int(sys.argv[2]), name)
