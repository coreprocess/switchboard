-- The agent platform: definitions (agents, environments, vaults, skills, memory stores, deployments) and sessions.
-- Definitions are kept as JSON documents of the types in switchboard-core; columns exist where SQL needs them.

create table agents (
    id text primary key,
    name text not null,
    latest_version integer not null,
    created_at timestamptz not null default now(),
    archived_at timestamptz
);
create unique index agents_name on agents (lower(name)) where archived_at is null;

create table agent_versions (
    agent_id text not null references agents on delete cascade,
    version integer not null,
    spec jsonb not null,
    created_at timestamptz not null default now(),
    primary key (agent_id, version)
);

create table environments (
    id text primary key,
    name text not null,
    spec jsonb not null,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    archived_at timestamptz
);
create unique index environments_name on environments (lower(name)) where archived_at is null;

create table deployments (
    id text primary key,
    name text not null,
    agent_id text not null references agents,
    environment_id text not null references environments,
    spec jsonb not null,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    archived_at timestamptz
);
create unique index deployments_name on deployments (lower(name)) where archived_at is null;

create table vaults (
    id text primary key,
    display_name text not null,
    metadata jsonb not null default '{}',
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    archived_at timestamptz
);
create unique index vaults_name on vaults (lower(display_name)) where archived_at is null;

create table credentials (
    id text primary key,
    vault_id text not null references vaults on delete cascade,
    display_name text not null,
    auth jsonb not null,
    -- AES-256-GCM under MASTER_KEY, bound to the credential's ID; null until someone enters it
    secret bytea,
    status text not null check (status in ('active', 'needs_attention')),
    status_reason text,
    expires_at timestamptz,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);
create index credentials_vault on credentials (vault_id);
-- a session finds one credential per MCP server, and one per variable
create unique index credentials_server on credentials (vault_id, (auth ->> 'mcp_server_url')) where auth ? 'mcp_server_url';
create unique index credentials_variable on credentials (vault_id, (auth ->> 'secret_name')) where auth ? 'secret_name';

-- Sign-ins that were started and wait for the browser to come back.
create table oauth_flows (
    state text primary key,
    credential_id text not null references credentials on delete cascade,
    -- encrypted like a credential: holds the PKCE verifier and the client registration
    data bytea not null,
    expires_at timestamptz not null
);

create table skills (
    id text primary key,
    name text not null,
    latest_version integer not null,
    created_at timestamptz not null default now()
);
create unique index skills_name on skills (lower(name));

create table skill_versions (
    skill_id text not null references skills on delete cascade,
    version integer not null,
    name text not null,
    description text not null,
    created_at timestamptz not null default now(),
    primary key (skill_id, version)
);

create table skill_files (
    skill_id text not null,
    version integer not null,
    path text not null,
    content bytea not null,
    primary key (skill_id, version, path),
    foreign key (skill_id, version) references skill_versions on delete cascade
);

create table files (
    id text primary key,
    name text not null,
    media_type text not null,
    content bytea not null,
    created_at timestamptz not null default now()
);

create table memory_stores (
    id text primary key,
    name text not null,
    description text,
    metadata jsonb not null default '{}',
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    archived_at timestamptz
);
create unique index memory_stores_name on memory_stores (lower(name)) where archived_at is null;

create table memories (
    id text primary key,
    store_id text not null references memory_stores on delete cascade,
    path text not null,
    content text not null,
    content_sha256 text not null,
    updated_at timestamptz not null default now(),
    unique (store_id, path)
);

create table memory_versions (
    id text primary key,
    store_id text not null references memory_stores on delete cascade,
    memory_id text not null,
    path text not null,
    operation text not null check (operation in ('written', 'deleted')),
    actor jsonb not null,
    -- the content after the change; the last content for a deletion
    content text not null,
    created_at timestamptz not null default now()
);
create index memory_versions_path on memory_versions (store_id, path, created_at desc);

create table sessions (
    id text primary key,
    title text,
    status text not null check (status in ('running', 'idle', 'terminated')),
    stop_reason jsonb,
    agent_id text,
    agent jsonb not null,
    deployment_id text,
    environment_id text not null,
    environment jsonb not null,
    vault_ids text[] not null,
    resources jsonb not null,
    budget_micros bigint,
    metadata jsonb not null,
    input_tokens bigint not null default 0,
    cache_read_input_tokens bigint not null default 0,
    cache_creation_input_tokens bigint not null default 0,
    output_tokens bigint not null default 0,
    list_cost_micros bigint not null default 0,
    -- the number of the session's latest event; every writer locks the session's row first, so numbers appear in order
    last_seq bigint not null default 0,
    -- the pod that runs the session; it stops as soon as it cannot renew
    lease_owner text,
    lease_until timestamptz,
    sandbox_id text,
    -- files, skills and packages are in place
    sandbox_ready boolean not null default false,
    -- SHA-256 of the token the sandbox's egress hook presents
    hook_token_hash text,
    -- placeholder in the sandbox → credential ID
    placeholders jsonb not null default '{}',
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    archived_at timestamptz
);
create index sessions_running on sessions (lease_until) where status = 'running';
create index sessions_created on sessions (created_at desc, id desc);
create index sessions_deployment on sessions (deployment_id, created_at desc);
create index sessions_sandbox on sessions (updated_at) where sandbox_id is not null;
create unique index sessions_hook_token on sessions (hook_token_hash) where hook_token_hash is not null;

create table threads (
    id text primary key,
    session_id text not null references sessions on delete cascade,
    -- the call that started it; null for the session's main thread
    tool_call_id text,
    agent jsonb not null,
    status text not null check (status in ('running', 'idle', 'ended')),
    -- grows with every compaction; the model sees the messages of the current epoch
    epoch integer not null default 0,
    -- size of the conversation after the latest model request
    context_tokens bigint not null default 0,
    -- the system prompt and the tools its model was given. Like the transcript it is json, not jsonb, which would
    -- change the order of keys: models reject earlier reasoning when anything before it has changed
    prefix json,
    created_at timestamptz not null default now()
);
create unique index threads_main on threads (session_id) where tool_call_id is null;
create index threads_session on threads (session_id);

create table transcript (
    thread_id text not null references threads on delete cascade,
    epoch integer not null,
    position integer not null,
    message json not null,
    created_at timestamptz not null default now(),
    primary key (thread_id, epoch, position)
);

create table tool_calls (
    -- also the ID of the event that shows the call
    id text primary key,
    session_id text not null references sessions on delete cascade,
    thread_id text not null references threads on delete cascade,
    -- the order of the calls inside the thread
    position bigint generated always as identity,
    -- the model provider's own ID of the call
    provider_call_id text not null,
    kind text not null check (kind in ('toolset', 'mcp', 'custom', 'platform')),
    mcp_server_name text,
    name text not null,
    input jsonb not null,
    status text not null check (status in ('pending', 'needs_confirmation', 'needs_result', 'running', 'done')),
    result jsonb,
    is_error boolean not null default false,
    -- the result is part of the thread's transcript
    delivered boolean not null default false,
    created_at timestamptz not null default now(),
    finished_at timestamptz
);
create index tool_calls_open on tool_calls (session_id) where not delivered;
create index tool_calls_thread on tool_calls (thread_id) where not delivered;

create table events (
    session_id text not null references sessions on delete cascade,
    seq bigint not null,
    id text not null unique,
    thread_id text,
    type text not null,
    body jsonb not null,
    created_at timestamptz not null default now(),
    processed_at timestamptz,
    primary key (session_id, seq)
);
create index events_unprocessed on events (session_id, seq) where processed_at is null;
