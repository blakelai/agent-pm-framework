# Offline verification of assigned Evidence identities

The four runs used framework efb5a8d315ca5e078e34296183f6d104b3ed139a and test input c2648bdbeb12dba673added974e2b4d8057973cb. Use the fixture root README at that revision to reproduce. The macOS arm64 pm-agent 0.2.10 executable SHA-256 was d3bcb58244508197f23dced85a4edfce2653a9967c324dff352213114b5c15ff. Its package SHA-256 was a3db1ab0f9bed8bf90aa29a9ef8173d11accad1a2b4aaa5f6b43f192401d5e2c.

Each case started from a fresh Vault with the native preflight and a loopback-only scripted author, reviewer and operator. Preflight also checked B-PARTIAL-FRESH. The scripted author passed the source search locator directly to read and supplied a mnemonic, source ID, locator and claim to pm evidence. It read the returned locator and used the resulting document ID downstream. The operator independently checked the saved Evidence path, ID and digest.

| Per protocol | Requests including reviews | Reviewed saves | Assigned record | Tool errors | Validation errors / warnings |
| --- | ---: | ---: | --- | ---: | ---: |
| B-FULL | 79 | 14 | EVD-BOOK-PRINT-NEED | 0 | 0 / 11 |
| G | 36 | 4 | EVD-COURSE-PILOT | 0 | 0 / 6 |

Responses and Chat Completions matched on request and call counts, receipt sequence, question states, gates, warnings and exit codes. Validate, coverage, trace and plan exited zero in all four runs. See [metrics](metrics.json) for per-run hashes and observations. Replays generate fresh record timestamps and Question IDs.

B-FULL checked the first-print rule and three mapped criteria before a separate reprint answer. The subsequent publication and adoption produced four mapped criteria. Both PBIs remained proposed and unassigned. Development needs 2.0 days against 1.2 available in A. The 0.8 gap makes development in B and 1.0 QA day in C conditional.

G saved the early BRD, reviewed revision and conditional roadmap with data governance still open. One trace blocker remains. The native plan verified capacity only. The separate 56–89 development day range against 80.58 through June 28 has an 8.42 high-end shortfall. Analysis and QA demand remain unknown. No detailed backlog, committed dates, live model evaluation, product test or UAT is inferred.
