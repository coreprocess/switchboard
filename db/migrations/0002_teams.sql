-- What Switchboard knows about Microsoft Teams. Teams is the truth for what was said; these tables hold only what
-- Teams does not know (who owns a thread, cards, jobs, …). Pods coordinate through conditional writes to them.

-- Teams the bot has heard from: where to send posts, and how Microsoft Graph addresses the team.
create table teams_teams (
    team_id     text primary key,
    tenant_id   text not null,
    service_url text not null,
    bot_id      text not null,
    group_id    text,
    name        text,
    updated_at  timestamptz not null
);

-- A channel and the deployment that starts its conversations.
create table teams_bindings (
    team_id       text not null,
    channel_id    text not null,
    tenant_id     text not null,
    deployment_id text not null,
    team_name     text,
    channel_name  text not null,
    -- a known limitation of the channel, shown in `status`
    channel_note  text,
    created_by    text not null,
    created_at    timestamptz not null,
    updated_by    text not null,
    updated_at    timestamptz not null,
    primary key (team_id, channel_id)
);

-- Whether reading a bound channel works, as last checked.
create table teams_channel_access (
    team_id         text not null,
    channel_id      text not null,
    readable        boolean not null,
    checked_at      timestamptz not null,
    denied_since    timestamptz,
    warning_root_id text,
    primary key (team_id, channel_id),
    foreign key (team_id, channel_id) references teams_bindings on delete cascade
);

create table teams_jobs (
    job_id        text primary key,
    team_id       text not null,
    -- one job per channel
    channel_id    text not null unique,
    deployment_id text not null,
    cron          text not null,
    timezone      text not null,
    enabled       boolean not null,
    -- the run that is active; set only while no other run is
    active_run    text,
    updated_by    text not null,
    updated_at    timestamptz not null,
    foreign key (team_id, channel_id) references teams_bindings on delete cascade
);

-- Runs outlive their job: `run_key` is the scheduled time, or `manual-<time>`.
create table teams_job_runs (
    job_id        text not null,
    run_key       text not null,
    team_id       text not null,
    channel_id    text not null,
    status        text not null check (status in ('running', 'succeeded', 'failed', 'skipped', 'cancelled')),
    reason        text,
    session_id    text,
    started_at    timestamptz not null,
    ended_at      timestamptz,
    final_message text,
    -- the channel has not been told yet that the run failed; until when a pod is doing so
    untold        boolean not null default false,
    telling_until timestamptz,
    primary key (job_id, run_key)
);
create index teams_job_runs_latest on teams_job_runs (job_id, started_at desc);
create index teams_job_runs_running on teams_job_runs (started_at) where status = 'running';
create index teams_job_runs_untold on teams_job_runs (ended_at) where untold;

-- The augmentation of a thread, created when the thread matters for the first time.
create table teams_conversations (
    channel_id      text not null,
    -- the thread's opening post, which is also the conversation's ID
    root_id         text not null,
    team_id         text not null,
    origin          text not null check (origin in ('thread', 'start_new_conversation', 'convert_to_conversation',
                                                    'job_failure', 'notice', 'admin_notice')),
    owning_session  text,
    -- held while one delivery creates the owning session
    claimed_by      text,
    claimed_until   timestamptz,
    session_count   integer not null default 0,
    previous_session  text,
    previous_reason text,
    title           text,
    summary         text,
    tags            text[] not null default '{}',
    briefing        text,
    origin_session  text,
    created_at      timestamptz not null,
    last_activity   timestamptz not null,
    primary key (channel_id, root_id),
    check ((claimed_by is null) = (claimed_until is null))
);
create unique index teams_conversations_owner on teams_conversations (owning_session)
    where owning_session is not null;
create index teams_conversations_activity on teams_conversations (last_activity);

