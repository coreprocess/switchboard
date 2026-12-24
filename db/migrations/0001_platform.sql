-- Switchboard's model: workspaces with environments, skills, memory stores and professions, and the agents that run,
-- grouped in crews. Definitions are kept as JSON documents of the types in switchboard-core; columns exist where SQL
-- needs them.

-- Workspaces: everything belongs to one, and people get their rights per workspace.
create table spaces (
    id text primary key,
    name text not null,
    -- agents that did nothing for so long are deleted
    retention_days integer not null default 90 check (retention_days > 0),
    -- the MCP servers the workspace's environments and credentials may name
    mcp_servers text[] not null default '{}',
    -- counts the changes, so that two people do not overwrite each other
    revision integer not null default 1,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);
create unique index spaces_name on spaces (lower(name));
insert into spaces (id, name) values ('space_' || replace(gen_random_uuid()::text, '-', ''), 'Default');

-- Everyone who signed in at least once: only they can become members.
create table people (
    -- the Entra object ID
    id text primary key,
    name text not null,
    last_seen_at timestamptz not null default now()
);

create table space_members (
    space_id text not null references spaces on delete cascade,
    person_id text not null references people on delete cascade,
    -- start agents from professions, and work with one's own
    run boolean not null,
    -- read every agent and the memory stores
    read_all boolean not null,
    -- write to agents of others
    continue_all boolean not null,
    -- change the definitions
    configure boolean not null,
    updated_by text not null,
    updated_at timestamptz not null default now(),
    primary key (space_id, person_id),
    check (run or read_all or configure),
    check (read_all or not continue_all)
);
create index space_members_person on space_members (person_id);

create table environments (
    id text primary key,
    space_id text not null references spaces,
    name text not null,
    spec jsonb not null,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);
create unique index environments_name on environments (space_id, lower(name));

create table credentials (
    id text primary key,
    environment_id text not null references environments on delete cascade,
    display_name text not null,
    auth jsonb not null,
    -- counts the changes of name and hosts, not of the secret
    revision integer not null default 1,
    -- AES-256-GCM under MASTER_KEY, bound to the credential's ID; null until someone enters it
    secret bytea,
    status text not null check (status in ('active', 'needs_attention')),
    status_reason text,
    expires_at timestamptz,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);
create index credentials_environment on credentials (environment_id);
-- an agent finds one credential per MCP server (a trailing slash makes no difference), and one per variable
create unique index credentials_server on credentials (environment_id, rtrim(auth ->> 'mcp_server_url', '/'))
    where auth ? 'mcp_server_url';
create unique index credentials_variable on credentials (environment_id, (auth ->> 'secret_name'))
    where auth ? 'secret_name';

-- Sign-ins that were started and wait for the browser to come back.
create table oauth_flows (
    state text primary key,
    credential_id text not null references credentials on delete cascade,
    -- who began it: nobody else can finish it
    person_id text not null,
    -- encrypted like a credential: holds the PKCE verifier and the client registration
    data bytea not null,
    expires_at timestamptz not null
);

create table skills (
    id text primary key,
    space_id text not null references spaces,
    name text not null,
    latest_version integer not null,
    created_at timestamptz not null default now()
);
create unique index skills_name on skills (space_id, lower(name));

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

create table memory_stores (
    id text primary key,
    space_id text not null references spaces,
    name text not null,
    description text,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);
create unique index memory_stores_name on memory_stores (space_id, lower(name));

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

create table professions (
    id text primary key,
    space_id text not null references spaces,
    name text not null,
    latest_version integer not null,
    created_at timestamptz not null default now()
);
create unique index professions_name on professions (space_id, lower(name));

create table profession_versions (
    profession_id text not null references professions on delete cascade,
    version integer not null,
    spec jsonb not null,
    -- `{"id": …, "name": …}`; absent when Switchboard saved it, because something the profession named was deleted
    saved_by jsonb,
    created_at timestamptz not null default now(),
    primary key (profession_id, version)
);

-- What an admin says about a deployed model.
create table model_notes (
    model_id text primary key,
    -- 1 is the strongest
    league integer check (league > 0),
    strengths text,
    updated_by text not null,
    updated_at timestamptz not null default now()
);

