# Outcomes and recovery

Exit-code numbers and status field names are defined by the installed CLI and the product [CLI reference](https://thisnick.github.io/agent-wechat/reference/cli/#exit-codes). Re-check those sources when unsure. The rules below stay useful across versions.

## Inspect more than the exit code

- Zero can mean completed work or successfully queued work.
- A nonzero code may still leave durable state (a job, receipt, or attempt). Read stdout/stderr before deciding the next step.
- A client wait ending does not cancel daemon-side work; look up the returned ID with the status/lookup command help documents for that kind of work.
- Access denied, login required, and interactive challenges (phone approval, QR) need the user's existing credentials or approval—not a broader token invented to unblock the read.

## Idempotency

Keep one idempotency key for one exact intent (same account, recipient, content, and options). After a lost response or timeout, look up the existing receipt/operation with that key or returned ID. Do not create a new key to "retry" the same intent.

`needs_review`, unknown, or similarly uncertain outcomes end submission. Report what you have (key, IDs, last state). Do not resubmit, switch recipients, or invent a second mutation to clear the uncertainty.

## Recovery bounds

- Local writeback/repair uses already owned bytes and receipts; it must not resend or start a new transfer unless the user explicitly requests a new send and help shows a safe path.
- Eligibility for retry/cancel belongs to the installed command help for that job or operation.
- History sync or a similar-looking message in the chat does not prove an uncertain send was accepted.
- If no operation ID was returned, preserve the original key and error for reconciliation instead of inventing a lookup command.
