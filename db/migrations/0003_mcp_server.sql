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

-- A person's own sessions, newest first.
create index sessions_created_by on sessions ((metadata ->> 'created_by_id'), created_at desc, id desc)
    where (metadata ->> 'created_by_id') is not null;
