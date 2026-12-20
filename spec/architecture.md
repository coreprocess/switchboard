# Architecture

Switchboard is an agent platform: it stores agent definitions, runs agent sessions, gives each session an isolated
sandbox, keeps credentials away from models and scripts, and connects agents to people through Microsoft Teams and a
web interface, and to people's local agents through MCP. Models come from the deploying project's own Azure resources.

The HTTP API follows the resource shapes and field names of Claude Managed Agents (agents, environments, vaults,
memory stores, skills, deployments, sessions, events), so a setup written for that platform can be imported. It is a
subset; section 11 lists what is left out. [README.md](../README.md) covers setup and configuration,
[teams.md](teams.md) the behaviour in Teams.

## 1. Workspaces

| Path | Holds |
|---|---|
| `rs/crates/switchboard-core` | Domain types, IDs, validation, ports (traits) and text rules. No I/O. |
| `rs/crates/switchboard-db` | PostgreSQL: migrations (`db/migrations`), typed access, leases, notifications |
| `rs/crates/switchboard-models` | Model providers (Claude and OpenAI on Azure), model catalogue, Azure credentials |
| `rs/crates/switchboard-sandbox` | Sandbox providers: Azure Container Apps Sandboxes, Docker (development) |
| `rs/crates/switchboard-engine` | The agent loop: tools, MCP, subagents, advisor, skills, memory, compaction, budgets |
| `rs/crates/switchboard-openid` | Signing keys of OpenID providers (Entra ID, Bot Framework) |
| `rs/crates/switchboard-teams` | Teams: bot, Graph, conversations, relay, cards, jobs, channel tools |
| `rs/crates/switchboard-server` | The one binary: HTTP API, MCP server for local agents, sign-in, web app hosting, workers |
| `ts/app` | Web interface (React, Fluent UI, Vite) |
| `ts/libs/api` | API client types, generated from `spec/openapi.json` |
| `spec/` | This document and the generated `openapi.json` |
| `dev/` | Local operation, development resources in Azure |
| `sandbox/` | The sandbox image |

`core` depends on nothing. `engine` uses `db` and reaches models and sandboxes only through the ports in `core`.
`teams` keeps its own tables and reaches sessions only through `SessionService` in `core`. `server` puts the parts
together.

## 2. Runtime

One binary, several identical pods, PostgreSQL as the only shared state. Every pod serves HTTP and runs the workers.

- **Session lease.** A session is run by the pod that holds its lease (`sessions.lease_owner`, `lease_until`, 60 s,
  renewed every 20 s). A pod stops at once when a renewal fails. After a crash another pod takes over.
- **Wake-up.** `NOTIFY switchboard_events` carries `<session id>` after events are committed. Every pod listens; a
  sweep every 15 s finds what a lost notification missed. Notifications only wake; the tables decide.
- **At most once.** A tool call is recorded (event committed) before it runs. If a pod dies while a call runs, the
  next pod reports the call to the model as interrupted with unknown outcome; it never repeats the call.
- **Recorded first.** The Teams part records a session, with the ID it will have, before it creates it. If the pod dies
  in between, another pod notices that the session does not exist and ends the record; a session that was created is
  always followed.

## 3. API

- IDs come from Switchboard alone. Whoever brings definitions from elsewhere matches them by name.
- A change replaces the whole definition (`PUT`). Agents are versioned: the change names the version it is based on.
  Changes to deployments and environments can name the `updated_at` they are based on, changes to memory files the hash.
  When someone else saved since, the answer is `409`.
- Definitions are archived, not deleted, so sessions keep what they were made from.
- The role check sits on groups of routes (everyone, users, admins, services), not in the handlers.
- `spec/openapi.json` is generated from the code; a test fails when it is out of date. The web app's types come from it.
- The event stream sends stored events with their `seq`, and previews of text that is still being written. A client
  that lost the connection continues after the last `seq` it saw.

## 4. Sessions, events, transcripts

- `events` is the append-only log people and integrations see, numbered by `seq` per session without gaps in the order
  of commits. Incoming events (`user.*`) have `processed_at = null` until the session takes them.
- `transcript` is what the model sees, per thread: provider-neutral messages. Reasoning that a provider needs back is
  kept as an opaque block tagged with provider and model, and is dropped when the model changes.
