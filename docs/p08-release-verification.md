# P08 local release candidate

**Decision: portable gates pass; local macOS RC qualification is pending. Public distribution is blocked.** An unsigned build is for local evaluation only. Do not distribute it, bundle models or bypass macOS trust checks.

| Gate | Status | Evidence / rerun |
|---|---|---|
| Supported portable deterministic suite, ≥95% | PASS | 42/42 scenarios and 1,260/1,260 trials; [manifest](../benchmarks/p08-held-out-v1.tsv), [raw JSONL](../benchmarks/p08-portable-v1-linux.jsonl), `cargo run --release --locked -p xtask -- bench`. |
| Reducer Stop / Offline egress for portable suite | PASS | 1,000/1,000 interrupted replays, zero post-Stop fixture dispatches; Linux `strace -f -qq -e trace=%network unshare -Urn target/release/xtask bench` shows no network syscalls. This does not cover all native effect boundaries or providers. |
| Real-device performance | PENDING | Run the timestamp procedure in [benchmarks](benchmarks.md) on a named Mac. Record RAM, OS build, weights/provider, network, thermal state, cold/warm procedure and 30 trials per core scenario. Input-to-visible, voice-to-first-verified effect, dispatch-to-result, physical/spoken Stop, final completion, peak memory, idle CPU and frame misses lack native evidence. |
| Open-ended and provider tasks | PENDING | Not part of the deterministic denominator. Typed fixture replay only; [P06 comparisons](p06-cloud-verification.md) are simulated, not live quality, latency or cost. No credentials used or live spend. |
| Reliability and control on Mac | PENDING | Run the [native checklists](status.md) and a 60-minute soak. Check every native effect boundary, sleep/wake, monitor changes, low disk, memory pressure, model crash, permission revocation and offline restart. Require zero unauthorized or duplicate effects, offline egress or effects admitted after cancellation. |
| Native compile, tests and link | PASS | [P08 hosted CI at `9739397`](https://github.com/ADITYADEV4145/piplo/actions/runs/49788300513), Apple Silicon `macos-15`. |
| Bundle generation and archive integrity | PASS | [Hosted macOS job](https://github.com/ADITYADEV4145/piplo/actions/runs/49788300513/job/153389017177): checksum, extraction, plist, executable, fixture and notice checks. The unsigned archive was generated in runner scratch storage, not published. |
| Headless bundle lifecycle | PASS | Same hosted job: install into a disposable directory, first headless launch, same-build replacement, additive migration of a synthetic older spend schema, Teach data preservation, synthetic model removal, and app-only uninstall. |
| Interactive clean install and cross-release migration | PENDING | Follow the clean-account checklist below. Headless same-build replacement does not verify LaunchServices, TCC, Finder, UI first run or upgrade between separately versioned releases. |
| Dependency advisory, license and ban checks | PASS | `cargo deny --all-features --locked check` and `cargo audit`. Updated `serde_json` and `rtrb`. Lockfile-only Torch dependencies have narrow documented audit exceptions and are banned from the supported build graph. Remaining audit warnings are reported, not treated as release clearance. See [third-party notices](../THIRD-PARTY-NOTICES.md). |
| Signing, notarization and redistribution clearance | PENDING | Developer ID signing and notarization need authorized credentials. Review upstream notices and redistribution requirements before distribution. No updater. |
| Owner source-code license | PASS | Aditya selected [MIT](../LICENSE-MIT) OR [Apache-2.0](../LICENSE-APACHE). The choice does not clear the separate binary distribution gates. |

## Build and inspect on Apple Silicon

From the source checkout:

```sh
cargo run --release --locked -p xtask -- package "$HOME/Piplo-local-rc"
cd "$HOME/Piplo-local-rc"
shasum -a 256 -c SHA256SUMS
ditto -x -k Piplo-unsigned-arm64.zip extracted
plutil -lint extracted/Piplo.app/Contents/Info.plist
./extracted/Piplo.app/Contents/MacOS/piplo-desktop --verify-bundle
cd -
cargo run --release --locked -p xtask -- bundle-test \
  "$HOME/Piplo-local-rc/extracted/Piplo.app" "$HOME/Piplo-lifecycle-test"
```

Choose a new destination each time. Outputs are `Piplo.app`, `Piplo-unsigned-arm64.zip`, `SHA256SUMS` and `build.txt` (version, commit, dirty status and signing state). The packager uses Apple's `lipo`, `plutil`, `ditto` and the system `shasum`. The bundle includes both Piplo license texts, the third-party notices and synthetic reports, but no weights, models, secrets or CLI installer. Drafts that link to reports inside the app need that bundle to stay in place.

In a clean Mac account, place the verified extracted bundle in the account's Applications folder and launch it normally. Verify the menu bar appears; use Ask and Stop without granting capture permissions. Use the bundled executable with `--report-demo` and a disposable output directory to check links and Undo. For upgrades, keep a backup of the previous bundle and test copies of the spend ledger and Teach database. Check that existing data reopens and that old drafts still point to accessible sources. No migration between distinct installed release versions has been verified.

For explicit model removal, use the installer command from [P05](p05-local-verification.md) with `--metadata-4b remove ROOT` on a disposable installed model root, then check typed Offline operation. Quit and remove the app to uninstall it. Separately review `~/Library/Application Support/Piplo` (the spend ledger), any manually created drafts, Teach databases and model directories. Remove only data you intend to delete. If configured, remove only the corresponding `org.piplo.inference` Keychain items. Verify reinstall does not silently restore an opted-in provider.

## Profiling and limitations

The Linux release suite measures whole portable scenarios, not UI or effect admission latency. `perf stat` was unavailable under the host's `perf_event_paranoid=4` policy. Source review identified a bounded crop copy, generation checks that discard stale replies, and AX IPC bounded by a per-app timeout on a worker. The prior [P05 probes](p05-local-verification.md) report model cold load separately. [P06](p06-cloud-verification.md) describes one approved request and reservation per preview. No measured copy cost, AX blocking distribution, repeated-prompt overhead, or excess remote-request profile is available; no optimization is claimed. Use Instruments Allocations/Time Profiler on the reference Mac and compare only a single change against the same workload.

## Release notes

This candidate contains fixture-only verified Drive, offline and opt-in model paths, reviewed provider previews, and the report/Teach flow with one-shot Undo. It adds the portable release suite and Mac packaging command. Accessibility on arbitrary apps, native performance, install/upgrade, live providers and public distribution are not qualified.
