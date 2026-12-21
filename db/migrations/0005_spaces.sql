-- Workspaces ("spaces"): every definition and every session belongs to one, and people get their rights per
-- workspace. What existed before moves into a first workspace; a new installation starts with it, too.

create table spaces (
    id text primary key,
    name text not null,
    -- the MCP servers the workspace's agents and credentials may name
    mcp_servers text[] not null default '{}',
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);
create unique index spaces_name on spaces (lower(name));

-- Everyone who signed in at least once: only they can become members.
create table people (
    -- the Entra object ID
    id text primary key,
    name text not null,
    first_seen_at timestamptz not null default now(),
    last_seen_at timestamptz not null default now()
);

create table space_members (
    space_id text not null references spaces on delete cascade,
    person_id text not null references people on delete cascade,
    -- start sessions, and work with one's own
    run boolean not null,
    -- read every session and the memory stores
    read_all boolean not null,
    -- write to sessions of others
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

insert into spaces (id, name) values ('space_' || replace(gen_random_uuid()::text, '-', ''), 'Default');

update spaces set mcp_servers = coalesce((
    select array_agg(distinct url order by url) from (
        select rtrim(server ->> 'url', '/') as url
        from agents
        join agent_versions on agent_versions.agent_id = agents.id,
        jsonb_array_elements(agent_versions.spec -> 'mcp_servers') as server
        where agents.archived_at is null
        union
        select rtrim(auth ->> 'mcp_server_url', '/') from credentials
    ) as named
    where url is not null
), '{}');

alter table agents add column space_id text references spaces;
alter table environments add column space_id text references spaces;
alter table deployments add column space_id text references spaces;
alter table vaults add column space_id text references spaces;
alter table skills add column space_id text references spaces;
alter table memory_stores add column space_id text references spaces;
alter table sessions add column space_id text references spaces;

update agents set space_id = (select id from spaces);
update environments set space_id = (select id from spaces);
update deployments set space_id = (select id from spaces);
update vaults set space_id = (select id from spaces);
update skills set space_id = (select id from spaces);
update memory_stores set space_id = (select id from spaces);
update sessions set space_id = (select id from spaces);

alter table agents alter column space_id set not null;
alter table environments alter column space_id set not null;
alter table deployments alter column space_id set not null;
alter table vaults alter column space_id set not null;
alter table skills alter column space_id set not null;
alter table memory_stores alter column space_id set not null;
alter table sessions alter column space_id set not null;

-- Names are unique within a workspace.
drop index agents_name;
drop index environments_name;
drop index deployments_name;
drop index vaults_name;
drop index skills_name;
drop index memory_stores_name;
create unique index agents_name on agents (space_id, lower(name)) where archived_at is null;
create unique index environments_name on environments (space_id, lower(name)) where archived_at is null;
create unique index deployments_name on deployments (space_id, lower(name)) where archived_at is null;
create unique index vaults_name on vaults (space_id, lower(display_name)) where archived_at is null;
create unique index skills_name on skills (space_id, lower(name));
create unique index memory_stores_name on memory_stores (space_id, lower(name)) where archived_at is null;

create index sessions_space on sessions (space_id, created_at desc, id desc);

-- Who sent a message, an interruption or a decision: `{"id": …, "name": …}`; absent for what Switchboard and
-- integrations send.
alter table events add column sent_by jsonb;

-- Who uploaded a file over the API. A file's ID alone opens nothing: people name their own uploads. Files that
-- Switchboard stored itself (from Teams, of local agents, shared by agents) have no uploader.
alter table files add column uploaded_by text;
