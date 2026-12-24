# Contributing to Crest Island

Thanks for wanting to help. Anyone can open an issue or a pull request. Only
the maintainer merges into `main`.

## Reporting a bug

Open an issue with the bug template. The most useful reports say:

- Windows version and build (`winver`), number of monitors and their scaling.
- What you did, what you expected, what happened.
- Whether it happens every time.

Please do not paste notification text, network names or other private details;
screenshots that show them should be cropped or blurred.

## Suggesting a feature

Open an issue with the feature template before writing code, so the approach
can be agreed first. Features that need injection into another process, admin
rights or telemetry will not be accepted.

## Pull requests

1. Fork the repository and make a branch from `main`.
2. Keep a pull request to one change. Describe what it does and how you tested it.
3. Before pushing, run:

   ```powershell
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```

4. Open the pull request against `main`. CI runs the same three checks.

## Rules of the codebase

- **Read the Microsoft Learn page before using an API**, and put its URL in a
  comment at the first use when the behaviour is not obvious. If something is
  not documented, say so in the comment and in the pull request.
- **No injection** into Explorer or any other process. **No admin rights.**
  **No telemetry.** Never save, log or send notification text, media history
  or audio.
- **The UI thread never waits** on system, network, Bluetooth or disk calls.
  Integrations live in `island-system`, each on its own thread, and report
  through the channel. Prefer system events to polling.
- `island-core` stays pure Rust: no `windows` dependency, no clocks, no threads,
  and new logic there comes with unit tests.
- **Never show fake data.** If something is not built, leave it out.
- If the app changes a Windows setting, it restores it on exit.
- A bug fix comes with a regression test where one is possible.
- Icons and artwork must be original.

## License

By contributing you agree that your contribution is licensed under the
[MIT License](LICENSE).