-- Sessions started for Teams, and how far their events are relayed.
create table teams_sessions (
    session_id         text primary key,
    team_id            text not null,
    channel_id         text not null,
    kind               text not null check (kind in ('conversation', 'job')),
    -- the conversation the session owns; absent for background sessions
    root_id            text,
    job_id             text,
    run_key            text,
    deployment_id      text not null,
    -- 1, 2, … among the sessions of its thread
    ordinal            integer not null,
    state              text not null check (state in ('active', 'ended', 'archived')),
    end_reason         text,
    ended_at           timestamptz,
    -- `seq` of the last event that needs no second look
    watermark          bigint not null default 0,
    -- the pod that follows the session's events, and until when
    lease_owner        text,
    lease_until        timestamptz,
    working_message_id text,
    -- the turn's end whose answer was posted last, and how many of its messages are out
    answer_seq         bigint,
    answer_parts       integer not null default 0,
    -- why Switchboard itself is stopping the session
    stopping           text,
    created_at         timestamptz not null,
    last_activity      timestamptz not null,
    check ((lease_owner is null) = (lease_until is null)),
    check ((job_id is null) = (run_key is null))
);
create index teams_sessions_thread on teams_sessions (channel_id, root_id);
create index teams_sessions_active on teams_sessions (last_activity) where state = 'active';
create index teams_sessions_run on teams_sessions (job_id, run_key) where job_id is not null;
create index teams_sessions_background on teams_sessions (created_at) where root_id is null;

create table teams_cards (
    card_id         text primary key,
    kind            text not null check (kind in ('agent', 'confirmation')),
    session_id      text not null,
    team_id         text not null,
    channel_id      text not null,
    root_id         text not null,
    -- the message that shows the card; absent until it is posted
    message_id      text,
    -- grows with every change; a change names the revision it is based on
    revision        integer not null default 1,
    state           text not null check (state in ('open', 'locked', 'closed')),
    -- agent cards: the card as the agent set it (`json` keeps the order of its fields)
    content         json,
    -- confirmations: the tool call that waits
    tool_use_id     text,
    tool_name       text,
    tool_input      text,
    -- the click that holds the lock, or decided the confirmation
    locked_by       text,
    locked_choice   text,
    -- a decision on a confirmation that has not reached the session yet
    undelivered     boolean not null default false,
    -- the last click, for histories
    last_click_verb text,
    last_click_by   text,
    last_click_aad  text,
    last_click_at   timestamptz,
    last_click_data text,
    created_at      timestamptz not null,
    check (kind <> 'agent' or content is not null),
    check (kind <> 'confirmation' or (tool_use_id is not null and tool_name is not null and tool_input is not null))
);
create index teams_cards_session on teams_cards (session_id);
create index teams_cards_thread on teams_cards (channel_id, root_id);
create index teams_cards_undelivered on teams_cards (last_click_at) where undelivered;

-- Which session posted a message, and what kind of message it is.
create table teams_posts (
    channel_id text not null,
    message_id text not null,
    root_id    text not null,
    kind       text not null check (kind in ('opening', 'answer', 'update', 'card', 'note', 'session-message')),
    session_id text,
    posted_at  timestamptz not null,
    primary key (channel_id, message_id)
);
create index teams_posts_thread on teams_posts (channel_id, root_id);

-- Calls of Switchboard's tools. Inserting the row is the right to carry the call out.
create table teams_tool_calls (
    session_id      text not null,
    event_id        text not null,
    tool            text not null,
    status          text not null check (status in ('started', 'waiting', 'done')),
    result          text,
    is_error        boolean not null default false,
    -- when the result reached the session
    answered_at     timestamptz,
    started_at      timestamptz not null,
    -- `wait` calls: the latest end, and the conversation they watch
    wait_until      timestamptz,
    wait_channel_id text,
    wait_root_id    text,
    primary key (session_id, event_id),
    check (status <> 'waiting' or wait_until is not null),
    check (status <> 'done' or result is not null)
);
create index teams_tool_calls_due on teams_tool_calls (wait_until) where status = 'waiting';
create index teams_tool_calls_watched on teams_tool_calls (wait_channel_id, wait_root_id) where status = 'waiting';
create index teams_tool_calls_started on teams_tool_calls (started_at);

-- Files stored for a conversation; deleted with it.
create table teams_files (
    file_id    text primary key,
    channel_id text not null,
    root_id    text not null,
    kind       text not null check (kind in ('history', 'image')),
    media_type text not null,
    name       text not null,
    size_bytes bigint not null,
    created_at timestamptz not null
);
create index teams_files_thread on teams_files (channel_id, root_id);

-- Things that happen once across all pods: handled activities, daily notices, periodic checks.
create table teams_seen (
    kind    text not null,
    id      text not null,
    seen_at timestamptz not null,
    primary key (kind, id)
);
create index teams_seen_age on teams_seen (seen_at);
