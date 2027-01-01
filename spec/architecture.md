# Architecture

Switchboard is an agent platform: it runs agents, gives them isolated sandboxes, keeps credentials away from models and
scripts, and connects agents to people through a web app and Microsoft Teams, and to people's local agents through MCP.
Models come from the deploying project's own Azure resources.

It provides mechanisms and information; how agents work together is written in their prompts. It sets hard limits only
where they are needed: rights, the budget, who writes in a thread, how often a loop comes back, and tools that a person
has to allow. [README.md](../README.md) covers setup and configuration, [teams.md](teams.md) the behaviour in Teams.

## 1. Code

| Path | Holds |
|---|---|
| `rs/crates/switchboard-core` | Domain types, IDs, validation, ports (traits) and text rules. No I/O. |
| `rs/crates/switchboard-db` | PostgreSQL: migrations (`db/migrations`), typed access, leases, notifications |
| `rs/crates/switchboard-models` | Model providers (Claude and OpenAI on Azure), model catalogue, Azure credentials |
| `rs/crates/switchboard-sandbox` | Sandbox providers: Azure Container Apps Sandboxes, Docker (development) |
| `rs/crates/switchboard-artifacts` | The client of Lighttable, which keeps artifacts |
| `rs/crates/switchboard-engine` | The agent loop: crews, tools, MCP, skills, memory, compaction, budgets, loops |
| `rs/crates/switchboard-openid` | Signing keys of OpenID providers (Entra ID, Bot Framework) |
| `rs/crates/switchboard-teams` | Teams: bot, Graph, channels, threads, cards, the agents' Teams tools |
| `rs/crates/switchboard-server` | The one binary: HTTP API, MCP server for local agents, sign-in, web app hosting, workers |
| `ts/app` | Web app (React, Fluent UI, Vite) |
| `ts/libs/api` | API client types, generated from `spec/openapi.json` |
| `spec/` | This document, `teams.md`, `mcp-configuration.md` and the generated `openapi.json` |
| `dev/` | Local operation, development resources in Azure |
| `sandbox/` | The sandbox image |

`core` depends on nothing. `engine` uses `db` and reaches models, sandboxes and artifacts only through the ports in `core`.
Everything that starts or messages agents does so through `AgentService`; what adds tools to agents implements
`Integration`. `teams` does both and keeps its own tables. `server` puts the parts together.

## 2. The model

A **workspace** (`space`) holds everything else and is the boundary for rights.

An **environment** is what an agent can reach: packages, network, credentials, and the built-in tools and MCP servers
with a switch and a permission for each tool. **Skills** are folders with instructions, **memory stores** text files
that outlive agents. A **profession** is a stored setup for any number of agents; it never runs itself.

An **agent** is what runs. It has a conversation, a state and a place in a **crew**: the **lead** and every agent started
below it.

**Setup.** What an agent works with (`Setup`): environment, model and effort, system prompt, skills, memory stores,
the professions it may start, whether MCP clients reach it, whether it may read histories. An agent stores only its
source and its deviations (`Deviations`). The source is a profession, the agent that started it (its caller), or
nothing. Everything else is read from the source each time, so a change of a profession reaches every agent that inherits
from it with the next request to its model, down to the last subagent. System prompt, skills, memory and startable
professions can be extended or overridden, the other fields only overridden. `resolve` in `core/src/agent.rs` works
the setup out; the same function serves people and agents.

**What an agent passes on.** A subagent works in its caller's environment, or it starts from one of the professions the
caller may start and works in that profession's environment. Its caller gives it no more than the caller or the
profession has (`Setup::check_passed_on`). The switch for reading histories is the exception: a caller may give it
without having it.

**Budget.** The crew has the budget, not its agents: the one of its lead's profession, or its own. It counts in total or
per day, week or month in the installation's time zone. When it is used up, the agents of the crew are blocked until the
next period or until someone raises it. It is checked before every request to a model, repeated ones and summaries
included. Nothing is reserved: requests that are under way at that moment, of several agents perhaps, may exceed it a
little. Requests that were interrupted count with an estimate.

