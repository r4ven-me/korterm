#!/usr/bin/env python3
"""Bounded offline production-app fixture on the test VM's real X11 desktop."""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--root", type=Path, required=True,
                        help="new isolated run directory; must not already exist")
    parser.add_argument("--seconds", type=int, default=180)
    parser.add_argument("--shell", choices=("bash", "zsh", "fish"), default="bash")
    args = parser.parse_args()
    if not 10 <= args.seconds <= 600:
        parser.error("--seconds must be between 10 and 600")
    binary = str(args.binary.resolve(strict=True))
    root = args.root.resolve()
    root.mkdir(parents=True, exist_ok=False)
    root.chmod(0o700)
    config = root / "config/korterm"
    config.mkdir(parents=True)
    artifacts = root / "artifacts"
    artifacts.mkdir()
    fixture = root / "fixture"
    fixture.mkdir()
    (fixture / "иван").touch()
    shell_args = {"bash": ["/bin/bash", "--noprofile", "--norc"],
                  "zsh": ["/bin/zsh"], "fish": ["/usr/bin/fish"]}
    (config / "config.yaml").write_text(
        "ai-assistant: false\nprofiles:\n  - name: VM fixture\n    command: "
        + json.dumps(shell_args[args.shell]) + "\n")
    (config / "ai.yaml").write_text("active: local-mock\nallow-command-execution: true\n")
    command = f"find {fixture} -type f -iname 'иван'"
    # Only the default fixture path characters are accepted in this developer tool.
    if any(c not in "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789/_-." for c in str(root)):
        parser.error("--root must be a plain absolute ASCII path without shell metacharacters")
    answer = "<command_suggestion>" + json.dumps(
        dict(command=command, purpose="Find the fixture file", risks=[]),
        ensure_ascii=False) + "</command_suggestion>"
    now = int(time.time())
    history = dict(version=1, save_attachments=False, conversations=[dict(
        id="vm-run-fixture", title="VM Cyrillic Run fixture", binding=dict(label="local fixture"),
        created_at=now, updated_at=now, turns=[dict(role="assistant", content=answer)])])
    subprocess.run(["zstd", "-q", "-o", str(config / "ai-history.json.zst")],
                   input=json.dumps(history).encode(), check=True, timeout=10)
    env = dict(os.environ, DISPLAY=":0", XAUTHORITY=str(Path.home() / ".Xauthority"),
               DBUS_SESSION_BUS_ADDRESS=f"unix:path=/run/user/{os.getuid()}/bus",
               XDG_RUNTIME_DIR=f"/run/user/{os.getuid()}", XDG_CONFIG_HOME=str(root / "config"),
               XDG_DATA_HOME=str(root / "data"), XDG_CACHE_HOME=str(root / "cache"),
               HISTFILE="/dev/null", INPUTRC="/dev/null",
               GDK_BACKEND="x11", GSK_RENDERER="cairo")
    subprocess.run(["wmctrl", "-lp"], env=env, check=True, timeout=10)
    def interrupted(signum, _frame):
        raise SystemExit(128 + signum)

    for signum in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(signum, interrupted)

    # timeout supplies a second deadline even if the Python wrapper is killed.
    with (artifacts / "app.log").open("w") as log:
        process = subprocess.Popen(["timeout", "--kill-after=5s", str(args.seconds + 10), binary],
                                   env=env, stdout=log, stderr=log, start_new_session=True)
        owned = {}

        def remember_descendants():
            table = {}
            for entry in Path("/proc").iterdir():
                if not entry.name.isdecimal():
                    continue
                try:
                    fields = (entry / "stat").read_text().rsplit(") ", 1)[1].split()
                    table[int(entry.name)] = (int(fields[1]), fields[19])
                except (OSError, ValueError, IndexError):
                    continue
            parents = {pid for pid, started in owned.items()
                       if pid in table and table[pid][1] == started}
            if process.pid not in owned and process.poll() is None:
                parents.add(process.pid)
            while True:
                children = {pid for pid, (ppid, _) in table.items() if ppid in parents}
                if children.issubset(parents):
                    break
                parents.update(children)
            for pid in parents:
                if pid in table:
                    owned.setdefault(pid, table[pid][1])

        def signal_owned(signum):
            for pid, started in owned.items():
                try:
                    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
                    if fields[19] == started:
                        os.kill(pid, signum)
                except (OSError, IndexError):
                    pass
        print(f"Supervisor PID={process.pid}; artifacts={artifacts}; budget={args.seconds}s", flush=True)
        try:
            for _ in range(20):
                remember_descendants()
                time.sleep(0.1)
            if process.poll() is not None:
                raise RuntimeError(f"app exited early: {process.returncode}; see app.log")
            print(f"Owned process IDs: {sorted(owned)}", flush=True)
            subprocess.run(["wmctrl", "-lp"], env=env, check=True, timeout=10)
            subprocess.run(["scrot", str(artifacts / "01-start.png")], env=env,
                           check=True, timeout=10)
            print("Enable AI in Preferences → Plugins; Close; F4; Saved conversations → Continue; Run.", flush=True)
            print("Use a second SSH connection for xdotool/scrot; Ctrl-C ends only this fixture.", flush=True)
            deadline = time.monotonic() + args.seconds
            while time.monotonic() < deadline:
                remember_descendants()
                if process.poll() is not None:
                    raise RuntimeError(f"app exited before the observation budget: {process.returncode}")
                time.sleep(0.1)
            subprocess.run(["scrot", str(artifacts / "99-final.png")], env=env,
                           check=True, timeout=10)
            print("Observation budget complete (not an assertion that Run passed).", flush=True)
        finally:
            remember_descendants()
            # PTY shells may have their own sessions: kill recorded descendants too,
            # checking start times to avoid signalling a recycled PID.
            signal_owned(signal.SIGTERM)
            time.sleep(0.5)
            signal_owned(signal.SIGKILL)
            process.wait(timeout=5)


if __name__ == "__main__":
    main()
