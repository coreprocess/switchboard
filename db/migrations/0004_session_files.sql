-- Files that change hands between a session and the person it works for. They are deleted with the session; other
-- files (attachments, resources of deployments) belong to none.
alter table files add column session_id text references sessions on delete cascade;
-- `in`: uploaded for a session's sandbox; `out`: shared by the agent
alter table files add column direction text check (direction in ('in', 'out'));
-- the sandbox that has the upload; a new sandbox gets it again
alter table files add column placed_in text;

create index files_session on files (session_id) where session_id is not null;
create index files_waiting on files (created_at) where direction = 'in' and session_id is null;
