# noq-proto

This is a copy of version 1.7.0 of the QUIC state machine that iroh uses, with
one change by BreezeRDP, listed in `breezerdp.patch` and marked "BreezeRDP" in
the source: the fix for RUSTSEC-2026-0524 from quinn-proto 0.11.19. A server's
Retry with a long token made the end that dials panic or ask for gigabytes.
The tests in `src/tests` and the benchmarks are left out. The licences are
noq's own. This copy goes as soon as a noq with the fix is published.