-- An agent and everyone started below it. The pod that holds a crew's lease runs all its agents.
create table crews (
    id text primary key,
    space_id text not null references spaces,
    -- the person who started it: `{"id": …, "name": …}`
    started_by jsonb,
    -- set when the crew does not follow the budget of its lead's profession
    budget_override jsonb,
    -- there is something to do for one of its agents. Whoever gives an agent something to do sets it; only the holder
    -- of the lease takes it back, with the crew's row locked
    active boolean not null default false,
    -- the pod that runs the crew; it stops as soon as it cannot renew
    lease_owner text,
    lease_until timestamptz,
    created_at timestamptz not null default now()
);
create index crews_active on crews (lease_until) where active;
create index crews_space on crews (space_id, created_at desc, id desc);

-- Crews that are gone, until the service that keeps artifacts knows it: what only they could open is deleted there.
create table gone_crews (
    id text primary key,
    gone_at timestamptz not null default now()
);

create table agents (
    id text primary key,
    space_id text not null references spaces,
    crew_id text not null references crews on delete cascade,
    -- null for the lead
    caller_id text references agents on delete cascade,
    name text not null,
    task text not null,
    source text not null check (source in ('profession', 'caller', 'own')),
    profession_id text references professions,
    deviations jsonb not null default '{}',
    -- grows with every change of the deviations or the name
    revision integer not null default 1,
    -- the agent whose sandbox it works in: itself, or one above it
    sandbox_of text not null,
    status text not null check (status in ('working', 'sleeping', 'blocked')),
    blocked jsonb,
    -- someone wants it halted; the pod that runs it has not done so yet
    stop_requested boolean not null default false,
    -- it was halted: loops and late results do not wake it, only messages do
    is_stopped boolean not null default false,
    -- the agents above it that wait for what it says when it is done
    answers_to text[] not null default '{}',
    -- grows with every compaction; the model sees the messages of the current epoch
    epoch integer not null default 0,
    -- size of the conversation after the latest model request
    context_tokens bigint not null default 0,
    -- the system prompt and the tools its model was given last. Like the transcript it is json, not jsonb, which would
    -- change the order of keys: models reject earlier reasoning when anything before it has changed
    prefix json,
    -- the number of the agent's latest event; every writer locks the agent's row first, so numbers appear in order
    last_seq bigint not null default 0,
    created_at timestamptz not null default now(),
    last_active_at timestamptz not null default now(),
    check ((source = 'profession') = (profession_id is not null)),
    check (source <> 'caller' or caller_id is not null),
    check ((status = 'blocked') = (blocked is not null))
);
create unique index agents_lead on agents (crew_id) where caller_id is null;
create index agents_crew on agents (crew_id);
create index agents_caller on agents (caller_id);
create index agents_profession on agents (profession_id) where profession_id is not null;
create index agents_blocked on agents (id) where status = 'blocked';
create index agents_inactive on agents (space_id, last_active_at);

-- The sandbox of an agent; agents below it may share it.
create table sandboxes (
    agent_id text primary key references agents on delete cascade,
    -- null until the provider has created it
    provider_id text,
    -- packages are in place
    ready boolean not null default false,
    -- what it was made from; when that differs from the environment, a new one is due
    fingerprint text not null,
    -- what it was last allowed to reach; when that differs from the environment, it gets a new network
    access text not null default '',
    -- SHA-256 of the token its egress hook presents
    hook_token_hash text,
    -- placeholder in the sandbox → credential ID
    placeholders jsonb not null default '{}',
    created_at timestamptz not null default now()
);
create unique index sandboxes_hook_token on sandboxes (hook_token_hash) where hook_token_hash is not null;

create table transcript (
    agent_id text not null references agents on delete cascade,
    epoch integer not null,
    position integer not null,
    message json not null,
    created_at timestamptz not null default now(),
    primary key (agent_id, epoch, position)
);

create table events (
    agent_id text not null references agents on delete cascade,
    seq bigint not null,
    id text not null unique,
    type text not null,
    body jsonb not null,
    created_at timestamptz not null default now(),
    -- messages: when the agent read it
    read_at timestamptz,
    -- messages: names what led to this one, so that it is delivered once however often it is sent
    delivery_key text,
    primary key (agent_id, seq)
);
create unique index events_delivery on events (delivery_key) where delivery_key is not null;
create index events_unread on events (agent_id, seq) where type = 'message.received' and read_at is null;

