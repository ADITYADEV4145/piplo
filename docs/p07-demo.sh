#!/bin/sh
set -eu
cargo run --release --locked -p piplo-cli -- report-demo <<'COMMANDS'
Compare the latest two reports and make a summary
Actually, only compare latency and accuracy
Make it a table
preview
stop
approve
Compare the latest two reports and make a summary
Actually, only compare latency and accuracy
Make it a table
preview
approve
approve
undo
quit
COMMANDS