**Deleting.** Every deletion says first who is affected. A deleted skill or memory store vanishes from every setup, and
the agents are told. An environment goes only when nobody uses it. Agents of a deleted profession keep what they had
from it as their own. An agent goes with everyone below it, its loops and its registrations. A workspace has to be
empty. Agents that did nothing for as long as their workspace keeps them are deleted, from the bottom of a crew upwards;
an agent with a channel or a loop stays. Whoever still waits for an answer of one of them is told.

Setups name things inside JSON documents. Whoever saves one holds a shared lock on its workspace; whoever deletes something
or changes a profession locks the workspace for itself. So no setup is left with a name of nothing
(`switchboard-db/src/setups.rs`).

## 3. Runtime

One binary, several identical pods, PostgreSQL as the only shared state. Every pod serves HTTP and runs agents.

- **Crew lease.** A crew is run by the pod that holds its lease (`crews.lease_owner`, `lease_until`, 60 s, renewed every
  20 s). `crews.active` says that there is something to do. The pod works on every busy agent of the crew at the same
  time. It stops at once when it learns that the lease is another pod's, and before the lease ends when the database
  does not answer; after a crash another pod takes over. A pod runs at most 200 crews at the same time, which bounds
  its memory; it logs when it is full, and the other crews wait for a free place or another pod.
- **Steps.** What a pod writes for an agent it runs is a `Step`: a transaction that checks the lease. A pod that lost it can
  write nothing any more. The exception is what it notes about sandboxes and the files it put there: that is about the
  sandbox, whoever runs the agent.
- **Acting on others.** When an agent starts, changes, messages, stops or deletes others, the same transaction locks both
  and checks the lease of the one that acts, and that nobody stopped it (`By` in `switchboard-db/src/agents`).
- **Going to rest.** The holder gives the lease back only in a transaction that holds the crew's row and sees nobody busy.
  Whoever gives an agent something to do updates the same row, so nothing falls between the two.
- **Order of locks.** The workspace (for its definitions), then agents by ID, then their crew. Who stops or deletes an agent
  with everyone below it looks again once it has the locks, and begins anew when someone came in meanwhile.
- **Wake-up.** `NOTIFY switchboard_events` carries crew and agent after events are committed. Every pod listens; a sweep
  every 15 s finds what a lost notification missed. Notifications only wake; the tables decide.
- **At most once.** A tool call is recorded before it runs. If a pod dies while a call runs, the next pod reports it to the
  model as interrupted with unknown outcome; it never repeats the call. A call that has not begun begins no more once
  somebody stopped the agent.
- **Once from an integration.** What people do in Teams is kept until it is handled, and any pod may handle it again after a
  crash or an error. The message it leads to names it (`events.delivery_key`): of all messages with one key only the first
  is delivered, whoever it goes to. The key is locked before any row.

## 4. How an agent works

An agent is `working`, `sleeping` (nothing to do; a message, a result or a loop wakes it) or `blocked` (it would work
but cannot, with the reason). Some blocks end by themselves with their cause: a budget that is used up, a model that is
missing, deployed models that are not known at the moment, a setup that cannot be used. The others, such as a model that
failed again and again or whose answers were cut off six times in a row, need a new message; what had come before the
failure does not count as one. A turn: read what is new → ask the model → record and carry out its tool calls → repeat
until the model has nothing more to do. What to do next follows from the tables alone.

A request to a model that fails for a reason that may pass is sent again. When the connection or the provider failed,
eight times in all. While the provider limits the rate or is overloaded, for up to 30 minutes after the first such
refusal instead: a limit like that ends by itself, at a time no number of tries tells, and an agent that gave up would
wait for a message nobody knows to send. The pause doubles from two seconds to a minute; it is at least what the
provider asks for, at most two minutes, and by chance up to a quarter longer, so that agents which met a limit together
do not ask again together. The agent's log tells a wait at a rate limit, and one at an overload, at the first refusal,
then every five minutes and at its end, in the provider's words, which name the limit; a failure of another kind it
tells each time. A stop and a pod that shuts down end the wait at once; the budget is checked before every try. Nothing
about the tries is stored: a pod that takes the crew over asks anew.

