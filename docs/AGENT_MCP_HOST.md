# MCP Host Sessions and Confirmation Tokens

The security gate between an agent channel (MCP stdio, local
IPC) and the Crabby semantic action bus. Implemented in
`crates/crabby-agent/src/host.rs`; operator guide in
[AGENT_BUS.md](AGENT_BUS.md).

## Why this layer exists

The bus below the gate (`Registry::call`, and the per-app
facades under it) takes an actor string, grant state, and a
`confirmed: bool` from its caller. That is the right shape for
in-process host code — the CLI and the demo are the operator —
and the wrong shape to expose to an agent: a transport that
forwards tool arguments would let the agent write
`_confirmed: true`, `actor: "admin"`, or
`permissions: ["*"]` into its own call and approve and
authorize itself. Earlier audits flagged exactly this
caller-asserted confirmation as the flaw to close before any
transport could be trusted.

The host gate therefore owns every security decision and
accepts none of them from the agent:

- **Sessions are host-owned.** The host opens a session with an
  actor label and grant patterns; both are private, immutable
  fields. Each transport binds one session (the stdio process,
  the IPC server) and the agent cannot name, switch, or widen
  it. Effective grants are registry grants ∩ session grants,
  deny by default at both layers. Revoking a session drops its
  pending tokens.
- **Identity is transport-derived.** The audited actor is the
  session's host-chosen label. `actor`, `session_id`,
  `permissions`, `grants`, `confirmed`, `approved` (and their
  `_`-prefixed spellings) in tool arguments or IPC envelopes
  are stripped before planning, hashing, or dispatch — they
  cannot influence the outcome even if a future transport
  forgets to filter them.
- **Confirmation is a host-approved, single-use token** (next
  section), never a boolean the agent asserts. The gate
  force-disables the registry's client-confirmation trust on
  construction, so `--trust-client-confirmation` is deprecated
  and ignored on agent transports (it remains only for the
  in-process CLI/demo path, where the caller is the operator).

## Threat model

In scope: a requesting agent (model, script, plugin) whose
only surface is MCP tools or the IPC socket, including a
prompt-injected or malicious one trying to self-approve,
spoof identity, widen grants, replay an approval, substitute
a different plan under an approved token, spend another
session's token, or exhaust host memory with pending plans.
Also a same-user local process without the IPC token.

Out of scope: code running in-process with direct filesystem
access (not an OS sandbox); a same-user process that can read
the IPC token file (trusted to *ask*, still bound by grants
and host approval); TOCTOU races by a hostile local process
swapping symlinks between plan and execute (the core file
policy re-validates at execution, but plan/execute is not
atomic); a compromised host process or approver.

## Confirmation flow

1. **Request.** The agent calls a confirmation-gated tool
   without a token. The gate strips reserved keys, checks
   session and registry grants, validates and plans the exact
   action/arguments (files actions produce the core agent's
   real plan), and issues a token: 256 bits from the OS RNG
   (`/dev/urandom`, `BCryptGenRandom` on Windows via
   foundation), of which only the SHA-256 hash is kept in
   memory. The token record binds the plan hash — SHA-256
   over length-prefixed session id, actor, action id,
   canonical arguments, and plan text — plus expiry (default
   120 s, host-configurable 5–600 s). At most 64 live tokens;
   expired records are swept. The agent receives the plan,
   plan hash, token, and expiry with code
   `needs_confirmation`.
2. **Approval (host-side only).** Issuance is not approval: a
   fresh token is `Pending` and executes nothing. It becomes
   executable only through a decision the agent channel cannot
   reach — the approver callback the host installs
   (`Host::set_approver`: synchronous GUI prompt, operator
   terminal prompt, or an explicit pre-approval policy), or a
   later host call to `Host::approve` / `Host::deny` for a
   deferred (asynchronous GUI) decision. There is deliberately
   no tool, IPC action, or argument that maps to approval.
   Approvals and denials are audited (`approved` / `denied`
   outcomes) under the session actor.
3. **Execute.** The agent re-calls the same tool with the same
   arguments plus `_confirmation_token` (MCP) /
   `confirmation_token` (IPC). The gate re-checks, in order:
   session binding, not consumed, not expired, not denied,
   plan hash matches the presented action/arguments, and
   host-approved. It then consumes the token *before* running
   the stored action with the stored arguments, so a failed
   execution cannot be replayed either. Presenting the token
   early, with substituted arguments, or from another session
   is rejected without consuming it, so the legitimate holder
   can still execute after approval.

