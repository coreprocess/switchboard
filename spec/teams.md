# Switchboard in Microsoft Teams

How channels, threads, cards and jobs behave. [README.md](../README.md) covers setup and configuration.

| Term | Meaning |
|---|---|
| **Admin** | Someone listed in `SWITCHBOARD_ADMINS` (tenant ID and Entra object ID). Only admins change bindings and jobs. This is separate from the web app's roles and from the rights in workspaces. |
| **Binding** | The link between one Teams channel and its **conversation deployment**. A channel has at most one. |
| **Conversation** | A thread in a bound channel. Its `conversation_id` is the ID of the thread's opening post. Every thread is one, whether Switchboard has seen it or not; Switchboard augments it with an entry the first time it matters (owning session, description, briefing). |
| **Owning session** | The one session attached to a conversation. A session owns at most one conversation. |
| **Job** | A schedule on a binding with its own **job deployment**. Each run starts a session without a conversation. |
| **Card** | An Adaptive Card a session shows in its conversation. |

Teams is the source of truth for threads: Switchboard reads them through Microsoft Graph when it needs them.

## Commands

Commands are messages that @mention Switchboard and consist only of the command word. They work in bound and unbound channels and never reach an agent.

| Command | Who | Effect |
|---|---|---|
| `settings` | admin | Posts the settings card |
| `status` | everyone | Binding, conversation and job deployment (name, ID, agent version used, hint when the agent has a newer version), the job (schedule, on/off, last run with its result or the start of a running one, next run), the number of conversations with an owning session, read access (see [Read access](#read-access)) and known channel limitations |
| `pause` / `resume` | admin | Turns the job off or on |
| `run` | admin | Starts a job run now (under the one-at-a-time rule) |
| `disconnect` | admin | Removes the binding |

When someone who is not an admin tries an admin action, Switchboard answers "Only Switchboard admins can change this." and changes nothing.

**The settings card** has the conversation deployment, and for the job: its deployment, on/off, a cron expression and the time zone (default `DEFAULT_TIMEZONE`). The dropdowns offer the deployments of all workspaces that are not archived, with their ID, the agent version they use and a hint when the agent has a newer version. **Save** checks both deployments and stores the binding and job; **Disconnect** removes the binding.

Checks on Save, each with a clear message:

- each deployment exists and is not archived, and neither is its agent;
- the job deployment has a first message;
- neither agent has a tool whose name clashes with Switchboard's tools;
- the cron expression has five fields and the time zone exists.

The two deployments may use different agents. If both should share memory (for example an incident registry), both must include the same memory store; that is the admin's responsibility.

## Conversations

- **Every thread is a conversation.** A root post in a bound channel that is not a command starts a session; no @mention is needed. Switchboard creates a session from the conversation deployment and sends the post as its first message.
- **Commands never start a session**, wherever they are posted. A thread that contains only commands has no session; its first message that is not a command makes it a conversation like any other, with the thread so far as history.
- **Replies** go to the thread's owning session at once, also while it works. A message starts a turn when the session is idle; while a turn runs, it waits for the turn's end. Every final answer is posted when the session goes idle.
- **While a tool waits for a confirmation**, messages are accepted and wait behind it; the thread gets a hint that says so.
- **While the session works**, the thread shows one "⏳ Working…" message, which the final answer replaces. `send_update` posts appear at once; the "working" message moves below them.
- **Final answers** (the last `agent.message` of a turn that ends with `end_turn`) are posted into the thread, split into Teams-sized messages. An empty final text posts nothing.
- **When Teams cannot be reached,** posts wait: Switchboard tries again with pauses that grow from 15 seconds to 5 minutes, for up to 6 hours, also after a restart. Other threads are not affected. What Teams rejects for good, or still does not take after that time, is given up: it is logged as an error, and the thread gets a note that names the session. A thread deleted in Teams gets no note.
- **When the session ends** (terminated, deleted, budget reached, unrecoverable error), its cards close for good and the thread gets a notice: "The next message starts a new session." The next message starts a continuation (below). A thread deleted in Teams gets no notice, so it stays deleted. When a pod dies just before it creates a session, another pod notices within about a minute that the session does not exist and treats it as deleted: the thread gets the notice, and a job run counts as failed.
- **Messages deleted in Teams:** if someone deletes the "working…" message, the answer is posted as a new message; `update_card` on a deleted card reports that.
- **No special threads:** threads from before the binding, very old threads, threads Switchboard posted itself and threads whose entry was deleted after the retention period are all handled the same way; the history always comes from Teams.
- **When a message cannot be passed on** because of a passing error (the database does not answer), Switchboard repeats the failed step for about half a minute. If that does not help, the message gets an answer that says so and asks to send it again.
- **Edits:** an edit of a message Switchboard never received is handled like the message itself, once. That covers a message Teams did not deliver, and adding the @mention afterwards to get the agent's attention. Edits of messages Switchboard received, and of messages older than 7 days, are not passed on; later histories show the edited text.
- **Ignored:** messages from Switchboard itself and deletions (later histories show threads as they are).
- **Unbound channels, personal and group chats:** only commands are handled; an @mention gets a short note that Switchboard is not set up there.

Everyone who can post in a bound channel can talk to the agent, click its cards and run `status`. Teams channel membership is the access control; Switchboard adds no filter of its own, also not for guests. Restrict access by choosing the channel.

**Private and shared channels:** Switchboard does not restrict channel types, but Microsoft's delivery of all channel messages to apps (without @mention) is not reliably available for private and shared channels yet (see Microsoft message center item MC1197145). A channel that is not in the team's list of standard channels gets a warning on the settings card and in `status`; mention Switchboard there to be sure messages arrive.

## Sessions from deployments

Every session starts from a deployment: agent (in the version the deployment pins, or the latest), environment, vaults, memory stores, files and budget. For a session of a channel, Switchboard adds:

1. **System prompt:** the agent's own, then a `# Switchboard` heading and the [appendix](../prompt/switchboard-appendix.md) that explains channels, headers and tools. Agents' prompts can add to it but should not contradict it.
2. **Tools:** the channel tools below. A name clash refuses the session (and the binding).
3. **Title:** `<channel> · conversation · <time of the thread's opening post>` (continuations add ` · #2`, ` · #3`, …) or `<channel> · job · <run start>`, in `DEFAULT_TIMEZONE`.
4. **First message:** for a conversation the deployment's text, then Switchboard's part with its header line and the images; for a job the deployment's first message unchanged.

If creating a conversation session fails, the thread gets a short note with the reason and the next message tries again. Sessions started in the web app or over the API have no thread and no channel tools. A session from Teams belongs to the workspace of its deployment; in the web app, those who may read everything there see it, and those who may continue everything can write to it.

## Message formats

Every part of a message Switchboard writes starts with exactly one header line, and only Switchboard can produce them: a line of human text (or a name) that would start with `[teams]` or `[switchboard:` arrives as `[user-typed …]`. Header values are `key=value`; display names are quoted, quotes inside them escaped.

| Situation | Header line | Body |
|---|---|---|
| Human message | `[teams] from="<name>" aad=<entra object id> at=<ISO time>` | The text; images follow as image blocks; `[attachment not supported] name=… type=…` lines for others |
| Message from another session | `[switchboard:session-message] from_session=<id> from_kind=<conversation or job> from_conversation=<id or none> at=<ISO time>` | The message (it also shows in the thread as a note) |
| First message in a thread opened by `start_new_conversation` | `[switchboard:conversation-start] from_session=<id> posted_at=<ISO time>` | The thread read from Teams (the opening post with the briefing), then the new message with its own header |
| First session of a thread that already has content, or a later session | `[switchboard:continuation] previous_session=<id or none> reason=<reason or first_session> at=<ISO time>` | The thread read from Teams, then the new message with its own header |
| Job run | none | The job deployment's first message as written |
| Job failure, session moved to a thread | `[switchboard:job-failed] reason=<reason> at=<ISO time>` | "You are now in a conversation in the channel; your final answer will be posted there." |
| Card click | `[switchboard:card] card=<id> verb=<verb> by="<name>" aad=<entra object id> at=<ISO time>` | The click's `action.data` with the input values, as JSON |

In a conversation's first message the conversation deployment's text comes first, then Switchboard's part.

## Tools for agents

Switchboard adds these tools to every session of a channel; agent definitions stay free of them. They act in the calling session's own channel only. Calls are carried out at most once, also across pods: the call is recorded before it runs, its result is stored and sent once.

| Tool | Input | Sessions | Effect | Result |
|---|---|---|---|---|
| `send_update` | `text` | all | Posts `text` in the session's own thread now | `message_id` |
| `show_card` | `card` | all | Shows an Adaptive Card in the session's thread | `card_id` |
| `update_card` | `card_id`, `card` | all | Replaces one of the session's cards and unlocks it | `ok` |
| `describe_conversation` | `title`, `summary`, `tags` (each optional; `tags` replaces the list) | all | Sets the description of the session's **own** conversation | the description |
| `list_conversations` | `active_only`, `activity_since` (ISO time), `tags` (all must match), `cursor` (all optional) | all | The channel's threads, latest activity first, read from Teams and joined with Switchboard's entries | per thread: `conversation_id`, `url`, `title`, `summary`, `tags`, `opening_post` (≤ 500 characters), `created`, `last_activity`, `replies`, `has_active_session`, `own`; and a `cursor` for the next page |
| `read_conversation` | `conversation_id`, `cursor` (optional) | all | The thread read from Teams (as in continuations), newest first, 30 entries per page | `entries` and a `cursor` |
| `send_to_conversation` | `conversation_id`, `message` | all | Posts the message as a visible note "🔁 From <sender>: …" in the target thread and delivers it to the thread's owning session, or starts one there (a continuation). Fire and forget: nothing comes back | `conversation_id`, `url` of the note, `delivered` (`false`: the note is posted, but the thread's session could not be reached; the thread says so) |
| `start_new_conversation` | `message`, `briefing`, `title`, `summary`, `tags` (all but `message` optional) | all | Posts `message` as a new thread in the session's channel and stores the briefing (never shown in Teams) and the description. No session starts yet: the first message in the thread creates one from the conversation deployment. | `conversation_id`, `url` |
| `convert_to_conversation` | `message`, `title`, `summary`, `tags` (all but `message` optional) | job sessions | Posts `message` as a new thread and makes the calling session its owner (background → foreground). | `conversation_id`, `url` |
| `wait` | `minutes` (at most 5), `conversation_id` (optional) | all | Pauses the session (below) | `reason` (`timeout`, `conversation_message` with the message in brief, `own_message` with a hint to end the turn) |
| `notify_admins` | `message` (at most 2000 characters) | all | Posts "📣 Message for the Switchboard admins" with the message as a new thread in the session's channel and @mentions the admins of the channel's tenant (`SWITCHBOARD_ADMINS`, with their `label`). At most once per channel and day (UTC), claimed across pods by inserting the day's entry; a later call that day posts nothing | `posted`, `conversation_id`, `url` (of the day's message), `admins_notified` or `reason` |

