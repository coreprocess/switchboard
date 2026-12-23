-- What Switchboard knows about Microsoft Teams. Teams is the truth for what was said; these tables hold only what
-- Teams does not know (who works on a thread, cards, …) and an index of threads that lists them without reading each
-- one. Pods coordinate through conditional writes to them.

-- Teams the bot has heard from: where to send posts, and how Microsoft Graph addresses the team.
create table teams_teams (
    team_id     text primary key,
    tenant_id   text not null,
    service_url text not null,
    bot_id      text not null,
    group_id    text,
    name        text,
    -- the app was removed from the team. It may come back (updating it can mean removing it), so the team's channels
    -- stay for some days
    gone_since  timestamptz,
    updated_at  timestamptz not null default now()
);

-- The addresses of the channels.
create table teams_channels (
    channel_id       text primary key references channels on delete cascade,
    team_id          text not null references teams_teams,
    teams_channel_id text not null unique,
    -- private and shared channels are missing in the team's list
    is_listed        boolean not null,
    -- whether reading works, as last checked
    readable         boolean,
    denied_since     timestamptz,
    -- the latest thread that warned about it
    warning_root_id  text,
    -- when the threads were read the last time; only what changed since has to be read again
    indexed_at       timestamptz,
    -- older threads that are still to be read: where to go on, and back to when (absent: all of them)
    rest_cursor      text,
    rest_until       timestamptz
);
create index teams_channels_team on teams_channels (team_id);

-- The threads of the channels, with the agent that is registered for each: only it is notified, and only it writes
-- there.
create table teams_threads (
    channel_id      text not null references channels on delete cascade,
    -- the thread's opening post
    root_id         text not null,
    -- absent when the thread is free
    agent_id        text references agents on delete set null,
    -- how the thread begins, shortened
    topic           text not null default '',
    -- what agents wrote about it
    title           text,
    summary         text,
    tags            text[] not null default '{}',
    -- when a person wrote the first message that no agent has answered
    waiting_since   timestamptz,
    -- grows with everything people write or click; an answer settles only what was asked before it
    questions       bigint not null default 0,
    -- the agent that was told of it
    notified_id     text references agents on delete set null,
    notified_at     timestamptz,
    -- the kind of block the waiting people were told about
    told_block      text,
    last_activity   timestamptz not null,
    primary key (channel_id, root_id)
);
create index teams_threads_agent on teams_threads (agent_id) where agent_id is not null;
create index teams_threads_notified on teams_threads (notified_id) where notified_id is not null;
create index teams_threads_activity on teams_threads (channel_id, last_activity desc);

create table teams_cards (
    card_id       text primary key,
    channel_id    text not null references channels on delete cascade,
    root_id       text not null,
    -- who gets the clicks when nobody is registered for the thread
    agent_id      text references agents on delete set null,
    -- the message that shows the card; absent until it is posted
    message_id    text,
    -- the card as the agent set it (`json` keeps the order of its fields)
    content       json not null,
    -- names the content; the buttons carry it, so that a click tells which content it was made on
    version       text not null,
    -- grows with every change; a change names the revision it is based on
    revision      integer not null default 1,
    state         text not null default 'open' check (state in ('open', 'locked')),
    locked_by     jsonb,
    -- what the button that was clicked is called, if it has a name
    locked_choice text,
    -- the activity (`teams_activities`) that brought the click
    locked_with   text,
    created_at    timestamptz not null default now()
);
create index teams_cards_agent on teams_cards (agent_id) where agent_id is not null;

-- Which agent posted a message, and what kind of message it is.
create table teams_posts (
    channel_id text not null references channels on delete cascade,
    message_id text not null,
    root_id    text not null,
    kind       text not null check (kind in ('message', 'card', 'note', 'admin-notice')),
    agent_id   text references agents on delete set null,
    posted_at  timestamptz not null default now(),
    primary key (channel_id, message_id)
);
create index teams_posts_thread on teams_posts (channel_id, root_id);
create index teams_posts_agent on teams_posts (agent_id) where agent_id is not null;

-- Files agents posted. Bots cannot attach files to messages in channels, so people get a link.
create table teams_files (
    -- SHA-256 of the token in the link
    token_hash bytea primary key,
    channel_id text not null references channels on delete cascade,
    name       text not null,
    content    bytea not null,
    created_at timestamptz not null default now()
);
create index teams_files_channel on teams_files (channel_id);
create index teams_files_age on teams_files (created_at);

-- What Teams reported and nobody has handled yet. An activity is kept from its arrival until it is handled, so that
-- another pod goes on with it when the first one dies. This is no copy of messages: a handled activity is emptied. Its key
-- stays for some days and tells that it was there, since Teams may deliver an activity twice.
create table teams_activities (
    key        text primary key,
    -- as it arrived; absent when it is handled
    body       json,
    -- how often a pod began with it; only the latest attempt may put it back
    attempts   integer not null default 1,
    -- until then a pod has it, or it rests before the next attempt; afterwards any pod takes it
    until      timestamptz not null,
    arrived_at timestamptz not null
);
create index teams_activities_left on teams_activities (until) where body is not null;
create index teams_activities_age on teams_activities (arrived_at);

-- Things that happen once across all pods: daily notices, periodic checks.
create table teams_seen (
    kind    text not null,
    id      text not null,
    seen_at timestamptz not null default now(),
    primary key (kind, id)
);
create index teams_seen_age on teams_seen (seen_at);