**Everything is asynchronous.** Models want an answer to every tool call before they go on. A call that takes longer than
about a minute, or during which a message arrives, is answered with "still running", and the agent goes on; the result
reaches it later like a message, and wakes it if it sleeps. Subagents work the same way, and so do calls a person has to
allow.

**Messages** are events the agent has not read (`read_at`). They arrive between two steps, always with a header line
that says who wrote and on which way: a person in the web app, an MCP client for a person, another agent, a loop, an
integration, or Switchboard. Agents of a crew see each other and can message each other. An agent remembers which agents
above it wrote to it (`answers_to`). When it has nothing left to do, no open call and nobody below it who still owes it
an answer, the last thing it said since it read its latest message goes to each of them. When it is blocked, stopped or
deleted before that, they learn it from Switchboard, except the one that did it.

**Results** reach the model as the tool returned them. What Switchboard adds, such as the paths of files, stands after all
results of the step (`tool_calls.notes`), so that nothing inside a result can pass for Switchboard's words.

**Approval.** The environment can say that a person decides about every call of a tool. Such a call waits; the agent
gets the link to it, may pass it on, and goes on working. The decision is made only in the web app, by whoever may write
to the agent; a note that comes with it reaches the agent with the result. What counts is the environment at the moment
the call begins: a call that needs a person by then and was not allowed yet waits for one, and one for an MCP server
that has another address by now ends with an error.

**Stop** halts an agent and everyone below it. Its loops rest until it gets a message again.

**Loops** are messages an agent sets to come back to itself, every so many minutes or by a cron expression. People ask
the agent for them; the web app shows and ends them. A tick is left out while the agent works, is stopped, or is blocked
until something else ends, or when the last one is less than `LOOP_MIN_MINUTES` ago. A loop whose time never comes again
ends, and the agent is told. Every pod looks for ticks that are due; row locks decide which one hands a tick over.

**Cards** are Adaptive Cards an agent designs and places in its conversation, or in a thread in Teams. A click comes back to
it as a message with the action's data. A card takes one click until the agent changes it; a click names
the version of the card it was made on, and counts only while that is the current one.

**Files** come with messages on every way, and an agent can offer files to whoever reads its conversation. A file stays as
long as a message refers to it (`file_refs`); one that nothing refers to is removed after a day. What others are to keep
or to open elsewhere goes into an artifact (section 13).

**Histories.** With the switch, an agent reads messages, tool calls and results (not the reasoning) of its caller and
everyone below that caller; a lead reads everyone below it.

**Events and transcript.** `events` is the append-only log people and integrations see, numbered by `seq` per agent
without gaps in the order of commits. `transcript` is what the model sees: provider-neutral messages. Reasoning that a
provider needs back is kept as an opaque block tagged with provider and model, and is dropped when the model changes. The
system prompt and the tools of the latest request are stored byte for byte (`prefix`), since providers cache and check the
beginning of a conversation. When the setup changes, the prefix changes with the next request; models then lose their
earlier reasoning and read the conversation once more at full price. When a conversation gets too long, a summary takes
its place (`epoch`); the log stays complete.

## 5. API

- IDs come from Switchboard alone.
- A change replaces the whole definition (`PUT`) and names the state it is based on: the version of a profession or a
  skill, the `revision` of an agent, a workspace or a credential, the `updated_at` of an environment or a memory store,
  the hash of a memory file, the rights a member had. When someone else saved since, the answer is `409`. An old state of
  a profession is restored by saving it again.
- Credentials belong to an environment (`/v1/environments/{id}/credentials`), at most one per MCP server and per variable. A
  slash at the end of an address makes no other server of it. A secret for scripts belongs to the hosts it was entered
  for: it names the credential's revision, and a change that adds a host drops it.
- The role check sits on groups of routes (everyone, users, admins, services), not in the handlers. The handlers of the
  users' routes ask for the right in the workspace (section 6).