Calls that do not fit return a clear error, for example "send_update: this session has no conversation yet; use convert_to_conversation or start_new_conversation", "update_card: card is closed" or "send_to_conversation: '…' is not a conversation of your channel". A job session gets `send_update`, `show_card` and `update_card` too, because it can become a conversation.

## Conversations across the channel

- **The channel is the boundary.** Every session may list and read every thread of its channel, including what people wrote in other threads (the audience, the channel's members, is the same), and send into any of them except its own. Threads of other channels and unknown IDs are rejected.
- **Listing** follows Teams: Graph lists a channel's threads by latest activity, including replies, and has no sorting or filtering of its own. `active_only` and `tags` filter with Switchboard's entries; `activity_since` stops once threads are older. A thread's title is its description's title, else the post's subject, else the first line of its opening post.
- **Descriptions** are the agents' own: title, summary and tags (for example incident or ticket IDs); a deployment's prompt can define conventions.
- **Session messages** are visible in the target thread as a note from the sender (its conversation's title, or "a job of this channel") and reach the thread's session with the `[switchboard:session-message]` header; a thread without an active session gets one (a continuation, whose history ends before the note). A delivered message counts as activity. Nothing comes back to the sender; there is no technical loop protection, the system prompt appendix tells agents not to bounce messages.
- **Waiting:** `wait(minutes)` returns after at most 5 minutes; with `conversation_id` it returns as soon as a new message appears in that conversation: people's posts (delivered to the bot) and Switchboard's own posts. A session only receives a message for itself (a reply in its thread, a card click, a session message) after its turn has ended, so a wait never pauses over one: it ends at once with `own_message` when such a message arrives or is queued already, and the agent ends its turn to receive it. A waiting session holds no lease: the wait is a stored tool call with its deadline and the conversation it watches; every pod's timer answers due waits, the pod that sees a message answers the waits on it, and a conditional write makes sure each wait is answered once.

## Cards

How agents use cards:

- **Show** a card with `show_card`. Buttons must be `Action.Execute` (`Action.Submit` is rejected, because only `Action.Execute` allows the in-place update); `Action.OpenUrl`, `Action.ShowCard` and `Action.ToggleVisibility` pass through. The card must be an Adaptive Card of version 1.0 to 1.5 and fit the Teams size limit. Switchboard adds `switchboard_card: <card id>` to the `data` of every `Action.Execute` and changes nothing else.
- **A click** locks the card at once (a conditional write, so a double click counts once): Teams immediately shows the card without its buttons and with "⏳ <name> chose "<button>" – waiting for the agent". The session receives one `[switchboard:card]` message with the verb, the data and input values, and the verified clicker.
- **Always call `update_card`** after a click: it replaces the card and unlocks it (with new buttons, or none, for example to show a decision). There is no timeout.
- **The `by` and `aad` values** of a card message come from the verified Teams activity and can be relied on, for example for approvals. Values inside the card's `data` are not verified.
- **Closing:** when the session ends, its cards close for good ("Closed – the session ended"). Cards belong to the session that showed them; `update_card` on another session's card is rejected.

**Tool confirmations:** when an agent's tool is set to "always ask", Switchboard posts a confirmation card with the tool and a summary of its input; the first click decides. A decision made in the web app shows on the card. A decision that did not reach the session (the pod died after the click) is sent again by the sweep; the session takes it once. When the turn ends without a decision (it was stopped in the web app, or a job ran too long), the card closes ("Closed – no decision is needed any more"). A job session that needs a confirmation is moved into a new thread first.

## Jobs

- At most one job per binding (the data model allows more later).
- Every pod runs the timer; each cron tick (in the job's time zone) is claimed by inserting its run entry, so exactly one pod starts it. Ticks missed while no pod ran are not caught up.
- One run per job is active at a time: a tick during an active run is recorded as `skipped`. A run is active until its session ends its turn idle with `end_turn`, or ends.
- A successful run stores its final message (up to 2 KB) and its session is archived at once.
- **What limits a run:** the job deployment's budget limits cost and work. `JOB_MAX_RUNTIME_HOURS` (default 24, for the whole installation) only frees a job whose run got stuck on a technical level: a run that exceeds it is interrupted and fails with the reason `stuck`, and the job's next tick can start again. `status` shows when a running run started.
- **Failure** (error, budget reached, terminated, refusal, stuck): Switchboard opens a thread with a failure note (start time, reason, session ID). A session that can still take messages becomes its owner and receives `[switchboard:job-failed]`; otherwise the next reply starts a continuation. If no session could be created at all, the note is a thread of its own in the channel. When the thread cannot be posted, the failure stays noted with the run and one pod at a time tries again, for up to 6 hours.
- The last 200 runs per job are kept; `status` shows the latest.

## Continuations: history from Teams

When a thread's session has ended, or a thread that already has content gets its first session, the next message starts a new session from the binding's current conversation deployment. Its first message carries the thread as people see it in Teams, read through Microsoft Graph (root post and replies, at most the latest 500 messages), up to the message being delivered, which follows with its own header. Switchboard annotates what only it knows:

- which session posted Switchboard's messages, and what kind they are (answer, update, card, note, session message);
- cards as Teams shows them, with card ID, state (open, locked, closed) and the last click (verb, by, when, data);
- briefings of threads opened with `start_new_conversation` (never shown in Teams);
- session starts and ends ("session … ended: budget_reached").

The history goes inline up to `HISTORY_INLINE_LIMIT_KB`; a larger one is stored as a file of the session at `/mnt/session/uploads/switchboard/conversation-history.md`, and the message carries the latest 20 entries and the path. The images of the latest 10 messages are fetched from Graph and come along as image blocks; older ones appear as `[image: …]` markers. Entries are indented, so no line of a history can look like a header. Edits and deletions show up in later histories as they are. The new session does not see the earlier sessions' internal work (tool results, intermediate steps); agents keep important state in memory.

**Graph unavailable:** throttling (429) and server errors (5xx) are retried up to three times, waiting as long as Graph's `Retry-After` says (at most 30 s) or 1, 2 and 4 s. If Graph stays unavailable, a continuation starts without history (with a line saying so, and a short note in the thread); `list_conversations` and `read_conversation` return an error.

## Read access

Teams can withdraw the team's consent to `ChannelMessage.Read.Group` while the app stays installed, for example when the app is updated in place. Posting and @mentions keep working, but messages without a mention no longer arrive and Graph refuses every read. Nothing fails loudly, so Switchboard checks:

- **Regularly:** every 15 minutes one pod (claimed per interval) reads the latest thread of each bound channel. An outage (anything other than a refusal) changes nothing.
- **On every refused read:** a tool call or history read that Graph refuses counts as a check.
- **Warning:** while reading is refused, Switchboard opens a thread in the channel that says since when, what it affects and how to fix it, and @mentions the admins of the channel's tenant from `SWITCHBOARD_ADMINS` (with their `label`). It repeats the warning at most once per channel and day (the first pod to record the day posts it).
- **Restored:** the first check that can read again posts a note in the latest warning thread, once.
- **Agents** get an error saying that reading is refused and the admins were notified, instead of a bare HTTP status; a continuation's note in the thread says why the history is missing.
- **`status`** checks on the spot, like the regular check (so a restored access gets its note at once, and a refusal its warning unless one was posted that day), and shows readable or refused since when. When the check fails, it shows the last known state and when it was checked.

## Attachments

Images (JPEG, PNG, GIF, WebP) pasted into a message are fetched with the bot's token, scaled down when they exceed the models' limits (5 MB, 8000 px), stored and passed on as `image` blocks after the text. Other attachment types are named in a line for the agent and once in the thread. The pipeline has one handler per type (`ATTACHMENT_TYPES`), so documents and other files can be added without changing the data model or message formats. Attachments are never logged; uploaded files are deleted with their conversation's augmentation.

## Lifecycle

Idle sessions never end on their own; a daily cleanup bounds their life (one pod per day). A conversation's last activity is the latest of: a human message or card click seen by Switchboard, an agent answer, update or card change, a delivered session message.

- **After `SESSION_ARCHIVE_AFTER_DAYS` (default 30) without activity** the owning session is archived (only when idle), its cards close, and nothing is posted, to keep old threads quiet. The next message starts a continuation (`reason=archived`).
- **After `CONVERSATION_RETENTION_DAYS` (default 90) without activity** all sessions the conversation ever had are deleted with their events and files, and its augmentation (entry, posted-message attribution, cards) is removed. The Teams thread stays and becomes a thread without augmentation again; a later reply is handled like any other.
- **Job sessions** that did not become conversations are archived when their run ends and deleted `CONVERSATION_RETENTION_DAYS` later; job run entries are kept independently (the last 200 per job).
- **Disconnect** cancels the active job run, archives the channel's sessions (a running one is interrupted first) and closes their cards. The augmentation stays until its retention ends.

**Not supported:** custom HTML dialogs (task modules), conversations across channels, several jobs per binding, attachments other than images, files sent by agents (what `share_file` offers is on the session's page in the web app only), passing on edits and deletions, a multi-tenant bot registration.
