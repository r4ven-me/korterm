#!/usr/bin/env python3
"""Run on the test VM's real desktop; one Rust GTK test per process, never Xvfb."""
import argparse
import os
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--filter", default="gtk_universal_")
    parser.add_argument("--display", default=":0")
    args = parser.parse_args()
    env = dict(os.environ)
    env.update(DISPLAY=args.display, XAUTHORITY=str(Path.home() / ".Xauthority"),
               DBUS_SESSION_BUS_ADDRESS=f"unix:path=/run/user/{os.getuid()}/bus",
               XDG_RUNTIME_DIR=f"/run/user/{os.getuid()}", GDK_BACKEND="x11",
               GSK_RENDERER="cairo", TERM="xterm-256color")
    subprocess.run(["wmctrl", "-lp"], env=env, check=True, timeout=10)
    binary = str(args.binary.resolve(strict=True))
    # Only ignored tests need the real desktop; the others already run in the normal local gate.
    listing = subprocess.check_output([binary, "--list", "--ignored"], env=env, text=True,
                                      timeout=20)
    tests = [line.removesuffix(": test") for line in listing.splitlines()
             if line.endswith(": test") and args.filter in line]
    if not tests:
        parser.error(f"no tests match {args.filter!r}")
    if args.filter == "gtk_universal_":
        required = {f"ai_panel::tests::gtk_universal_{scenario}"
                    for scenario in (
                        "command_card_insert_immediate_run_confirmed_and_revoked",
                        "card_run_refuses_revived_permissions_and_lifecycle",
                        "command_result_has_no_editor_or_automatic_pty_write",
                        "command_permissions_reload_before_click_and_confirmation",
                        "agent_run_requires_confirmation_captures_output_and_blocks_web_tools",
                        "agent_run_skip_output_returns_queued_only",
                        "agent_run_refuses_cancelled_stale_changed_and_revoked_requests",
                        "hide_stops_capture_and_selection_never_falls_back_to_screen")}
        missing = required.difference(tests)
        if missing:
            parser.error(f"missing universal-action tests: {sorted(missing)}")
    args.output.mkdir(parents=True, exist_ok=True)
    failures = []
    for test in tests:
        print(f"\n=== {test} ===", flush=True)
        try:
            result = subprocess.run(
                ["timeout", "--kill-after=5s", "120s", binary, test,
                 "--ignored", "--exact", "--test-threads=1", "--nocapture"],
                env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                text=True, timeout=130)
            output = result.stdout
            # A miss or a non-ignored test must not be reported as a successful GUI check.
            passed = result.returncode == 0 and "1 passed; 0 failed" in output
        except subprocess.TimeoutExpired as error:
            output = f"outer timeout: {error}"
            passed = False
        print(output, flush=True)
        log_path = args.output / (test.replace("::", "-") + ".log")
        if passed:
            log_path.unlink(missing_ok=True)
        else:
            log_path.write_text(output)
            failures.append(test)
    print(f"Passed {len(tests) - len(failures)}/{len(tests)}; failures: {failures}")
    return bool(failures)


if __name__ == "__main__":
    sys.exit(main())