- `spec/openapi.json` is generated from the code; a test fails when it is out of date. The web app's types come from it.
- The event stream sends stored events with their `seq`, and previews of text that is still being written. A client
  that lost the connection continues after the last `seq` it saw.

## 6. Workspaces and rights

Everything belongs to one workspace, and what a setup names has to be of the same one. Models, Teams channels and the list
of people are shared by all.

- **People.** `people` records who signed in. `space_members` holds a person's rights in a workspace: `run`, `read_all`,
  `continue_all`, `configure`. At least one is set, and `continue_all` comes with `read_all`. Only admins write to it.
- **Check.** `Access` (`switchboard-server/src/access.rs`) is what a handler takes in place of the bare identity: the
  person and their rights in every workspace, read from the database for each request. Admins have every right
  everywhere. Without any right in the workspace the answer is `404`, as if the thing did not exist; with other rights it
  is `403`. Lists hold only what the caller may see.
- **Agents.** `run` starts crews from professions and chooses message, files, model and effort; such people read, message,
  stop and delete the crews they started. `read_all` reads all, `continue_all` also writes to all. Whoever writes to an
  agent also decides about its waiting calls. `configure` starts agents without a profession or with other
  deviations, changes the setup of agents and the budget of crews, and deletes any agent. Without `configure`, views
  leave out how agents and professions are set up.
- **Files** are read through an agent whose messages name them, by who may read that agent. In a message, people name only
  their own uploads.
- **Kept for admins,** also where someone may configure: the workspace's list of MCP servers, which its environments and
  credentials may name; credentials of the kinds `azure_identity` and `github_app`; environments with the network
  `unrestricted`; the assignment of channels; what is said about models.

## 7. Models

Terraform deploys models and names the AI resources in `MODEL_RESOURCES` (Azure resource IDs). Switchboard lists each
resource's deployments through Azure Resource Manager (cached five minutes) and offers them by deployment name. The
catalogue shows provider, model, version and where inference runs (`eu`, `us`, `global` or the region), derived from
the deployment's SKU and location. Nothing is blocked globally. `MODEL_CATALOG` (JSON) adds deployments that are not listed
there, and corrects or completes what is known of the others, such as prices and context windows. A budget needs a price: an agent of
a crew with a budget is blocked on a model without one.

Admins describe models: a league (1 is the strongest) and what a model is good at. Agents see that for every model and for
their own, so that they can choose models for their subagents.

Calls use the pod's Entra identity; role "Cognitive Services User" covers listing and calling. Claude goes through
the Messages API, OpenAI models through the Responses API with `store: false`.

## 8. Sandboxes

