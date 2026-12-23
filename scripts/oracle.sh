#!/bin/sh
# Run the oracle suite: a real Excel, asked whether what xlsplice wrote opens
# clean.
#
#   scripts/oracle.sh                 every case, over the fixtures
#   scripts/oracle.sh CORPUS_DIR      and over the packages under CORPUS_DIR
#   scripts/oracle.sh -- NAME         one case, by name
#
# The whole output, traced, is kept in target/oracle/last-run.log.
#
# `cargo mutants` cannot reach these cases, because they are ignored. To see a
# new case fail, change one expected answer in it and run it by name here.
#
# Everything here is one thing: exporting what the suite reads, so that a
# variable typed on a line of its own — which sets a shell variable the child
# process never sees — cannot quietly turn `require` off and make a suite of
# skips look like a suite of verdicts.
#
# It takes a turn at Excel for each package: Excel opens and quits once per
# package, another run that asks through office-oracle alternates with this
# one, and the oracle refuses to start if Excel has a window that is not its
# own. It does not take the screen: each package is opened behind
# whatever is in front, nothing is typed, and dialogs are answered through
# accessibility, so the machine stays usable for anything but Excel. See
# ADR-0001 in the office-oracle crate, which was ADR-0006 here.

set -eu

# A skip is a failure here. This is the machine the oracle is meant to run on,
# so an oracle that cannot answer means the harness is broken rather than the
# machine being the wrong one.
OFFICE_ORACLE=require
export OFFICE_ORACLE

case "${1-}" in
-- | "") ;;
*)
	XLSPLICE_CORPUS=$1
	export XLSPLICE_CORPUS
	shift
	;;
esac
[ "${1-}" = "--" ] && shift

# The verdict is read off the screen, so the terminal this runs in needs
# Accessibility permission. Without it System Events answers nothing about any
# application and every package looks like a timeout, so it is asked about
# first, plainly, rather than left to be discovered case by case.
# Asked about one named process, which is the shape the suite itself uses.
# Asking about every visible process is a stricter question than the suite
# ever asks — one process in the enumeration refusing fails the whole thing —
# and on 2026-09-14 that is exactly what it did, on a machine where the suite
# would have run.
if ! /usr/bin/osascript -e 'tell application "System Events"
	if not (exists process "Finder") then return "no Finder to ask about"
	return (count of windows of process "Finder") as text
end tell' >/dev/null 2>&1; then
	echo "This terminal cannot read the screen, so the oracle has no verdict to give." >&2
	echo >&2
	echo "What is refused is narrow: Apple Events work, and System Events will say" >&2
	echo "how many processes there are and refuse to say how many windows they have." >&2
	echo "That is the Accessibility permission, and it belongs to this terminal." >&2
	echo >&2
	echo "Grant it in System Settings, Privacy & Security, Accessibility. If it is" >&2
	echo "listed and enabled already the entry has gone stale, and the checkbox does" >&2
	echo "not clear a stale entry — it edits it. Remove it instead, quit the terminal," >&2
	echo "and start it again, which makes the next call ask:" >&2
	echo >&2
	echo "  tccutil reset Accessibility <this terminal's bundle id>" >&2
	echo >&2
	echo "Note that \`UI elements enabled\` answers true while the calls deny, so it is" >&2
	echo "no use as a check. The probe above is the one that tells the truth." >&2
	exit 1
fi

# Every run keeps its whole output, with what Excel was seen to do, in one
# file under target/. A run is minutes of someone's machine, and its output
# is read through whatever filter the reader reached for: on 2026-12-10 a
# filter dropped the one line that said why a case had no answer, and the
# reason was gone. The file is overwritten by the next run.
root=$(cd "$(dirname "$0")/.." && pwd)
log="$root/target/oracle/last-run.log"
mkdir -p "$root/target/oracle"
OFFICE_ORACLE_TRACE=1
export OFFICE_ORACLE_TRACE

running() {
	/usr/bin/pgrep -f 'MacOS/Microsoft Excel' >/dev/null 2>&1
}
running && before=yes || before=no

# `--nocapture` because the counts the suite prints — how many packages Excel
# actually saw — are the difference between a case that passed and a case that
# ran, and libtest hides them otherwise. The exit status is carried out of the
# pipe through a file, because a POSIX shell has no pipefail. It is caught
# with `||`, because under `set -e` a failing run would otherwise end the
# group before the status was written, and the script with it, before it
# could say an Excel was left behind or where the log is.
status_file="$root/target/oracle/.status"
{
	status=0
	cargo test --test oracle -- --ignored --test-threads=1 --nocapture "$@" 2>&1 || status=$?
	echo "$status" >"$status_file"
} | tee "$log"
status=$(cat "$status_file")
rm -f "$status_file"

# Each case quits Excel when it is done with it, so an Excel still running
# afterwards is one the run left behind: on 2026-12-10 a failed case left one
# showing an empty Book1. Said rather than killed, because it may be someone's.
if [ "$before" = no ] && running; then
	echo >&2
	echo "Excel is still running after the run, though it was not before. A case" >&2
	echo "may have left it behind; quit it before the next run, or the oracle will" >&2
	echo "refuse to start." >&2
fi
echo >&2
echo "The whole run, with what Excel was seen to do, is in $log" >&2
exit "$status"
