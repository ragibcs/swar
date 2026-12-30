# AGENTS.md: rules for Swar
Read docs/PLAN.md before any task. Work only on the phase named in the prompt.

## Never
- Never guess the TinyASR API. Read the source at the pinned commit first.
- Never add Python, Electron, a web view, cloud calls or telemetry.
- Never do allocation, locking, logging or I/O in the audio callback.
- Never press Enter in another app. Never auto-paste after an error or crash.
- Never log transcript text, audio or window titles.
- Never use unwrap/expect on I/O, device, permission or model paths.
- Never add a dependency without stating why and its license.
- Never claim a test passed unless you ran it. List what you could not test.

## Always
- Run: cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
- Write the test with the code.
- Record measurements in docs/BENCHMARKS.md with CPU, commit and model hash.
- End each task with: changed files, commands run, results, open risks.