- System prompt and tool list of a thread are fixed when it starts and stored byte for byte. Providers cache and check
  the beginning of a conversation, so a later change of the agent must not reach it.
- A **thread** is one agent's conversation inside a session: the main thread and one per subagent. All threads of a
  session share its sandbox. An **advisor** is a single question to another model with the conversation so far; it has
  no thread.

A turn: take queued messages → call the model → record and run tool calls → repeat until the model ends its turn.
Messages that arrive during a turn wait for its end; `user.interrupt` stops it. Custom tools and confirmations pause
the session (`session.status_idle` with `requires_action`); their results resume it.

Status: `running`, `idle`, `terminated`. A model error is retried within the turn; `session.error` says so.

## 5. Models

Terraform deploys models and names the AI resources in `MODEL_RESOURCES` (Azure resource IDs). Switchboard lists each
resource's deployments through Azure Resource Manager (cached five minutes) and offers them by deployment name. The
catalogue shows provider, model, version and where inference runs (`eu`, `us`, `global` or the region), derived from
the deployment's SKU and location. Which model an agent uses is a field of the agent; nothing is blocked globally.
`MODEL_CATALOG` (JSON) can list deployments statically instead, and carries prices and context windows that the
built-in table does not know. A budget needs a price: a session with a budget on a model without one is refused.

Calls use the pod's Entra identity; role "Cognitive Services User" covers listing and calling. Claude goes through
the Messages API, OpenAI models through the Responses API with `store: false`.

## 6. Sandboxes

The image needs `bash`, `rg` and `tar`; `sandbox/Dockerfile` has what agents usually want.

One sandbox per session, created at the first tool call that needs it. Commands run as short polls on a detached
process, so a command may outlive a poll, a proxy limit or a pod. An unused sandbox is suspended by Azure after 15
minutes, also under a running command, which goes on when it resumes. It is deleted with its session or when the
session is archived.

Layout: `/workspace` (working directory), `/workspace/skills/<name>`, `/mnt/memory/<store>`,
`/mnt/session/uploads/<path>`.

**Network.** An environment is `unrestricted` or `limited` to hosts; everything else is denied by the sandbox's egress
proxy.

**Credentials.** Nothing secret enters a sandbox. An `environment_variable` credential appears there as a random
placeholder. For the credential's hosts the egress policy calls `POST /hooks/egress` on Switchboard, authenticated by
a token per sandbox; Switchboard replaces the placeholder in the request's headers (also inside `Basic` credentials)
and returns the changed headers. A placeholder sent to any other host stays a placeholder. The Docker provider has no
egress proxy: it passes real values, does not limit the network, and is refused outside development.

A `github_app` credential has no secret at all. Azure Key Vault signs the app's assertion with a key that never leaves
it, GitHub exchanges the assertion for a token of one hour, and each pod keeps such tokens in memory until shortly
before they end. A token works for one account (organisation or user) only, so the hook takes the account from the
request's path or search, else the credential's first one; a script chooses another one with
`<placeholder>.<account>`, which GraphQL requests need. Calls of GitHub's MCP server choose by their `owner`, `org` or
`query`.

## 7. MCP servers of agents

Switchboard calls MCP servers itself (Streamable HTTP), never the sandbox. Credentials come from the session's
vaults, matched by server URL: `static_bearer`, `mcp_oauth` with refresh, `github_app`, or `azure_identity`. The last
one has no secret: Switchboard gets a token of its own identity for the server's app registration, and only for servers
that `MCP_IDENTITY_SERVERS` names, checked when a credential is stored and at every use. A refresh is serialised
through a row lock, since refresh tokens rotate, and finishes also when its caller is cancelled. Admins connect an
OAuth credential in the web interface (discovery, dynamic client registration, PKCE).

**Files.** Servers hand out links for what does not fit into a tool's result: results to download, places to upload
to. A sandbox often cannot reach the server, so Switchboard carries such files too. The built-in tools `mcp_download`
and `mcp_upload` take a link and a path in the sandbox; an agent has them when it has the toolset and the toolset of
at least one MCP server, whatever the environment's network rules are. Switchboard calls the link itself (`GET`, or
`PUT` with the file as the body) and reads or writes the file through the sandbox provider. A link must have the
scheme, host and port of one of these servers, without a user or password in it. No credential goes along, since the
link carries what its server asks for, and a redirect is not followed. Only an answer with status 200 is a file. When
an upload's answer does not come, the agent is told that the outcome is unknown. A file is held in memory on its way
and has at most 30 MB.

