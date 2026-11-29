# Task workflows

These are intent checklists. Discover the exact command spelling from `wx <group> --help` (and product docs) for the installed binary. The placeholders below are roles, not a fixed argv contract. Do not send test messages unless the user asked.

## Resolve and send

1. List accounts and select the intended one (account help).
2. Find the recipient via contact/chat search help; resolve to a stable ID. Clarify only a genuine ambiguity.
3. Read send help for supported payloads (text, image, file, video, voice, share, quotes, mentions) and idempotency flags.
4. Submit the requested content once with a task-specific idempotency key when supported.
5. Inspect the returned state. Keep the ID and key. Use the send-receipt / job lookup path from help. A needs-review result ends submission; still report what happened.

For files, use a path on the machine running `wx`. The CLI uploads bytes to the selected daemon; a gateway-local filename is not automatically accessible to remote execution.

## Requested login

1. Inspect the account's current state first. Preserve an already working session.
2. Read auth/login help for the requested strategy (QR, saved device, official profile, and so on).
3. Start one attempt. If a QR image is produced, retrieve it with the documented QR/output command and present it through the agent's supported image mechanism.
4. Ask the user to scan or approve when needed. Poll the same attempt with the documented status command. Use its actual state; do not loop forever or treat QR creation as successful login.

Official profile paths belong to the daemon host and require exclusive ownership. These flows do not guarantee that phone approval or a QR code can be skipped.

## Download a received attachment

1. Read the selected chat's messages (message-list help) and identify the intended message and attachment.
2. Inspect media-retrieval help for qualities, cached-only behavior, output path, and wait/detach options.
3. Retrieve the selected copy to a truthful local filename.
4. If a job is returned or the wait ends, inspect that job. Report a local output path only after the file is actually written. Preserve the delivered format and choose a matching extension.

## Requested group changes

1. Resolve the exact group and member IDs using group/member help (search vs live lookup).
2. Inspect current membership before a change.
3. Submit only the requested member set and topic with one intent key when the command accepts one.
4. A partial result, invitation outcome, or needs-review is not permission to create another group, change participants, or retry the mutation.

For token administration and profile maintenance, use the installed command help and the user's explicit requested scope. Do not search for an owner's secret or broaden a key to make an unrelated task work.
