-- What MCP servers that bring a configuration page of their own are configured with, per workspace
-- (spec/mcp-configuration.md). A server checks a configuration, Switchboard keeps it and sends it with every request
-- to that server.

-- A configuration that is removed and stored again must not get a revision it had before: pods keep a server's
-- tools by it.
create sequence mcp_configuration_revisions;

create table mcp_configurations (
    space_id text not null references spaces on delete cascade,
    -- the server's address as the workspace's list of allowed servers names it, without slashes at its end
    server text not null,
    -- a JSON value of the server's choosing, kept as text; nothing here reads it
    value text not null check (octet_length(value) <= 256000),
    -- one line of the server about the value, for people
    summary text not null check (char_length(summary) <= 200),
    -- what a change is based on, so that two people do not overwrite each other
    revision bigint not null default nextval('mcp_configuration_revisions'),
    -- the person who saved it: `{"id": …, "name": …}`
    saved_by jsonb not null,
    saved_at timestamptz not null default now(),
    primary key (space_id, server)
);
