#!/bin/sh
# GUI acceptance of the AI panel and universal actions, run by hand before a release.
# Non-graphical checks live in `make check` and CI. All graphical checks run on the test VM's
# real desktop, one GTK test per process. Set KORTERM_TEST_VM to the SSH host alias of the VM
# (default: the alias from your SSH config named korterm-test-vm).
set -eu
for program in cargo timeout ssh scp python3; do
    command -v "$program" >/dev/null 2>&1 || { printf 'Missing required program: %s\n' "$program" >&2; exit 1; }
done
vm=${KORTERM_TEST_VM:-korterm-test-vm}
case "$vm" in
    -*|*[!a-zA-Z0-9._-]*) printf 'KORTERM_TEST_VM must be an SSH host alias\n' >&2; exit 2 ;;
esac
# One directory per run, so concurrent runs never delete each other's test binary.
remote="/home/ivan/korterm-ai-check/run.$$"
runtime=$(mktemp -d /tmp/opencode/korterm-actions.XXXXXX)
cleanup() {
    result=$?
    trap - EXIT HUP INT TERM
    rm -rf -- "$runtime"
    if [ "${KORTERM_KEEP_TEST_ARTIFACTS:-0}" != 1 ]; then
        timeout --kill-after=5s 30s ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$vm" "rm -rf -- $remote" || { if [ "$result" -eq 0 ]; then result=1; fi; }
        cargo clean --profile dev || { if [ "$result" -eq 0 ]; then result=1; fi; }
    fi
    exit "$result"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
# Isolated runtime for ordinary PTY checks; no shell hooks are installed.
chmod 700 "$runtime"
export XDG_RUNTIME_DIR="$runtime"
export TERM=xterm-256color
ssh_opts="-o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=10 -o ServerAliveCountMax=2"
# PTY checks and the test binary: non-graphical, so they run here.
cargo test -p korterm-core --locked "$@" -- --test-threads=1
cargo test -p korterm-ai --locked "$@" -- --test-threads=1
# Two PTY tests need the test VM; they name it through KORTERM_TEST_VM.
export KORTERM_TEST_VM="$vm"
cargo test -p korterm-core --locked "$@" global_budget_includes_completed_episodes_and_releases_on_drop -- --ignored --test-threads=1
cargo test -p korterm-core --locked "$@" ssh_sudo_nested_shell_episode_without_hooks -- --ignored --test-threads=1
cargo test -p korterm-ui --lib --locked "$@" -- --test-threads=1
# Obtain the actual artifact, never guess a Cargo hash or run GTK locally.
cargo test -p korterm-ui --lib --locked "$@" --no-run --message-format=json > "$runtime/artifacts.jsonl"
python3 -c '
import json,sys
artifacts=[json.loads(line) for line in open(sys.argv[1]) if line.startswith("{")]
paths=[a["executable"] for a in artifacts if a.get("reason")=="compiler-artifact" and a.get("executable") and a.get("target",{}).get("name")=="korterm_ui"]
if len(paths)!=1: raise SystemExit("Expected exactly one korterm_ui test executable")
print(paths[0])
' "$runtime/artifacts.jsonl" > "$runtime/binary"
binary=$(cat "$runtime/binary")
# Dedicated directory; do not replace the installed app or use the VM's normal profile.
timeout --kill-after=5s 30s ssh $ssh_opts -- "$vm" "mkdir -p $remote/bin $remote/artifacts"
timeout --kill-after=5s 120s scp $ssh_opts -- "$binary" "$vm:$remote/bin/ui-tests"
timeout --kill-after=5s 30s scp $ssh_opts -- scripts/vm-gui-tests.py "$vm:$remote/vm-gui-tests.py"
for run in run episode card style host-dialog hover; do
    case "$run" in
        episode) filter="--filter gtk_episode_notifications_and_linked_attachment_remove" ;;
        card) filter="--filter gtk_command_card_copy_insert_run_save_share_details_row" ;;
        style) filter="--filter gtk_hosts_style_parses_without_warnings_and_clips" ;;
        host-dialog) filter="--filter gtk_host_dialog_is_resizable_and_compact" ;;
        hover) filter="--filter gtk_hover_preview_" ;;
        *) filter="" ;;
    esac
    # shellcheck disable=SC2086
    timeout --kill-after=5s 1200s ssh $ssh_opts -- "$vm" "python3 $remote/vm-gui-tests.py $remote/bin/ui-tests --output $remote/artifacts/$run $filter"
done
