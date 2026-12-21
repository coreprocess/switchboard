# Switchboard

Switchboard is a self-hosted agent platform. It stores agent definitions, runs agent sessions, gives every session an isolated sandbox, keeps credentials away from models and scripts, and connects agents to people through Microsoft Teams and a web app. Models, sandboxes and data stay in your own Azure subscription.

- **Agents** are configuration: prompt, model, tools, MCP servers, skills, subagents and advisor, with versions. Switchboard contains no domain logic.
- **Models** are the Claude and OpenAI deployments of your Azure AI resources. Each agent chooses one; the web app shows where each model processes data.
- **Sandboxes** are Azure Container Apps Sandboxes: one per session, with limited network access and without secrets.
- **Memory** is a set of files with history, shared between the sessions that mount it.
- **Teams channels** are bound to a deployment: every thread is a conversation with a session of its own, and jobs run on a schedule.
- **Local agents** such as Claude Code talk to Switchboard's agents for their person, over the Model Context Protocol (MCP).
- **Workspaces** keep things apart: each holds its own agents, credentials, memory and sessions, and each person has rights per workspace.

The HTTP API follows the resource shapes of Claude Managed Agents, so definitions written for that platform carry over. It is a subset; [spec/architecture.md](spec/architecture.md) says what is left out.

## Concepts