The image needs `bash`, coreutils (GNU's or those of uutils), GNU findutils, util-linux (`flock`, `setsid`), `sed`, `tar`
and `rg`, `curl` for `web_fetch`, and `apt-get`, `pip` or `npm` where environments name such packages.
`sandbox/Dockerfile` has these and what agents usually want.

A sandbox belongs to an agent and is created at the first tool call that needs it. A subagent works in its caller's
sandbox, in a working directory of its own, or in one of its own; one that starts from a profession always has its own.
Everyone in a sandbox has the same memory, the one of the agent it belongs to. Commands run as short polls on a detached
process, so a command may outlive a poll, a proxy limit or a pod. Azure suspends an unused sandbox after 15 minutes and
deletes it after 30 days of suspension. At the latest it is deleted with its agent.

An environment's network and credentials reach a sandbox with the next request or tool call of an agent that uses it.
Until then, processes that a resting agent left running keep the network they have, at most until the sandbox is
suspended; a deleted credential is worth nothing at once. Other packages or another environment need a new sandbox,
which is made as soon as nobody works in the old one; one that never got ready is replaced at once. Its files are lost,
and the agents are told: a sandbox is a work surface, not a store. Results too long for the conversation stay until the
sandbox goes. The files of a command (its output among them) are removed a day after it ended, by the next command
that starts in the sandbox, unless something the command started still runs.

**A full disk.** Every report of the shell's scripts names the size of the disk and what is free of it, space and
inodes; from 80 % in use, as long as no more than 4 GiB or 250 000 inodes are free, the result of `bash` says so. A
command needs files in the sandbox (the command itself, its output, the state of the shell). With less than 1 MiB or
fewer than 16 inodes free, the script that would start it starts nothing and says `full`, and when the command file
cannot be written, Switchboard asks the sandbox whether its disk is full. In both cases the command runs directly
instead: one call with the command in it and the output in its answer, for at most 30 seconds, ended inside the sandbox
with everything it started, and never repeated, since nothing in the sandbox says whether it ran. It has neither the
working directory nor the variables of earlier commands. The same happens when the sandbox could not be made ready for
a call of `bash` and its disk is full, so that an agent can always make room; the result says what was not prepared.
Other tools are not started then.

A command that fills the disk while it runs cannot leave its exit code: it is reported without one, with the reason,
and the working directory and variables of the shell stay as the last command left them that could write them.

Switchboard does not replace a sandbox whose disk is full or which fails otherwise: only the agent knows what in it is
still needed. `bash` with `replace_sandbox` does it for the agent: the sandbox is given up at the provider and in the
database before anything is asked of it, the agents that share it are told as after any replacement, and the call goes
on in a new one.

**Network.** An environment is `unrestricted` or `limited` to hosts; everything else is denied by the sandbox's egress
proxy.

**Credentials.** Nothing secret enters a sandbox. An `environment_variable` credential appears there as a random
placeholder. For the credential's hosts the egress policy calls `POST /hooks/egress` on Switchboard, authenticated by
a token per sandbox; Switchboard replaces the placeholder in the request's headers (also inside `Basic` credentials)
and returns the changed headers. A placeholder sent to any other host stays a placeholder. The Docker provider has no
egress proxy: it passes real values, does not limit the network, and is refused outside development.

A new sandbox waits for its hook. Azure calls a sandbox running before its network carries anything: for some seconds
after the start, up to half a minute, what it sends through the virtual network gets no answer. A request to a plain
host waits that long and passes; a request to a credential's host would be refused, because the proxy gives the hook
up after ten seconds. So before anybody works in a new sandbox with credentials, Switchboard lets it ask one of their
hosts for its headers (`HEAD /`, without a credential or placeholder) until the proxy lets a request through, for 40
seconds at most; a sandbox whose hook was not seen to answer is used all the same. Nothing is asked when the
credentials' hosts are patterns only, and nothing when a suspended sandbox resumes.

A `github_app` credential has no secret at all. Azure Key Vault signs the app's assertion with a key that never leaves
it, GitHub exchanges the assertion for a token of one hour, and each pod keeps such tokens in memory until shortly
before they end. A token works for one account (organisation or user) only, so the hook takes the account from the
request's path or search, else the credential's first one; a script chooses another one with
`<placeholder>.<account>`, which GraphQL requests need. Calls of GitHub's MCP server choose by their `owner`, `org`,
`organization` or `query`; in a search, an account that is excluded (`-org:…`) names none.

The credential is for the accounts it names. With `all_accounts` it is also for every account GitHub lists for the app
(`GET /app/installations`, all pages, without suspended installations). A pod keeps that list for five minutes, in
memory only; no pod needs another one's. A task of its own asks GitHub, one at a time for each app and for 30 seconds
at most, signing and all pages included. It belongs to no request: a sandbox waits ten seconds for the hook, and a
question that ended with whoever asked it would never be answered by a slow GitHub. Those who need the list meanwhile
wait for that one answer as long as they stay, also when it is a failure; a list is kept, a failure is not, so whoever
comes after one asks again; the task writes a failure to the log, since nobody may be left who would. Nobody who has a
list that is new enough waits, also not for a check, which always asks anew. A check waits for a question that was
asked before it, for its own and for tokens, and ends after 45 seconds as a whole with an error that says so. What
GitHub lists is not trusted: an installation counts only when its account's name is one an account can have. Who may
install the app is not checked, and cannot be: whoever installs it joins the credential, so the switch is for apps
whose installations the operator controls (a private app, or one that only the own enterprise can install).

A request then gets the token of the account it names when the credential names it or GitHub lists it. Otherwise, as
for public repositories of others, it gets the token of the default account: the first one the credential names, else
the oldest installation (the lowest ID). That one stays the same when the app is installed for more, but when its
installation is removed or suspended, the next oldest takes its place; a credential that names an account has a
default that never changes by itself. Names of the credential need no list. For every other name the list decides, so
while GitHub gives none, such a request is denied: a token of another account would fail on a private repository or
act as somebody else. Requests that name no account go on with the first account the credential names, and are denied
when it names none. The accounts GitHub lists stand in no prompt, where every new one would cost the model its cache;
an agent whose environment has a GitHub App asks for them with the tool `list_github_accounts`, and is told when a
variable is for other accounts than before.

## 9. MCP servers of agents

Switchboard calls MCP servers itself (Streamable HTTP), never the sandbox. Credentials come from the agent's
environment, matched by server URL: `static_bearer`, `mcp_oauth` with refresh, `github_app`, or `azure_identity`. The last
one has no secret: Switchboard gets a token of its own identity for the server's app registration, and only for servers
that `MCP_IDENTITY_SERVERS` names, checked when a credential is stored and at every use. A refresh is serialised
through a row lock, since refresh tokens rotate, and finishes also when its caller is cancelled. Who may configure a
workspace connects an OAuth credential in the web app (discovery, dynamic client registration, PKCE). The browser comes
back to a page of the web app, which hands code and state to the API with the person's own sign-in: only who began it can
finish it. Metadata counts only when it is about the server: its `resource` is the server's address or one above it, and
the `issuer` is the authorization server that was asked. A server's address has to be in the workspace's list; agents lose a server that is
taken off it.

A crew has one connection per environment and server, opened anew when somebody changes the credential. A server that is
slow to connect holds up no call of another. A server that cannot be connected to counts as failed and is asked again
after a minute. A connection that was opened is kept: when its server fails afterwards, each call is answered with the
reason, but the server does not count as failed until the connection is opened anew, by another pod that takes the
crew over or after a change of the credential or the configuration. Only a call the server refuses for its
configuration makes it count as failed at once. Of a server that counts as failed the agent is told once
that it is missing, and its log shows the failure once: what was shown is kept with the agent (in `prefix`), so neither
asking again nor another pod repeats it. It is shown again only for another cause, or after the server was available in
between. The reason that is told, kept and shown is cut after 500 characters, and so is the reason a credential keeps
for a sign-in that has to be repeated: most of such a reason is what a server or an authorization server wrote, at any
length. A cause is one of a closed list of short words of Switchboard's own (`Cause` in
`switchboard-engine/src/mcp/cause.rs`), and only that word is kept: a request without an answer (`unreachable`,
`timeout`, `connection-broke`), an HTTP status by its number (`status-503`), an answer or a list of tools that cannot be
read, an error the server answered with (`refused`, whatever its code and message), a configuration that is required
or cannot be read, something of Switchboard's own that failed, and the ways a sign-in fails. For tokens an
authorization server does not renew, the cause holds the HTTP status and the `error` of the answer where that is a code
of RFC 6749 or RFC 8707, and `other` for anything else. No text that a server, an authorization server, GitHub or
Azure wrote is part of a cause: that text is shown with the failure, and never decides whether it is shown. An HTTP
connection nobody uses is closed after four seconds, before a server closes it by itself and a request
meets the closed one. A session is ended when nobody uses it any more, and a server is told (`notifications/cancelled`)
when a call was stopped or took longer than 15 minutes. Model providers take only objects as tool schemas, without
`oneOf`, `anyOf` or `allOf` at the top: such a schema gets the properties of all its parts, and the tool's description
says the rest.

