#!/usr/bin/env python3
"""Regenerate docs/serve.png — the page `craft serve` opens, on a phone.

The screenshot used to be taken by hand at a desktop width, which is how it
came to show a layout nobody sees on the device most of the flow happens on.
This drives the real server in `--demo` mode (no Google account, nothing
created) through headless Chrome at a 390pt phone viewport, 2x for retina,
and writes the PNG the site embeds. Run it through `make capture-serve`,
which builds the binary first.

Chrome is driven over the DevTools protocol with plain sockets — a dozen
messages is well within what RFC 6455 asks of a client — so there is no
dependency here beyond Chrome itself.
"""

import base64
import json
import os
import pathlib
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
WIDTH, HEIGHT, SCALE = 390, 780, 2  # iPhone-class viewport minus browser chrome, retina
PORT = 8731
TOKEN = "capture-serve-token"

# The demo tag screen, the exact URL `craft serve --demo` redirects to after
# making a property (see `create` in src/serve/views.rs): the raw tag on show
# rather than the agent prompt, so the picture is the tag itself.
TAG = "/tag/G-DEMO1A2B3C4D?p=demo&n=Contoso%20Labs%20%28demo%29&show=tag"


def wait_http(url, timeout=20):
    end = time.time() + timeout
    while time.time() < end:
        try:
            with urllib.request.urlopen(url, timeout=1):
                return
        except Exception:
            time.sleep(0.2)
    sys.exit(f"nothing answered at {url}")