| Term | Meaning |
|---|---|
| **Agent** | Prompt, model and effort, tools, MCP servers, skills, and the agents it may use as subagents or advisor. Every change makes a new version. |
| **Environment** | What the sandbox has: packages to install, and which hosts it may reach. |
| **Vault** | Credentials: tokens for MCP servers (fixed, OAuth or Switchboard's own identity), secrets that scripts use as environment variables, and GitHub Apps. |
| **Memory store** | Text files that sessions read and write under `/mnt/memory/<name>`. |
| **Skill** | A directory with a `SKILL.md`, available to agents under `/workspace/skills/<name>`. |
| **Deployment** | What a session starts from: an agent (a fixed version or the latest), an environment, vaults, memory stores, files, a first message and a budget. It also says whether local agents may talk to it. |
| **Session** | One run of a deployment: its events, its sandbox and its cost. |
| **Workspace** | Where all of these live. Things of one workspace cannot use things of another, and names only have to be unique within one. Models and the list of people are shared. |

### Workspaces and rights

Whoever has a role signs in; what they see and do is decided per workspace. An admin (`Switchboard.Admin`) may do everything in every workspace, creates workspaces and decides who may do what in them. Everyone else (`Switchboard.User`) has the rights an admin gave them, any of:

| Right | Covers |
|---|---|
| **Run agents** | See the deployments, start sessions, and read, continue and end one's own sessions. |
| **Read everything** | Read every session of the workspace with its files, and the memory. Changes nothing. |
| **Continue everything** | Write to the sessions of others, interrupt them, answer the agent's questions and end them. Comes with *Read everything*. Sessions from Teams and from jobs count as sessions of others. |
| **Configure** | Create and change agents, environments, vaults with their credentials, skills, memory and deployments, and delete sessions. |

- A workspace does not exist for those without a right in it: it is in no list, and its things answer `404`. Which MCP servers it allows is shown to those who configure it.
- Without *Configure*, a person sees of a deployment only its name, what it is for and its model, and of a session not the agent's prompt.
- Every message records who sent it, so a session several people wrote to shows who said what.
- Some things stay with admins, whatever the rights: which MCP servers a workspace's agents and credentials may name, which deployments local agents may talk to (and every change of such a deployment), credentials of the kinds *Switchboard's own identity* and *GitHub App* (also archiving a vault that holds one), environments whose sandboxes reach the whole internet, and answers given in the place of a custom tool.
- A person can be given rights once they have signed in for the first time, in the web app or with a local agent.
- Teams is not affected: who can post in a bound channel talks to its agent, and `SWITCHBOARD_ADMINS` decides who binds channels.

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
        S[Sandbox per session]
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
3. Set `TEAMS_APP_ID`, `SWITCHBOARD_TENANTS` and `SWITCHBOARD_ADMINS`.
4. Build the app package with `node teams-app/build.mjs --bot-id <app id>` and upload it into the team (**Manage team → Apps → Upload a custom app**, then **Add** and accept the permissions). The permission `ChannelMessage.Read.Group` lets the bot receive messages without a mention and read threads. **To update the app, remove it from the team and upload it again**: an update in place can lose the consent.
5. In the channel, as an admin: `@Switchboard settings`, choose the deployments, **Save**.

[spec/teams.md](spec/teams.md) describes how channels, cards and jobs behave.

### 6. Run it

[examples/kubernetes/switchboard.yaml](examples/kubernetes/switchboard.yaml) has a service account, configuration, a deployment with two replicas, a disruption budget, a service and an ingress. Switchboard migrates its database on start. People and the Bot Framework reach it over public or private HTTPS, as your setup requires; only `/api/messages` has to be reachable for the Bot Framework.

## Configuration

| Variable | Required | Description |
|---|---|---|
| `PUBLIC_URL` | yes | Where people reach the installation; HTTPS except on `localhost` |
| `LISTEN` | no | Address and port, default `127.0.0.1:8080`; the image sets `0.0.0.0:8080` |
| `DATABASE_URL` | yes, secret | PostgreSQL connection; for a database outside the cluster add `?sslmode=verify-full`, which checks the server's certificate against the system's CA certificates (`SSL_CERT_FILE` names others) |
| `MASTER_KEY` | yes, secret | 32 random bytes in Base64 (`openssl rand -base64 32`); encrypts the vaults. **Without it the stored credentials are lost.** |
| `ENTRA_TENANT_ID`, `ENTRA_CLIENT_ID` | yes | The app registration of the web app and the API |
| `SIGN_IN` | no | `open`: nobody signs in and everyone is an admin. Refused unless `LISTEN` is a loopback address |
| `LOG_LEVEL` | no | A [tracing filter](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html), default `info` |
| `WEB_DIR` | no | Directory of the built web app; set by the image |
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
| `SWITCHBOARD_ADMINS` | no | JSON list of `{"tenant": "…", "object_id": "…", "label": "…"}`: who may change bindings and jobs from Teams |
| `DEFAULT_TIMEZONE` | no | Default `Europe/Berlin` |
| `JOB_MAX_RUNTIME_HOURS` | no | Default `24`: a longer job run counts as stuck and is stopped |
| `SESSION_ARCHIVE_AFTER_DAYS`, `CONVERSATION_RETENTION_DAYS` | no | Default `30` and `90` days without activity |
| `ATTACHMENT_MAX_MB`, `ATTACHMENT_TYPES` | no | Default `20` and `image` |
| `HISTORY_INLINE_LIMIT_KB` | no | Default `50`: a longer thread history is given to the session as a file |

## HTTP API

[spec/openapi.json](spec/openapi.json) describes it; `switchboard openapi` prints it. Lists take the workspace as `space_id`; whatever is created names its workspace in `space_id`.

| Path | Who | Purpose |
|---|---|---|
| `/v1/agents`, `/environments`, `/vaults`, `/skills` | *Configure* | Definitions |
| `/v1/memory_stores` | *Read everything* or *Configure* reads, *Configure* changes | Memory |
| `/v1/deployments` | members read, *Configure* changes | Definitions |
| `/v1/sessions`, `/v1/sessions/{id}/events` | by right, see above | Starting and continuing sessions, and their events |
| `/v1/sessions/{id}/events/stream` | who may read the session | Events and text as they appear (server-sent events) |
| `/v1/files` | *Run agents* or *Configure* in any workspace | Uploading a file for a session or a deployment; only its uploader names it there |
| `/v1/sessions/{id}/files/{file_id}/content` | who may read the session | A file the session received or shared |
| `/v1/models`, `/v1/me` | everyone with a role | The models with place of processing and price; who is signed in |
| `/v1/spaces` | everyone with a role reads their own, admins change | Workspaces with the caller's rights in each |
| `/v1/spaces/{id}/members`, `/v1/people` | admins | Who may do what in a workspace; everyone who has signed in |
| `/api/messages` | Bot Framework token | Teams |
| `/hooks/egress` | token of a sandbox | Puts credentials into requests |
| `/oauth/callback` | a running sign-in | End of an MCP server's OAuth sign-in |
| `/mcp` | users, with a token of `/oauth/mcp` | MCP server for local agents |
| `/oauth/mcp/register`, `/authorize`, `/callback`, `/token`, `/.well-known/oauth-*` | everyone; a token needs a role | Sign-in of MCP clients |
| `/transfers/{token}/{name}` | whoever has the link | Files of local agents: up (`PUT`) and down (`GET`) |
| `/healthz`, `/readyz` | everyone | Liveness; readiness (the database answers) |

## Local agents (MCP)

People connect their local agent to `https://<host>/mcp`. It reaches the deployments an admin opened for local agents (a switch of the deployment, off unless set), in the workspaces where its person may run agents. In Claude Code:

```sh
claude mcp add --transport http switchboard https://<host>/mcp
claude mcp login switchboard
```

The second command, or `/mcp` in a session, opens the browser for the sign-in. Other clients work if they register themselves (OAuth dynamic client registration) and receive the sign-in's result on the same computer (`http://localhost`, `127.0.0.1` or `[::1]`).

| Tool | Does |
|---|---|
| `list_agents` | Lists the deployments that are open to local agents, of the workspaces where the person may run agents: workspace, what each is for, its model, and where that processes data |
| `create_upload` | Returns an address to upload files to, for `curl` |
| `start_conversation`, `send_message` | Start a session or continue one, with uploaded files if need be, and wait for the reply |
| `wait_for_reply` | Goes on waiting while an agent works |
| `list_conversations` | Lists the sessions the person started, here or in the web app, with deployments that are open to local agents |
| `interrupt` | Stops the agent's current turn |

**Files** don't pass through the local agent's context. It uploads them with `curl` and names their IDs in a message; the agent finds them in its sandbox. A file the agent shares (`share_file`) comes back as a download link. Nothing else of the sandbox leaves it this way. A file has at most 30 MB.

A local agent has its person's rights in each workspace; an admin's local agent has no more than a member, so an admin who wants to use one is entered as a member of the workspace. A call waits at most 50 seconds and then returns what there is, so an agent may work for as long as it needs. A tool call that a person has to confirm cannot be decided through MCP: the local agent gets the link to the session in the web app for its person.

## Operations

- **Several pods.** Run at least two with rolling updates. PostgreSQL is the only shared state. A session is run by the pod that holds its lease; when a pod dies, another continues within about a minute. A tool call that was running then is reported to the agent as interrupted, never repeated.
- **Stopping a pod.** It hands its sessions over and lets running tool calls end. Give it time for that (`terminationGracePeriodSeconds`, five minutes in the example); a call that is cut off is reported to its agent with an unknown outcome.
- **What grows.** Switchboard keeps sessions that were not started in Teams, uploaded files and all versions of memory files until someone deletes them. Files that a local agent uploaded or an agent shared go with their session; uploads nobody used go after a day. Plan the database's storage accordingly.
- **Backup.** Back up the database, and keep `MASTER_KEY` separately. The database holds everything: definitions, sessions, memory, skills and files.
- **OAuth sign-ins.** An MCP server's authorisation server must allow the redirect URI `<PUBLIC_URL>/oauth/callback`. Whoever may configure a workspace connects credentials in the web app; Switchboard refreshes the tokens.
- **MCP servers without a sign-in.** An MCP server that takes tokens of applications (Microsoft Entra ID, client credentials) needs neither a token nor a person's sign-in: name it in `MCP_IDENTITY_SERVERS`, give Switchboard's identity the app role the server asks for, and, as an admin, add a credential of the kind *Switchboard's own identity*; **Check** signs in. A deployment's vaults decide whether its sessions can use it. A role counts from the next token on, within about an hour.
- **Files of MCP servers.** Agents fetch files from their MCP servers and send files to them with `mcp_download` and `mcp_upload`: Switchboard makes the request, so a server needs to be reachable from Switchboard only, not from the sandboxes. A link must have the scheme, host and port of the server's address in the agent; links elsewhere, such as to an object store, are not carried, and a server that builds its links from a configured address has to be given the one Switchboard calls it at. At most 30 MB per file. Every agent with the built-in tools and the tools of an MCP server has the two tools, existing agents included, unless they are turned off in the agent.
- **GitHub Apps.** Agents can work on GitHub as a GitHub App, without any stored secret. Import the app's private key into Azure Key Vault as an RSA key that may only `sign`, and let Switchboard's identity sign with it (role *Key Vault Crypto User*, or a custom role with the action `keys/sign`), or a managed identity per app that trusts the pods' service account with a federated credential. As an admin, add a credential of the kind *GitHub App* with the app's client ID, the key's address and the accounts the app is installed for; **Check** gets a token for each of them. Scripts and GitHub's MCP server then get tokens of one hour, each for the account the request is about. Put apps with different rights into different vaults: a deployment's vaults decide which one its sessions can use.
- **MCP clients** stay signed in for up to 30 days. Switchboard asks Entra for the person's role at least once an hour while a client is in use; whoever lost it is signed out. A proxy in front must allow requests of 60 seconds and pass `/mcp`, `/oauth/mcp/*` and `/.well-known/oauth-*`, and `/transfers/*` with bodies of 30 MB. After a change of `MASTER_KEY`, clients have to be added and signed in again.
- **Local agents.** After an update to version 4.1, no deployment is open to local agents: an admin opens those that should be (the deployment's page in the web app).
- **Sandboxes** sleep after 15 minutes without use and are deleted with their session or when it is archived.
- **Budgets** stop a session when its cost at list prices reaches the limit of its deployment.
- **Workspaces.** An update to version 4 puts everything that exists into a workspace named `Default`; IDs stay, and `Default` allows the MCP servers that agents and credentials name at that moment. People who are not admins see nothing until they have signed in once more and an admin has given them rights there (web app, **Workspaces**). Pods of version 3 cannot start sessions or store definitions once the tables are changed: stop them before those of version 4 start, or expect such requests to fail for the minutes of a rolling update. A workspace can be deleted once its sessions and skills are deleted and everything else in it is archived; what is archived goes with it.

## Security notes

- **Nothing secret enters a sandbox.** Scripts see a random placeholder; the egress hook replaces it in the headers of requests to the credential's hosts only. Switchboard itself calls MCP servers, so their tokens never reach a sandbox either.
- **Switchboard's identity** signs in only to the MCP servers the configuration names, so an admin cannot send its tokens elsewhere. Each token is valid for that server's app registration alone. Only admins add such a credential, so it reaches the workspaces they choose.
- **Network.** An environment's sandboxes reach the hosts it lists and nothing else, unless it is `unrestricted`. Beside that, and whatever the environment says about MCP servers, an agent can move files between its sandbox and the hosts of its own MCP servers (`mcp_download`, `mcp_upload`): Switchboard then calls any path on such a host and port from its own place in the network, without a credential, and the settings of the server's single tools do not apply to it. Don't put an MCP server on a host that serves other things to whoever reaches it, or turn the two tools off for the agent.
- **Vaults** are encrypted with AES-256-GCM; the API never returns a secret.
- **Roles and rights.** The role is checked for whole groups of routes, the right in the workspace by every route, on every request, from the database: a right that was taken away is gone at once. An open stream of events is the exception: it ends after 30 minutes at the latest. Who may configure a workspace decides what its agents do, within what admins allow: the MCP servers of the workspace, and no network without limits.
- **MCP servers of a workspace.** Switchboard calls MCP servers from its own place in the network, so an address in an agent is a request from inside. A workspace's agents and credentials may name only the addresses an admin allowed for it; a new workspace allows none.
- **Files** belong to the sessions that received or shared them and are read through those, by who may read the session. A file's ID alone opens nothing: people attach the files they uploaded themselves, and an ID the model writes down does not make a file the session's.
- **Untrusted input on all sides.** Text from people, tools, memory and web pages is data. Only Switchboard writes `[teams]` and `[switchboard:…]` header lines; whoever types one gets `[user-typed …]`.
- **Local agents** act with the role `Switchboard.User`, also for admins, with their person's rights in each workspace, and can neither confirm tool calls nor answer custom tools. What an agent answers them goes on to the local agent's model, outside Switchboard. So they reach only the deployments an admin opened for them, also for sessions that were started in the web app, and a deployment that was closed again is closed at once, with its sessions. Who configures the workspace still shapes the agent behind an open deployment; a fixed version of the agent in the deployment keeps that with the admin. Before a client gets a token, its person confirms it on a page of Switchboard; codes go only to the person's own computer. Tokens for `/mcp` are not valid for the API, and the API's not for `/mcp`.
- **Links to files** (`/transfers/…`) work without a sign-in, so that `curl` can use them. Each is good for one purpose and ends after an hour, also when its person lost a right meanwhile; its token is encrypted and authenticated with a key derived from `MASTER_KEY`. Switchboard does not log them; a proxy in front should not either.
- **Teams.** Only activities with a valid Bot Framework token from configured tenants are handled. The first click on a card counts, only from the card's own thread, and the clicker comes from the verified activity.
- **Everyone who can post in a bound channel can talk to its agent.** Choose channels accordingly.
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

`pnpm e2e` in `ts/` runs the smoke tests in a browser. They need a server in open mode and the web app running; `WEB_URL` names its address. `pnpm dev` takes the server's address from `SERVER_URL` and its own port from `WEB_PORT`.

[dev/azure/deploy.sh](dev/azure/deploy.sh) creates models and a sandbox group for development. [spec/architecture.md](spec/architecture.md) explains the parts and the decisions behind them.

## License

[MIT](LICENSE)