**Configuration.** A server can bring its own configuration page; [mcp-configuration.md](mcp-configuration.md) is the
contract and says how Switchboard keeps it. An admin opens the page per workspace and server. The server checks the
result, Switchboard stores it unread (`mcp_configurations`, with a revision from a sequence) and sends it in the `_meta`
of every request an agent of that workspace causes. A connection and its list of tools belong to a credential and a
revision, and a pod reads the revision whenever it uses the server: what another pod stored applies before the next
call. Configuring uses connections of its own, which say so in every request and are the only ones that declare MCP
Apps. Tools a server keeps for its pages never reach a model. A server that requires a configuration and has none is not
asked for its tools: its agents are told that it is missing and why, as for a server that cannot be reached. The page
runs in the browser in a sandboxed frame without an origin's name and without a network, begun by
`/mcp-view-loader.html`, which the server serves with a policy of its own and which is the only source the web app's
policy allows in a frame; the web app carries the page's messages to the API, at most four calls at a time. A
configuration stays the text its server wrote, from the server's answer through the database into every request: nothing
in between reads it into numbers.

**Files.** What does not fit into a tool's result goes over links of artifacts (section 13): the agent passes a tool a
link that reads or fills one artifact, and the server calls it. Switchboard carries nothing between the two.

## 10. MCP server for local agents