Distinct stable error codes: `needs_confirmation` (pending),
`confirmation_denied`, `confirmation_expired`,
`confirmation_replayed`, `confirmation_plan_mismatch`,
`confirmation_wrong_session`, `confirmation_unknown`,
`too_many_pending_confirmations`, `quota_exceeded`,
`session_revoked`,
`unknown_session`, plus the bus codes (`permission_denied`,
…). Every rejection is audited.

Dry-runs (`_dry_run: true`) plan without issuing a token or
consulting the approver. Ungated reads and mutations execute
immediately under session grants. `bus.undo` is gated like the
original action: planning resolves the original descriptor,
so the session must hold that grant, and undo needs its own
approved token, and only by the actor that created the undo
id (session `*` excepted). `bus.actions` lists only actions
granted to the session (zero grants, empty list; MCP
`tools/list` likewise); `bus.audit` is a sensitive read
needing an explicit grant and returns only the session
actor's entries unless both grant layers are `*`. Sessions
carry a request/mutation quota with optional expiry and a
per-session pending-prompt cap, so a looping agent cannot
fatigue the approver or exhaust the global pending pool.
`bus.session` is answered by the host gate with
session-effective grant state (registry ∩ session), never the
registry's wider grants: it returns the session's actor, its
own grant patterns, allowed-action list and counts
(total/available/allowed/readonly/mutating/confirmation-gated/
sensitive), per-app totals, the confirmation TTL, and this
session's pending/approved/denied confirmation counts. It
echoes no other session, no token, and no registry grant
patterns, and unknown/revoked sessions are refused. Meta reads
charge the session quota like any other request.

## Operator postures

- **Default (no approver):** gated mutations plan and pend,
  then expire unexecuted. Safe for read-mostly MCP setups;
  grants alone never mutate unattended.
- **`--preapprove-confirmations`:** the host approver approves
  every planned mutation in the session. This is the
  replacement for the old trust-client-confirmation workflow
  (MCP host already prompted, or unattended automation), with
  the decision moved host-side: the agent still cannot
  trigger it, tokens stay single-use and plan-bound, and every
  approval is audited. Launching with it means accepting
  unattended mutations within the grants — keep grants narrow.
- **`serve-ipc --prompt`:** the approver asks on the server
  terminal at plan time, showing the exact arguments as well
  as the plan (escaped; oversized arguments are denied rather
  than approved truncated); the client then presents the
  token to execute the approved plan once.
- **GUI approval window (`crabby-agent-host`):** the shipped
  suite window. It owns one host, serves MCP stdio on a side
  thread (`live::SharedHost`: one mutex-guarded host plus an
  approval inbox), and installs a deferring approver: gated
  mutations land in the window's pending queue with the exact
  actor, action, description, plan, arguments, plan hash and
  expiry countdown. Approve/Deny buttons (or A/D keys; Enter
  deliberately does nothing) call the host-side
  `approve`/`deny`; the agent still re-presents its token to
  execute once. Agent-influenced text is sanitized before
  rendering (controls/bidi shown as visible escapes) and
  oversized arguments are labelled truncated, never silently
  cut. `--preapprove-confirmations` is refused in this binary:
  with a window attached, the human is the approver. Live
  suite-app hosting is on by default here (`--no-live` opts
  out); see AGENT_BUS.md. Screenshots:
  `screenshots/apps/agent-host/` (Light/Dark/Glass, demo data).
- **Embedded host (other suite GUI):** install an approver
  that shows the plan in a native prompt, or defer and call
  `approve`/`deny` from the UI. `Host::pending` lists live
  confirmations for display (plan, actor, description,
  exact arguments, expiry; never the
  token, which only exists as a hash at rest — the approver
  callback receives the token handle for deferred decisions).

## What remains

- **Windows named pipe IPC:** implemented with the same host
  session binding as the Unix socket, a current-user-only
  DACL, first-instance creation, and no TCP fallback; CI's
  Windows job runs the round-trip test, but it has not yet
  been verified on real Windows hardware.
- **In-process registry API:** `Registry::call` still accepts
  caller-asserted actor/confirmation by design for host code.
  It must never be wired directly to an agent channel; the
  transports in this crate go through the gate, and new
  transports must too.
- **Per-app facades** still take a bus-resolved `confirmed`
  flag as defense in depth; that flag now originates only
  from host approval (or the operator's own CLI call), never
  from agent input.
- **Session persistence / multi-client IPC:** one session per
  server process today. Per-connection sessions (distinct
  actors/grants per IPC client) can layer on the same gate
  when a host needs them; tokens are already session-bound.
