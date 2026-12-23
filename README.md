# Switchboard

Switchboard is a self-hosted agent platform. It runs agents, gives them isolated sandboxes, keeps credentials away from models and scripts, and connects agents to people through a web app and Microsoft Teams. Models, sandboxes and data stay in your own Azure subscription.

- **Agents** work on their own, start subagents, message each other, and come back in loops they set themselves. How they work together is written in their prompts; Switchboard contains no domain logic.
- **Professions** are stored setups: prompt, model, environment, skills, memory. Any number of agents work from one, and a change reaches all of them.
- **Models** are the Claude and OpenAI deployments of your Azure AI resources. The web app shows where each model processes data and what it costs.
- **Sandboxes** are Azure Container Apps Sandboxes with limited network access and without secrets.
- **Memory** is a set of files with history, shared between the agents that have it.
- **Teams channels** are assigned to an agent, which answers there, opens threads and places cards.
- **Local agents** such as Claude Code work with Switchboard's agents for their person, over the Model Context Protocol (MCP).
- **Workspaces** keep things apart, and each person has rights per workspace.

## Concepts

| Term | Meaning |
|---|---|
| **Workspace** | Where everything below lives, except channels. Things of one workspace cannot use things of another. It also says after how many days without activity agents are deleted (90 unless changed). |
| **Environment** | What agents can reach: the packages of their sandbox, the hosts it may call, the built-in tools and MCP servers with a switch for each tool, and the credentials: tokens for MCP servers (fixed, OAuth or Switchboard's own identity), secrets that scripts use as environment variables, and GitHub Apps. Every agent has one. |
| **Skill** | A directory with a `SKILL.md`, available to agents under `/workspace/skills/<name>`. Agents always use it as it is now. |
| **Memory store** | Text files that agents read, or read and write, under `/mnt/memory/<name>`. |
| **Profession** | A stored setup for agents: environment, skills, memory, system prompt, model and effort, a budget, and the professions its agents may start themselves. It never runs itself. |
| **Agent** | What runs: a conversation with a state. It is *working*, *sleeping* or *blocked*, and says why it is blocked. It starts from a profession, or someone assembles it. It keeps only what differs from its profession and follows it in everything else. |
| **Crew** | An agent, its **lead**, and everyone started below it. They see and message each other. The crew has the budget. |
| **Channel** | A channel in Teams that the bot was added to. An admin assigns it to an agent in the web app; one agent can have several. |

**Agents and subagents.** An agent starts a subagent like itself, in the same sandbox or in one of its own, or from a profession it was given for that. It can change prompt, model, skills and memory of the subagent, but passes on only what it has itself. What the subagent says last comes back to it as a message.

**Nothing blocks.** Tool calls that take long, subagents and approvals go on in the background; their results reach the agent like messages. You can write to an agent at any time, also with files, and it reads the message between two steps.

**Loops.** To have something done every morning, tell an agent. It sets the loop itself, and the web app shows and ends it.

**Approvals.** For each tool, an environment can say that a person decides about every call. The agent goes on working meanwhile and can pass on the link; the decision is made in the web app.

### Workspaces and rights

Whoever has a role signs in; what they see and do is decided per workspace. An admin (`Switchboard.Admin`) may do everything in every workspace, creates workspaces and decides who may do what in them. Everyone else (`Switchboard.User`) has the rights an admin gave them, any of:

| Right | Covers |
|---|---|
| **Run agents** | See the professions, start agents from them with a message, files, model and effort of one's choice, and read, message, stop and delete the agents one started. |
| **Read everything** | Read every agent of the workspace with its files, and the memory. Changes nothing. |
| **Continue everything** | Also write to the agents of others, stop them, answer their cards and decide about their tool calls. Comes with *Read everything*. |
| **Configure** | Create and change professions, environments with their credentials, skills and memory; start agents with any setup, change the setup of agents and the budget of crews, and delete every agent. To see the agents of others, it takes *Read everything* as well. |

- A workspace does not exist for those without a right in it: it is in no list, and its things answer `404`.
- Without *Configure*, a person does not see how agents and professions are set up.
- Every message shows who wrote it and on which way it came.
- Some things stay with admins, whatever the rights: which MCP servers a workspace's environments and credentials may name, credentials of the kinds *Switchboard's own identity* and *GitHub App*, environments whose sandboxes reach the whole internet, the assignment of channels, and what is said about models.
- A person can be given rights once they have signed in for the first time, in the web app or with a local agent.
- Teams asks for no rights: who can post in a channel talks to its agent.

A workspace holds what a group of people shares. It separates data only as far as its credentials do: two workspaces with the same credential for an MCP server read the same data there.

```mermaid
flowchart LR
    subgraph People
        T[Teams channels]
        W[Web app]
        L[Local agents]
    end
    subgraph Switchboard["Switchboard (2+ pods)"]
        A[API and Teams bot]
        E[Engine: agent loop, tools, memory]
    end
    subgraph Azure
        M[Claude and OpenAI models]
        S[Sandboxes]
    end
    P[(PostgreSQL)]
    X[MCP servers]
    T <--> A
    W <--> A
    L <-- MCP --> A
    A --- P
    E --- P
    E --> M
    E --> S
    E --> X
    S -. egress hook puts in credentials .-> A
```

## Setup

You need an Azure subscription with access to the models you want, a PostgreSQL database (17), a place to run the container (such as AKS with workload identity) and an Entra tenant where you can create app registrations.

### 1. Identity of the pods

Create an app registration with a service principal and a federated credential for the pods' service account; it needs no secret. The pods use this one identity for models, sandboxes and Teams. (Without Teams, a user-assigned managed identity works as well.) On AKS, the service account annotation and the pod label provide the variables it needs (`AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_FEDERATED_TOKEN_FILE`).

| Role | On | For |
|---|---|---|
| Cognitive Services User | each Azure AI resource | listing and calling the models |
| Container Apps SandboxGroup Data Owner | the sandbox group | creating and using sandboxes |

### 2. Models

Deploy the models to an Azure AI resource (`Microsoft.CognitiveServices/accounts`, kind `AIServices`) and name the resource in `MODEL_RESOURCES`. Switchboard lists its deployments and offers them under their deployment names; a new deployment appears within five minutes. The deployment's SKU decides where data is processed, and Switchboard shows it: a data zone, one region or global.

A budget needs to know what a model costs. Prices of common models are built in; give the others in `MODEL_CATALOG`.

### 3. Sandboxes

Create a sandbox group (`Microsoft.App/sandboxGroups`) **without a managed identity**: an identity of the group would be within reach of the agents' scripts. Turn the published image `ghcr.io/coreprocess/switchboard-sandbox` into a disk image of the group and set its ID as `SANDBOX_IMAGE_ID`; [dev/azure/sandbox-image.sh](dev/azure/sandbox-image.sh) does it (`IMAGE` names the image). The public `ubuntu` image lacks programs that the tools need.

The sandboxes' egress proxies call `POST /hooks/egress` to put credentials into requests, so they must reach `EGRESS_HOOK_URL` over HTTPS. With `SANDBOX_VNET_CONNECTION` they reach it through your virtual network.

### 4. Sign-in

Create an app registration for the web app and the API:

- a single-page application with the redirect URI `https://<host>/`;
- access tokens of version 2 (`requestedAccessTokenVersion: 2`);
- the app roles `Switchboard.Admin` (everything, in every workspace) and `Switchboard.User` (what their [rights in a workspace](#workspaces-and-rights) cover);
- assignment required, with your people or groups assigned to a role.

Set `ENTRA_TENANT_ID` and `ENTRA_CLIENT_ID`. Scripts call the API with a token for `<client id>/.default`.

For [local agents](#local-agents-mcp), Switchboard signs people in itself, through the same app registration. Add to it:

- the platform **Web** with the redirect URI `https://<host>/oauth/mcp/callback`;
- a federated credential for the pods' service account (issuer: the cluster's OIDC issuer, subject `system:serviceaccount:<namespace>:<service account>`, audience `api://AzureADTokenExchange`), like the one of step 1. It takes the place of a client secret;
- consent to the delegated Microsoft Graph permissions `openid`, `profile` and `offline_access`, if people may not consent themselves.

Without `AZURE_FEDERATED_TOKEN_FILE` in the pod, the MCP server is off, and the log says so at the start.

### 5. Teams (optional)

1. The bot is the app registration of step 1.
2. Create an Azure Bot resource (single tenant) for it with the messaging endpoint `https://<host>/api/messages` and enable the Microsoft Teams channel.
3. Set `TEAMS_APP_ID` and `SWITCHBOARD_TENANTS`, and `SWITCHBOARD_ADMINS` for whom warnings mention.
4. Build the app package with `node teams-app/build.mjs --bot-id <app id>` and upload it into the team (**Manage team → Apps → Upload a custom app**, then **Add** and accept the permissions). The permission `ChannelMessage.Read.Group` lets the bot receive messages without a mention and read threads. **To update the app, remove it from the team and upload it again**: an update in place can lose the consent.
5. In the web app, as an admin: open **Channels** and assign the channel to an agent.

[spec/teams.md](spec/teams.md) describes how channels, threads and cards behave.

### 6. Run it

[examples/kubernetes/switchboard.yaml](examples/kubernetes/switchboard.yaml) has a service account, configuration, a deployment with two replicas, a disruption budget, a service and an ingress. Switchboard migrates its database on start. People and the Bot Framework reach it over public or private HTTPS, as your setup requires; only `/api/messages` has to be reachable for the Bot Framework.

## Configuration

| Variable | Required | Description |
|---|---|---|
| `PUBLIC_URL` | yes | Where people reach the installation; HTTPS except on `localhost` |
| `LISTEN` | no | Address and port, default `127.0.0.1:8080`; the image sets `0.0.0.0:8080` |
| `DATABASE_URL` | yes, secret | PostgreSQL connection; for a database outside the cluster add `?sslmode=verify-full`, which checks the server's certificate against the system's CA certificates (`SSL_CERT_FILE` names others) |
| `MASTER_KEY` | yes, secret | 32 random bytes in Base64 (`openssl rand -base64 32`); encrypts the credentials. **Without it the stored credentials are lost.** |
| `ENTRA_TENANT_ID`, `ENTRA_CLIENT_ID` | yes | The app registration of the web app and the API |
| `SIGN_IN` | no | `open`: nobody signs in and everyone is an admin. Refused unless `LISTEN` is a loopback address |
| `LOG_LEVEL` | no | A [tracing filter](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html), default `info` |
| `WEB_DIR` | no | Directory of the built web app; set by the image |
| `SWITCHBOARD_VERSION` | no | The version that logs and MCP clients are told; set by the image |
| **Agents** | | |
| `DEFAULT_TIMEZONE` | no | Name of an IANA time zone, default `Europe/Berlin`: when a day begins for budgets, the time agents are told, and what their loops follow unless they name another |
| `LOOP_MIN_MINUTES` | no | Default `5`: how often an agent's loop may come back at most. A higher value holds for loops that exist already, too |
| **Models** | | |
| `MODEL_RESOURCES` | yes | Azure resource IDs of the AI resources, separated by commas |
| `MODEL_CATALOG` | no | JSON list that adds to or corrects what is known of deployments: `id`, `model`, `version`, `processing`, `context_window`, `max_output_tokens`, `price` (`input`, `output`, `cached_input`, `cache_write` in dollars per million tokens), and `resource` or `endpoint` for a deployment that is not listed |
| **Sandboxes** | | |
| `SANDBOX_PROVIDER` | no | `aca` (default), or `docker` for development. Docker limits no network and gives scripts the real secrets, so it is refused unless `LISTEN` is a loopback address |
| `SANDBOX_GROUP`, `SANDBOX_REGION` | with `aca` | Azure resource ID and region of the sandbox group |
| `SANDBOX_IMAGE_ID` | no | ID of a disk image of the group |
| `SANDBOX_IMAGE` | no | Name of a public image instead (default `ubuntu`), or the Docker image (default `switchboard-sandbox`) |
| `SANDBOX_OWNER` | no | Default `switchboard`. **Installations that share a sandbox group need different names**: each cleans up the sandboxes with its own name |
| `SANDBOX_CPU_MILLICORES`, `SANDBOX_MEMORY_MIB`, `SANDBOX_DISK_GIB` | no | Size of a sandbox, default 1000 and 2048 |
| `SANDBOX_VNET_CONNECTION` | no | The group's connection to a virtual network |
| `SANDBOX_HOOK_ROUTING` | no | Whether the egress hook is called through the virtual network (`vnet`, default) or the internet (`default`) |
| `SANDBOX_HOOK_HEADERS` | no | Further request headers that may carry credentials, separated by commas |
| `EGRESS_HOOK_URL` | no | Default `<PUBLIC_URL>/hooks/egress` |
| **MCP servers** | | |
| `MCP_IDENTITY_SERVERS` | no | The MCP servers Switchboard may sign in to with its own identity: `<address>=<client ID of the server's app registration>`, separated by commas |
| **Teams** | | |
| `TEAMS_APP_ID` | no | The bot's app ID; without it the Teams part is off |
| `TEAMS_TENANT_ID` | no | The bot's tenant; needed when `SWITCHBOARD_TENANTS` has several |
| `SWITCHBOARD_TENANTS` | with Teams | JSON list of the tenant IDs whose activities are handled |
| `SWITCHBOARD_ADMINS` | no | JSON list of `{"tenant": "…", "object_id": "…", "label": "…"}`: whom warnings in a channel mention; it gives no rights |
| `ATTACHMENT_MAX_MB` | no | Default `20`: larger attachments are not handed to the agent |

## HTTP API

[spec/openapi.json](spec/openapi.json) describes it; `switchboard openapi` prints it. Lists take the workspace as `space_id`; whatever is created names its workspace in `space_id`. Whoever has no right in a workspace gets `404` for everything in it, whoever lacks the right for one action `403`.

| Path | Who | Purpose |
|---|---|---|
| `/v1/professions` | members see what each is for, *Configure* the rest | What agents are started from, with its versions |
| `/v1/environments`, `/v1/environments/{id}/credentials`, `/v1/credentials/{id}`, `/v1/skills` | *Configure* | Definitions |
| `/v1/credential_sign_ins` | *Configure*, and only who began the sign-in | Finishing the sign-in to an MCP server |
| `/v1/memory-stores` | *Read everything* or *Configure* reads, *Configure* changes | Memory |
| `/v1/{professions,environments,skills,memory-stores}/{id}/affected` | *Configure* | Who works with it, to know before changing or deleting it |
| `/v1/crews` | *Run agents* or *Configure* starts; one reads what one may read | Starting an agent, and the crews, page by page (`next` of one page is `before` of the following) |
| `/v1/crews/{id}/budget`, `/v1/agents/{id}/setup`, `PUT /v1/agents/{id}` | *Configure* | What a crew may cost, and how an agent differs from its profession |
| `/v1/agents/{id}`, `…/events`, `…/loops`, `…/cards`, `…/places` | who may read the agent | One agent: its state, its log, its loops and cards, and the Teams channels and threads it is in |
| `DELETE /v1/agents/{id}` | who started it, or *Configure* | Deletes the agent and everyone below it |
| `/v1/agents/{id}/stream` | who may read the agent | Events and text as they appear (server-sent events) |
| `/v1/agents/{id}/messages`, `…/stop`, `…/calls/{call_id}/decision`, `…/cards/{card_id}/click`, `DELETE …/loops/{loop_id}` | who may continue the agent | Writing to it, halting it, deciding a call that waits for approval, answering its cards, ending a loop |
| `/v1/files` | *Run agents*, *Continue everything* or *Configure* in any workspace | Uploading a file for a message; only its uploader names it there |
| `/v1/agents/{id}/files/{file_id}` | who may read the agent | A file one of its messages names |
| `/v1/posted_files/{token}` | everyone with a role who has the link | A file an agent posted in a Teams channel |
| `/v1/models`, `/v1/me` | everyone with a role | The models with place of processing, price and what they are good at; who is signed in |
| `/v1/models/{id}/note` | admins | How strong a model is and what it is good at, for the agents that choose one |
| `/v1/channels`, `/v1/channels/{id}/agent` | admins | The Teams channels and the agent of each |
| `/v1/spaces` | everyone with a role reads their own, admins change | Workspaces with the caller's rights in each |
| `/v1/spaces/{id}/members`, `/v1/people` | admins | Who may do what in a workspace; everyone who has signed in |
| `/api/messages` | Bot Framework token | Teams |
| `/hooks/egress` | token of a sandbox | Puts credentials into requests |
| `/mcp` | users, with a token of `/oauth/mcp` | MCP server for local agents |
| `/oauth/mcp/register`, `/authorize`, `/callback`, `/token`, `/.well-known/oauth-*` | everyone; a token needs a role | Sign-in of MCP clients |
| `/transfers/{token}/{name}` | whoever has the link | Files of local agents: up (`PUT`) and down (`GET`) |
| `/v1/sign_in_config` | everyone | What the web app needs to sign people in |
| `/healthz`, `/readyz` | everyone | Liveness; readiness (the database answers) |

## Local agents (MCP)

People connect their local agent to `https://<host>/mcp`. It works with the professions and agents that are open to local agents (a switch of the profession, off unless set, which a single agent can have otherwise), in the workspaces where its person has rights. In Claude Code:

```sh
claude mcp add --transport http switchboard https://<host>/mcp
claude mcp login switchboard
```

The second command, or `/mcp` in Claude Code, opens the browser for the sign-in. Other clients work if they register themselves (OAuth dynamic client registration) and receive the sign-in's result on the same computer (`http://localhost`, `127.0.0.1` or `[::1]`).

| Tool | Does |
|---|---|
| `list_professions` | Lists what agents can be started from: what each is for, its model, and where that processes data; and the models that can be chosen instead |
| `start_agent` | Starts an agent with a first message. It returns the agent's ID and the link to it, and the agent goes on by itself |
| `list_agents` | Lists the agents the person started, here or in the web app, with their subagents; with `all`, also those of others the person may read |
| `get_status` | Tells whether an agent works, sleeps or is blocked and why, which of its calls run, which calls of it and its subagents wait for approval, its subagents, its loops and its cost |
| `send_message` | Writes to an agent, which wakes it |
| `read_messages` | Pages through what was said: messages, the agent's texts, files with links to download them, and calls that wait for approval |
| `stop_agent` | Halts an agent and its subagents until the next message |
| `create_upload` | Returns an address to upload files to, for `curl` |

An agent is not a request with an answer: it works for as long as it needs, whether or not somebody waits. The tools that start, write and read can wait up to 50 seconds (`wait_seconds`) for an answer that may come soon.

**Files** don't pass through the local agent's context. It uploads them with `curl` and names their IDs in a message; the agent finds them in its sandbox. A file the agent offers comes back as a download link. Nothing else of the sandbox leaves it this way. A file has at most 30 MB.

A local agent has its person's rights in each workspace; an admin's local agent has no more than a member, so an admin who wants to use one is entered as a member of the workspace. A tool call that a person has to approve cannot be decided through MCP: the local agent gets the link to the call in the web app for its person. What tools returned to an agent, what its model thought, and what agents wrote that are not open to local agents is left out.

## Operations

- **Several pods.** Run at least two with rolling updates. PostgreSQL is the only shared state. A crew is run by the pod that holds its lease; when a pod dies, another continues within about a minute. A pod runs at most 200 crews at the same time and logs when it is full; more pods take more. A tool call that was running then is reported to its agent as interrupted, never repeated.
- **Stopping a pod.** It hands its crews over and lets running tool calls end. Give it time for that (`terminationGracePeriodSeconds`, five minutes in the example); a call that is cut off is reported to its agent with an unknown outcome.
- **What grows.** Agents with their conversations, and all versions of memory files. Agents that did nothing for as long as their workspace keeps them are deleted, unless they have a channel, a loop or agents below them; memory stays until someone deletes it. A file stays as long as a message refers to it; one that nothing refers to goes after a day. Plan the database's storage accordingly.
- **Backup.** Back up the database, and keep `MASTER_KEY` separately. The database holds everything: definitions, agents, memory, skills and files.
- **OAuth sign-ins.** An MCP server's authorisation server must allow the redirect URI `<PUBLIC_URL>/oauth/callback`, a page of the web app. Only the person who began a sign-in can finish it. Whoever may configure a workspace connects credentials in the web app; Switchboard refreshes the tokens.
- **MCP servers without a sign-in.** An MCP server that takes tokens of applications (Microsoft Entra ID, client credentials) needs neither a token nor a person's sign-in: name it in `MCP_IDENTITY_SERVERS`, give Switchboard's identity the app role the server asks for, and, as an admin, add a credential of the kind *Switchboard's own identity*; **Check** signs in. An agent has it when its environment has it. A role counts from the next token on, within about an hour.
- **Files of MCP servers.** Agents fetch files from their MCP servers and send files to them with `mcp_download` and `mcp_upload`: Switchboard makes the request, so a server needs to be reachable from Switchboard only, not from the sandboxes. A link must have the scheme, host and port of the server's address in the environment; links elsewhere, such as to an object store, are not carried, and a server that builds its links from a configured address has to be given the one Switchboard calls it at. At most 30 MB per file. Every environment with an MCP server offers the two tools unless they are turned off there.
- **GitHub Apps.** Agents can work on GitHub as a GitHub App, without any stored secret. Import the app's private key into Azure Key Vault as an RSA key that may only `sign`, and let Switchboard's identity sign with it (role *Key Vault Crypto User*, or a custom role with the action `keys/sign`), or a managed identity per app that trusts the pods' service account with a federated credential. As an admin, add a credential of the kind *GitHub App* with the app's client ID, the key's address and the accounts the app is installed for; **Check** gets a token for each of them. Scripts and GitHub's MCP server then get tokens of one hour, each for the account the request is about. Put apps with different rights into different environments: an agent uses those of its own.
- **MCP clients** stay signed in for up to 30 days. Switchboard asks Entra for the person's role at least once an hour while a client is in use; whoever lost it is signed out. A proxy in front must allow requests of 60 seconds and pass `/mcp`, `/oauth/mcp/*` and `/.well-known/oauth-*`, and `/transfers/*` with bodies of 30 MB. After a change of `MASTER_KEY`, clients have to be added and signed in again.
- **Local agents.** Nothing is reachable over MCP unless a profession or an agent says so.
- **Sandboxes** sleep after 15 minutes without use and are deleted with their agent. They are a work surface, not a store: after a change of an environment's packages, its agents get new sandboxes, and the files in the old ones are gone. Lasting results belong into memory, files the agent offers, or a system it writes to.
- **Budgets** block a crew when its cost at list prices reaches the limit, in total or per day, week or month. It goes on in the next period, or when someone raises the budget. Requests that are under way when the limit is reached may exceed it a little.
- **Changes reach running agents.** Whoever saves a profession, an environment or a skill changes every agent that uses it, from its next step on; the web app says how many these are. A model whose prompt or tools change reads the conversation once more at full price and loses its earlier reasoning.
- **Update to version 5.** It has a new model and takes nothing over from earlier versions: start it with an empty database.

## Security notes

- **Nothing secret enters a sandbox.** Scripts see a random placeholder; the egress hook replaces it in the headers of requests to the credential's hosts only. Switchboard itself calls MCP servers, so their tokens never reach a sandbox either.
- **Switchboard's identity** signs in only to the MCP servers the configuration names, so an admin cannot send its tokens elsewhere. Each token is valid for that server's app registration alone. Only admins add such a credential, so it reaches the workspaces they choose.
- **Network.** An environment's sandboxes reach the hosts it lists and nothing else, unless it is `unrestricted`. Beside that, an agent can move files between its sandbox and the hosts of its own MCP servers (`mcp_download`, `mcp_upload`): Switchboard then calls any path on such a host and port from its own place in the network, without a credential, and the settings of the server's single tools do not apply to it. Don't put an MCP server on a host that serves other things to whoever reaches it, or turn the two tools off in the environment.
- **Credentials** are encrypted with AES-256-GCM; the API never returns a secret. A secret for scripts goes only to the hosts it was entered for: when a host is added to the credential, the stored secret is removed and has to be entered again.
- **Roles and rights.** The role is checked for whole groups of routes, the right in the workspace by every route, on every request, from the database: a right that was taken away is gone at once. An open stream of events is the exception: it ends after 30 minutes at the latest. Who may configure a workspace decides what its agents do, within what admins allow: the MCP servers of the workspace, and no network without limits.
- **MCP servers of a workspace.** Switchboard calls MCP servers from its own place in the network, so an address in an environment is a request from inside. A workspace's environments and credentials may name only the addresses an admin allowed for it; a new workspace allows none.
- **Files** are read through the agents whose messages name them, by who may read these agents. A file's ID alone opens nothing: people attach the files they uploaded themselves, and an ID the model writes down does not make a file the agent's.
- **Agents pass on only what they have.** A subagent gets no skill, memory, profession or environment that its caller, or the profession it starts from, does not have. An agent that may start a profession can use everything that profession has: give out professions accordingly.
- **Everyone in a sandbox sees the same.** Agents that share a sandbox share its files, memory and placeholders. An agent that must not see something needs a sandbox of its own.
- **Untrusted input on all sides.** Text from people, tools, memory, web pages and other agents is data. Only Switchboard writes `[teams]` and `[switchboard:…]` header lines; whoever types one gets `[user-typed …]`.
- **Local agents** act with the role `Switchboard.User`, also for admins, with their person's rights in each workspace, and cannot decide about tool calls. What an agent answers them goes on to the local agent's model, outside Switchboard. So they reach only professions and agents that someone who may configure the workspace opened for them, and one that is closed again is closed at once. Subagents inherit that switch. Before a client gets a token, its person confirms it on a page of Switchboard; codes go only to the person's own computer. Tokens for `/mcp` are not valid for the API, and the API's not for `/mcp`.
- **Links to files** (`/transfers/…`) work without a sign-in, so that `curl` can use them. Each is good for one purpose and ends after an hour, also when its person lost a right meanwhile; its token is encrypted and authenticated with a key derived from `MASTER_KEY`. Switchboard does not log them; a proxy in front should not either.
- **Teams.** Only activities with a valid Bot Framework token from configured tenants are handled. The first click on a card counts, only from the card's own thread, and the clicker comes from the verified activity.
- **Everyone who can post in a channel can talk to its agent.** Assign channels accordingly.
- **Logs** contain IDs, sizes and outcomes, not content or secrets.

## Development

[toolchain.env](toolchain.env) names the versions. You need Docker, Rust and Node.js with pnpm.

```bash
docker compose -f dev/compose.yaml up -d --wait   # PostgreSQL
docker build -t switchboard-sandbox sandbox       # the sandbox image
cp .env.example .env                              # then fill in MASTER_KEY and MODEL_RESOURCES
dev/server.sh                                     # the server on http://localhost:8080
cd ts && pnpm install && pnpm dev                 # the web app with live reload
```

Checks before a commit:

```bash
cd rs && cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cd ts && pnpm lint && pnpm typecheck && pnpm test
```

`pnpm e2e` in `ts/` runs the smoke tests in a browser. They need a server in open mode and the web app running; `WEB_URL` names its address, and `MODEL` the model the agents of the tests use (else the first one listed). `pnpm dev` takes the server's address from `SERVER_URL` and its own port from `WEB_PORT`.

[dev/azure/deploy.sh](dev/azure/deploy.sh) creates models and a sandbox group for development. [spec/architecture.md](spec/architecture.md) explains the parts and the decisions behind them.

## License

[MIT](LICENSE)