`/mcp` (`switchboard-server/src/mcp`) lets a person's local agent work with Switchboard's agents: list and start
professions, list agents, look at their state, send messages, read what was said, stop them. It is not part of
`spec/openapi.json`; the protocol describes itself.

**Protocol.** Streamable HTTP without sessions or streams: every request stands alone and gets one JSON answer, so any
pod can serve it. Clients of revision 2026-07-28 and of the handshake revisions since 2025-03-26 are served.

**Which agents.** What an agent says over `/mcp` goes on to the local agent's model, which Switchboard does not choose. So
only professions and agents are reached whose setup says so (`reachable_over_mcp`), checked with every call, with the
person's rights in the workspace. Messages from there are marked as written by a program for the person. What an agent
said is given to the client as information from another program. Waiting approvals, also those of the agents below, come
with the link to the web app; no tool decides about them.

**Files.** Local agents put files into artifacts, with Lighttable's own MCP server, and write the address into their
message. What is said about them, and the names of files an agent offered, comes with the messages; their contents do
not.

**Sign-in.** Entra ID registers no clients by itself, so Switchboard is the authorisation server of MCP clients and
signs people in at Entra behind it, as a confidential client whose assertion is the pod's federated token.

1. Registration stores nothing: the client ID is the sealed registration. Only public clients with loopback redirect
   URIs are accepted.
2. `/oauth/mcp/authorize` shows which client asks. Only the person's confirmation, bound to the browser by a cookie,
   leads on to Entra; without it, a foreign page could use an existing Entra session to get a code.
3. The callback checks the role, records the person and gives the client a code (two minutes, once, PKCE).
4. Access tokens last an hour; refresh tokens rotate, and each refresh asks Entra for the role again. A sign-in ends
   after 30 days, when Entra refuses, or when a code or a used refresh token comes back. A refresh token works again
   for a minute, for a client that lost the answer.

Between these steps the state travels sealed under a key derived from `MASTER_KEY`. `mcp_sign_ins` and `mcp_tokens`
hold codes and tokens as SHA-256 hashes and Entra's refresh token encrypted; codes and refresh tokens are redeemed with
conditional writes.

## 11. Memory

A memory store is a set of text files (at most 100 kB each) with version history. A path is a file or a directory, never
both; a write that would make it both is refused. An agent sees its stores as directories, read-only or read and write.
Before each sandbox tool call, changes by others are written into the sandbox; after it, changed files are stored with
the hash they were based on, in the store that was mounted when the call began, and only while the pod has the crew's
lease. Concurrent changes are merged by line; when that fails, the stored version wins, the agent's own version is kept
in `/tmp/memory-conflicts`, and the tool result says so. Changes in read-only stores are reverted.

A comparison that fails in any step fails as a whole, so nothing is deleted in a store because a file could not be read.
A file that cannot be stored, or cannot be written into the sandbox, is named in the tool result and tried again with the
next call.

## 12. Security