class Devtools:
    """One WebSocket to one tab, enough of RFC 6455 to send commands."""

    def __init__(self, url):
        _, rest = url.split("://", 1)
        hostport, path = rest.split("/", 1)
        host, port = hostport.split(":")
        self.sock = socket.create_connection((host, int(port)))
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall(
            f"GET /{path} HTTP/1.1\r\nHost: {hostport}\r\n"
            f"Upgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode()
        )
        buf = b""
        while b"\r\n\r\n" not in buf:
            buf += self.sock.recv(4096)
        assert b"101" in buf.split(b"\r\n")[0], buf
        self.buf = buf.split(b"\r\n\r\n", 1)[1]
        self.seq = 0

    def _read(self, n):
        while len(self.buf) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise EOFError("devtools socket closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _frame(self):
        b1, b2 = self._read(2)
        length = b2 & 0x7F
        if length == 126:
            length = struct.unpack(">H", self._read(2))[0]
        elif length == 127:
            length = struct.unpack(">Q", self._read(8))[0]
        return b1 & 0x0F, self._read(length)

    def send(self, method, params=None):
        self.seq += 1
        data = json.dumps({"id": self.seq, "method": method, "params": params or {}}).encode()
        header = bytes([0x81])
        n = len(data)
        if n < 126:
            header += bytes([0x80 | n])
        elif n < 65536:
            header += bytes([0x80 | 126]) + struct.pack(">H", n)
        else:
            header += bytes([0x80 | 127]) + struct.pack(">Q", n)
        mask = os.urandom(4)
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
        self.sock.sendall(header + mask + masked)
        return self.seq

    def wait(self, seq):
        parts = []
        while True:
            opcode, payload = self._frame()
            if opcode == 8:
                raise EOFError("devtools closed the connection")
            if opcode not in (1, 2, 0):
                continue
            parts.append(payload)
            if opcode != 0:
                msg = json.loads(b"".join(parts))
                parts = []
                if msg.get("id") == seq:
                    if "error" in msg:
                        sys.exit(f"devtools: {msg['error']}")
                    return msg.get("result", {})

    def call(self, method, params=None):
        return self.wait(self.send(method, params))


def main():
    if not pathlib.Path(CHROME).exists():
        sys.exit(f"Chrome not found at {CHROME}")

    craft = subprocess.Popen(
        [str(ROOT / "target/release/craft"), "serve", "--demo", "--no-open",
         "--port", str(PORT), "--token", TOKEN, "--idle", "0"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    chrome = None
    try:
        wait_http(f"http://127.0.0.1:{PORT}/app.css")
        with tempfile.TemporaryDirectory(prefix="capture-serve-",
                                         ignore_cleanup_errors=True) as profile:
            chrome = subprocess.Popen(
                [CHROME, "--headless=new", "--remote-debugging-port=0",
                 f"--user-data-dir={profile}", "--no-first-run",
                 "--no-default-browser-check", "--hide-scrollbars",
                 "--force-color-profile=srgb", "about:blank"],
                stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
            )
            # Chrome prints the DevTools URL on stderr.
            ws = None
            end = time.time() + 20
            while time.time() < end and ws is None:
                line = chrome.stderr.readline().decode(errors="replace")
                if "DevTools listening on" in line:
                    ws = line.split("DevTools listening on", 1)[1].strip()
            if ws is None:
                sys.exit("Chrome never printed its DevTools URL")

            base = ws.replace("ws://", "http://").split("/", 3)[:3]
            tab = json.load(urllib.request.urlopen("http://" + base[2] + "/json/list"))
            page_ws = next(t["webSocketDebuggerUrl"] for t in tab if t["type"] == "page")
            dt = Devtools(page_ws)
            dt.call("Page.enable")
            dt.call("Emulation.setDeviceMetricsOverride",
                    {"width": WIDTH, "height": HEIGHT, "deviceScaleFactor": SCALE,
                     "mobile": True})

            # The handshake first, the way the browser does it: hand the run
            # token over once and take the cookie, so every route after this
            # is the guarded one a person actually sees.
            dt.call("Page.navigate", {"url": f"http://127.0.0.1:{PORT}/"})
            time.sleep(0.5)
            dt.call("Runtime.evaluate", {"expression": f"""
                fetch('/session/key', {{
                    method: 'POST',
                    headers: {{'Content-Type': 'application/x-www-form-urlencoded'}},
                    body: 'k={TOKEN}'
                }})
            """, "awaitPromise": True})

            dt.call("Page.navigate", {"url": f"http://127.0.0.1:{PORT}{TAG}"})
            time.sleep(1.0)  # let the stylesheet and the paint settle

            # A guard bounce would photograph the sign-in page instead of the
            # tag, so fail loudly rather than ship the wrong picture.
            title = dt.call("Runtime.evaluate",
                            {"expression": "document.title", "returnByValue": True})
            if "G-DEMO1A2B3C4D" not in title["result"]["value"]:
                sys.exit(f"landed on the wrong page: {title['result']['value']!r}")

            # The tag screen is meant to fit a phone without scrolling — the
            # prompt box scrolls inside itself, the page must not. Fail here
            # rather than ship a picture (and a page) that makes people scroll.
            height = dt.call("Runtime.evaluate",
                             {"expression": "document.documentElement.scrollHeight",
                              "returnByValue": True})["result"]["value"]
            if height > HEIGHT:
                sys.exit(f"the tag page scrolls on a phone: {height}pt tall, "
                         f"screen is {HEIGHT}pt")
            print(f"tag page fits the phone: {height}pt of {HEIGHT}pt")

            # The whole page, not just the viewport: captureBeyondViewport
            # takes everything below the fold without scrolling artifacts.
            shot = dt.call("Page.captureScreenshot",
                           {"format": "png", "captureBeyondViewport": True})
            out = ROOT / "docs/serve.png"
            png = base64.b64decode(shot["data"])
            out.write_bytes(png)
            px_w, px_h = struct.unpack(">II", png[16:24])
            print(f"wrote {out.relative_to(ROOT)} ({px_w}x{px_h}px, whole page)")

            # The pages declare the PNG's pixel size so the browser reserves
            # the right box before it loads. Write the real size here rather
            # than by hand: a stale height is how the picture came to claim
            # three screens for a page that fits one.
            for name in ("serve.html", "agents.html"):
                page = ROOT / "docs" / name
                fixed, n = re.subn(r'(src="serve\.png" width=")\d+(" height=")\d+',
                                   rf"\g<1>{px_w}\g<2>{px_h}", page.read_text())
                if n != 1:
                    sys.exit(f"{name}: expected one serve.png <img>, found {n}")
                page.write_text(fixed)
                print(f"{name}: serve.png declared {px_w}x{px_h}")
    finally:
        for proc in (chrome, craft):
            if proc is not None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()


if __name__ == "__main__":
    main()