create table tool_calls (
    -- also the ID of the event that shows the call
    id text primary key,
    agent_id text not null references agents on delete cascade,
    -- the order of the calls of the agent
    position bigint generated always as identity,
    -- the model provider's own ID of the call
    provider_call_id text not null,
    kind text not null check (kind in ('built_in', 'mcp', 'integration', 'platform')),
    mcp_server text,
    -- the server's address when the model asked for the call: it goes to no other one
    mcp_server_url text,
    name text not null,
    input jsonb not null,
    status text not null check (status in ('needs_approval', 'pending', 'running', 'done')),
    -- a person allowed it
    allowed boolean not null default false,
    result jsonb,
    -- what Switchboard adds to the result
    notes text[] not null default '{}',
    is_error boolean not null default false,
    -- the model got an answer to the call, maybe only that it still runs
    answered boolean not null default false,
    -- the model got the result
    delivered boolean not null default false,
    created_at timestamptz not null default now(),
    finished_at timestamptz
);
create index tool_calls_open on tool_calls (agent_id, position) where not delivered;

-- What the model requests of a crew cost; it outlives the agents that made them.
create table model_requests (
    id bigint generated always as identity primary key,
    crew_id text not null references crews on delete cascade,
    agent_id text not null,
    model text not null,
    input_tokens bigint not null,
    cache_read_input_tokens bigint not null,
    cache_creation_input_tokens bigint not null,
    output_tokens bigint not null,
    list_cost_micros bigint not null,
    created_at timestamptz not null default now()
);
create index model_requests_crew on model_requests (crew_id, created_at);

-- Messages agents set to come back to themselves.
create table loops (
    id text primary key,
    agent_id text not null references agents on delete cascade,
    message text not null,
    rhythm jsonb not null,
    next_at timestamptz not null,
    -- the last tick that reached the agent
    last_at timestamptz,
    created_at timestamptz not null default now()
);
create index loops_agent on loops (agent_id);
create index loops_next on loops (next_at);

-- Cards in the agents' own conversations.
create table cards (
    id text primary key,
    agent_id text not null references agents on delete cascade,
    -- `json` keeps the order of its fields
    content json not null,
    -- grows with every change of the content; a click names the one it was made on
    version integer not null default 1,
    -- the person whose click counts; the card takes no other until the agent changes it
    answered_by jsonb,
    created_at timestamptz not null default now()
);
create index cards_agent on cards (agent_id);

create table files (
    id text primary key,
    name text not null,
    media_type text not null,
    content bytea not null,
    -- the person who sent it over the API. A file's ID alone opens nothing: people name their own uploads
    uploaded_by text,
    created_at timestamptz not null default now()
);
create index files_created on files (created_at);

-- The agents whose messages refer to a file. A file without any is removed after a day.
create table file_refs (
    file_id text not null references files on delete cascade,
    agent_id text not null references agents on delete cascade,
    -- the agent gets it into its sandbox; otherwise it offered the file itself
    is_for_agent boolean not null,
    -- the sandbox that has it, by the provider's ID; a new sandbox gets it again
    placed_in text,
    created_at timestamptz not null default now(),
    primary key (file_id, agent_id)
);
create index file_refs_agent on file_refs (agent_id);

-- Channels of integrations. Each integration keeps their addresses and what else it knows in tables of its own.
create table channels (
    id text primary key,
    name text not null,
    -- what the channel belongs to: for Teams, the team
    group_name text not null,
    url text,
    -- what keeps it from working fully, for people
    problem text,
    agent_id text references agents on delete set null,
    assigned_by jsonb,
    assigned_at timestamptz,
    created_at timestamptz not null default now()
);
create index channels_agent on channels (agent_id) where agent_id is not null;

-- Sign-ins of the programs (MCP clients) that people let talk to Switchboard's agents for them.
create table mcp_sign_ins (
    id text primary key,
    -- SHA-256 of the client's ID
    client_hash text not null,
    -- the Entra object ID
    person_id text not null,
    person_name text not null,
    -- encrypted, bound to the ID of the sign-in
    entra_refresh_token bytea not null,
    created_at timestamptz not null default now(),
    expires_at timestamptz not null
);
create index mcp_sign_ins_expired on mcp_sign_ins (expires_at);

-- What the programs were given. A used code or refresh token stays until it expires: one that comes back was stolen.
create table mcp_tokens (
    -- SHA-256 of the token
    hash text primary key,
    sign_in_id text not null references mcp_sign_ins on delete cascade,
    kind text not null check (kind in ('code', 'access', 'refresh')),
    -- codes only: what the client has to present with them
    redirect_uri text,
    code_challenge text,
    expires_at timestamptz not null,
    used_at timestamptz,
    check ((kind = 'code') = (redirect_uri is not null and code_challenge is not null))
);
create index mcp_tokens_sign_in on mcp_tokens (sign_in_id);