- People sign in with Microsoft Entra ID. App roles: `Switchboard.Admin` (everything in every workspace),
  `Switchboard.User` (what the person's rights in a workspace cover, section 6). The Teams endpoint verifies Bot
  Framework tokens. `/mcp` takes only tokens that Switchboard issued for it, and always acts with the role
  `Switchboard.User`.
- Rights are read from the database for every request. An open event stream ends after 30 minutes at the latest, so
  a right that was taken away does not outlive it by more.
- Secrets of credentials are encrypted with AES-256-GCM under `MASTER_KEY` and never returned by the API.
- Content from people, tools, memory and other agents is data. Only Switchboard writes `[teams]` and `[switchboard:…]`
  header lines; the engine makes the text of people, agents and definitions neutral when it builds what a model reads.
  A system prompt is the exception: people with `configure` write it, and it may name header lines to explain them.
  Results of calls stay as they are, since agents work with files byte by byte; the agents' instructions say that a header
  line inside of one is not Switchboard's.
- A configuration page of an MCP server is content of that server: it is shown only in a frame that reaches neither
  the web app nor the network (section 9), and every message from it is validated.
- Logs carry IDs, sizes and outcomes, never secrets or content above `debug`.

## 13. Artifacts

[Lighttable](https://github.com/coreprocess/lighttable) keeps artifacts: files and folders with an address, rights and
an end. It is optional; `Artifacts` in `switchboard-core/src/artifact.rs` is the port to it. Switchboard signs in to it
with its own identity and names in each request the person or the crew it acts for. Who may do what is decided there
alone: Switchboard keeps no rights and no copy, only what a message said about an artifact when it came.

**The crew acts.** All agents of a crew have the same rights to artifacts. Its name there is that of its lead, and the
person who started it looks after what it shares when it names nobody.

**Addresses in messages** (`switchboard-engine/src/passing.rs`). When a person writes to an agent, in the web app, in
Teams, through MCP or by a click on a card, the engine looks for addresses of artifacts in the text and tells Lighttable
that this person passes them to the crew. The crew may then do what the person may, and no more than the address says:
only the one with `/edit` at its end lets it change something. The agent reads a line `[switchboard:artifact]` with
title, files and who can open it, or why it did not get it. Nothing of this keeps a message from arriving: when
Lighttable does not answer within ten seconds, the agent is told so. Addresses that agents write, that stand in files,
or that came with earlier messages in a thread give nothing, nor does one in a quote, which may be of the agent. Neither
do those that stand on a card already, in its text, in the data of its buttons or as the value an input begins with: the
agent wrote them, and a click on its button must not turn them into a right. On a card only what the person entered
counts, and only when the click does. When two people click at the same moment, both may pass on what they entered,
although the agent hears of one of them: the rights are given before the click is noted, so that a pod that dies in
between does not lose it.

**Tools.** The built-in tools `artifact_…` list, create, fill, share and delete. `artifact_upload` and
`artifact_download` move files between the sandbox and Lighttable through Switchboard, a few at a time and with at most
30 MB each, so a sandbox needs no way there. An upload becomes a version when all of its files are there; when somebody
replaced the artifact since the version the agent names, or it names none, it is refused. `artifact_link` gives the agent a link for the
tool of an MCP server.

**Posting in Teams.** After a message or a card with an address was posted, the agent is told which of the people it
mentions, and whether the channel's team, cannot open the artifact. Sharing is up to the agent.

**The end of a crew.** What only the crew could open has to go with it. The deletion notes the crew in `gone_crews`, in
the same transaction; a pod tells Lighttable afterwards, again and again until it has heard it. So a crew also vanishes
there when Lighttable was away at that moment or the pod died. A crew that Lighttable hears of before it is started is
noted before that, and starting it takes the note away; if it is not there after ten minutes, it counts as gone and can
no longer start. So the two exclude each other, also on different pods.

Lighttable began with parts of this code: the sign-in of MCP clients, the Azure credentials and `switchboard-openid` are
copies there, not a shared library. A fix to one of them belongs into both.