## 8. MCP server for local agents

`/mcp` (`switchboard-server/src/mcp`) lets a person's local agent talk to the deployments. It is not part of
`spec/openapi.json`; the protocol describes itself.

**Protocol.** Streamable HTTP without sessions or streams: every request stands alone and gets one JSON answer, so any
pod can serve it. Clients of revision 2026-07-28 and of the handshake revisions since 2025-03-26 are served.

**Conversations.** A conversation is a session, started and continued through the same code as the API. Its metadata
names the person (`created_by`, `created_by_id`). A tool that waits follows the session's events, woken like the event
stream, and returns when the agent rests, needs a person, or 50 seconds are over. A result has two parts: facts from
Switchboard as JSON (state, what to do next, link, cost, and `after`, the last event it covers), and the agent's words,
marked as information from another program. `after` leaves out what the client has seen; the latest answer always comes,
so a lost response loses nothing.

**Files.** `create_upload` returns a link that takes files with `PUT`; `start_conversation` and `send_message` give
uploads to the session in the transaction that records the message, and tell the agent the paths in a
`[switchboard:files]` text. An upload belongs to the first session that gets it. Before each sandbox tool call,
uploads that the sandbox lacks are written to `/mnt/session/uploads/<file ID>/<name>`; `files.placed_in` names the
sandbox that has them, so a new one gets them again. In the other direction, the built-in tool `share_file` copies a
file out of the sandbox and records `agent.file`; a report lists the files since the latest message with download
links and names the earlier ones. Names are stripped of characters that mean something to a shell, since local agents put
them into commands. Links are sealed like the state of a sign-in and need no storage.

**Confirmations.** No tool decides about tool calls: the local model would confirm in place of its person. The result
says what the session waits for and links to it. A custom tool's result comes from the integration that knows the
tool, so a waiting tool keeps waiting for it.

**Sign-in.** Entra ID registers no clients by itself, so Switchboard is the authorisation server of MCP clients and
signs people in at Entra behind it, as a confidential client whose assertion is the pod's federated token.

1. Registration stores nothing: the client ID is the sealed registration. Only public clients with loopback redirect
   URIs are accepted.
2. `/oauth/mcp/authorize` shows which client asks. Only the person's confirmation, bound to the browser by a cookie,
   leads on to Entra; without it, a foreign page could use an existing Entra session to get a code.
3. The callback checks the role and gives the client a code (two minutes, once, PKCE).
4. Access tokens last an hour; refresh tokens rotate, and each refresh asks Entra for the role again. A sign-in ends
   after 30 days, when Entra refuses, or when a code or a used refresh token comes back. A refresh token works again
   for a minute, for a client that lost the answer.

Between these steps the state travels sealed under a key derived from `MASTER_KEY`. `mcp_sign_ins` and `mcp_tokens`
hold codes and tokens as SHA-256 hashes and Entra's refresh token encrypted; codes and refresh tokens are redeemed with
conditional writes.

## 9. Memory

A memory store is a set of text files (at most 100 kB each) with version history. A session sees its stores as
directories. Before each sandbox tool call, changes by other sessions are written into the sandbox; after it, changed
files are stored with the hash they were based on. Concurrent changes are merged by line; when that fails, the stored
version wins, the session's own version is kept in `/tmp/memory-conflicts`, and the tool result says so. Changes in
`read_only` stores are reverted.

## 10. Security

- People sign in with Microsoft Entra ID. App roles: `Switchboard.Admin` (everything), `Switchboard.User` (read,
  start and continue sessions). The Teams endpoint verifies Bot Framework tokens. `/mcp` takes only tokens that
  Switchboard issued for it, and always acts with the role `Switchboard.User`.
- Vault secrets are encrypted with AES-256-GCM under `MASTER_KEY` and never returned by the API.
- Content from people, tools and memory is data. Only Switchboard writes `[teams]` and `[switchboard:…]` header lines.
- Logs carry IDs, sizes and outcomes, never secrets or content above `debug`.

## 11. Left out

Workflows, outcomes, the web search tool, schedules on deployments (jobs belong to Teams channels), GitHub repository
resources, webhooks, workspaces, and Anthropic's own skills (they are not redistributable).
