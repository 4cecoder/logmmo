#!/usr/bin/env python3
"""Headed E2E QA CLI controller for buus-fury-pc (--qa-control 127.0.0.1:7890)."""
import json
import socket
import sys


def send(addr: str, line: str) -> dict:
    host, port_str = addr.rsplit(":", 1)
    with socket.create_connection((host, int(port_str)), timeout=15.0) as s:
        s.sendall((line + "\n").encode("utf-8"))
        buf = b""
        while not buf.endswith(b"\n"):
            chunk = s.recv(4096)
            if not chunk:
                break
            buf += chunk
    return json.loads(buf.decode("utf-8")) if buf.strip() else {"ok": False, "error": "empty reply"}


def main() -> None:
    if len(sys.argv) < 3:
        print("usage: qa_ctl.py <host:port> <state|press|wait|screenshot|quit> [args...]")
        sys.exit(2)
    addr = sys.argv[1]
    line = " ".join(sys.argv[2:])
    print(json.dumps(send(addr, line), indent=2))


if __name__ == "__main__":
    main()
