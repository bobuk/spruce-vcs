Require one-time login for network access to the spruce viewer

Protect spruce serve with one request-level access policy shared by page rendering and POST handling. Keep the existing local workflow and CSRF protection.

- Add --public-read and --public-url https://host[:port] to Cmd::Serve and ServeOpts. Reject invalid external URLs. Network reads require login by default because spruce cannot determine repository visibility. --public-read permits guest reads only.
- Replace the wildcard Host exemption in review::init and permissive origin_ok behavior. Validate Host on every request using the actual socket destination and port, local names and addresses for direct loopback access, or the configured external authority. Only direct loopback with a local Host bypasses login. Treat the external authority as network access even over loopback. Forwarded and X-Forwarded-* never grant local privileges. For every POST including login require an exact scheme, host and port match from Origin, falling back to Referer only when Origin is absent. Reject missing required, duplicate, ambiguous or conflicting headers.
- Allow network login only through the configured HTTPS reverse proxy. Direct network HTTP must neither request nor accept a code. Show setup guidance and only explicitly public content there. Check GET and HEAD before opening the repository or calling pages::route, including branch, journal, step and search links. With private reads expose only login and its necessary static assets before authentication. Preserve Cache-Control: no-store for private data and forms.
- On a fresh network-enabled startup, including a configured proxy with loopback bind, print a cryptographically random code with at least 128 bits of entropy once to stderr. Accept it through a POST form for 10 minutes and consume it atomically on first success. Restart issues a new code. Bound limiter storage and return 429 for further attempts after five failures per address or 30 server-wide within a minute, restoring access when the window ends.
- Issue a separate random session identifier in a host-only cookie with HttpOnly, SameSite=Strict, Secure and Path=/. Keep sessions in process memory and enforce an absolute eight-hour lifetime on the server. Restart invalidates both code and session. Neither secret may appear in URLs, redirects, journals, server state, serve status or startup JSON. Preserve the single compatible JSON line and existing fields.
- Use the same authorization decision for forms and review::post. Guests receive no action forms or CSRF keys. Even a valid separately obtained key cannot authorize a guest. Cover comment, request changes, approve, merge, close, reopen and fork from a journal step. Authenticated users retain existing action rules and CSRF checks. --read-only allows authenticated reading but forbids all actions and background fetch.
- Preserve local startup, --open, --port 0, status, stop and theme switching. Starting again against a running viewer must preserve its policy and issue no new code. Do not introduce accounts, roles, hosting API queries or a TLS server.
- Add web unit tests in the new auth module with a controlled clock, concurrent redemption and simulated socket addresses. Assert exactly one successful redemption, wrong, expired and reused codes, both limiter thresholds, bounded storage, 429 recovery, forged and expired sessions, and the Host/Origin/Referer matrix for loopback, concrete network addresses, IPv4 and IPv6 wildcard binds. Include spoofed forwarding headers, proxy requests over loopback and direct HTTP denial.
- Add tests/viewer_login.rs using the real CLI in temporary repositories and homes with a local proxy fixture. Assert the read and action matrix above, including GET and HEAD denial before repository access, no guest keys, unchanged repository state for each rejected action, successful authenticated actions, read-only fetch suppression, cookie attributes, cache headers, restart revocation and secret exclusion from every listed channel. Assert startup JSON compatibility, repeated startup policy and --open using a stub opener. Keep lifecycle and theme regressions in tests/serve.rs. Update tests/review.rs to reject POST without both Origin and Referer and exercise matching Referer fallback. Replace Host: x with the actual listener authority in e2e, journal_hygiene, overlap, search, undo and usage tests.
- Update README and serve --help with both flags and defaults. Document code and session lifetimes, restart revocation, the sensitive prompts and command output exposed by public journal reads, and a working HTTPS proxy example with a backend port inaccessible from the external network, fixed Host and preserved Origin. Add assertions in viewer_login.rs for help, documentation and agreement between the example and the proxy fixture.
- «you check» [open: file README.md] [check: person, risk of leaking login secrets] Review the documented proxy and login workflow for accidental disclosure of the one-time code or session cookie in your deployment.

## Files

- `crates/spruce-vcs-web/src/auth.rs`
- `crates/spruce-vcs-web/src/lib.rs`
- `crates/spruce-vcs-web/src/review.rs`
- `crates/spruce-vcs-web/src/pages.rs`
- `crates/spruce-vcs-web/src/control.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/tests/viewer_login.rs`
- `crates/spruce-vcs/tests/serve.rs`
- `crates/spruce-vcs/tests/review.rs`
- `crates/spruce-vcs/tests/e2e.rs`
- `crates/spruce-vcs/tests/journal_hygiene.rs`
- `crates/spruce-vcs/tests/overlap.rs`
- `crates/spruce-vcs/tests/search.rs`
- `crates/spruce-vcs/tests/undo.rs`
- `crates/spruce-vcs/tests/usage.rs`
- `README.md`