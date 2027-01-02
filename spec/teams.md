# Switchboard in Microsoft Teams

How channels, threads and cards behave. [README.md](../README.md) covers setup and configuration.

| Term | Meaning |
|---|---|
| **Channel** | A channel of a team that has the app. Switchboard learns of it by itself; an admin assigns it to at most one agent in the web app. |
| **Thread** | A post in a channel with its replies. Teams is the truth for what was said; Switchboard keeps no copy of messages. |
| **Registration** | An agent is registered for a thread. It is told what people write there, and only it writes there. |
| **Crew** | A lead agent with its subagents. When one of them has a channel, all of them have the tools and may read all of its threads. |
| **Card** | An Adaptive Card an agent posts in a thread. |
| **Admin** | Someone listed in `SWITCHBOARD_ADMINS`: whom warnings in channels and notices of agents (`teams_notify_admins`) mention. The variable gives no rights; who assigns channels is decided by the roles of the web app. |

Everyone who can post in a channel can talk to its agent and click its cards. The membership in Teams is the access
control, also for guests; Switchboard only ignores people of other tenants (`SWITCHBOARD_TENANTS`), messages without an
Entra ID, and bots. Restrict access by choosing the channel.

## Channels

**How they come.** When the app is added to a team, or the first activity of a team arrives, Switchboard reads the
team's list of channels. It reads it again when a channel or the team is created, renamed or restored, and every
15 minutes. A private or shared channel is not in this list; Switchboard learns of it when someone mentions the bot
there.

**How they go.** A channel that was deleted, or that the team's list does not have any more, is removed. When the app is
removed from a team, its channels stay for seven days with a note, because updating an app can look the same; if the app
comes back in that time, nothing is lost. When the team is deleted, its channels go at once. The agent of a removed
channel is told.

**Problems** show at the channel in the web app and in `status`, the most important one only:

1. The app was removed from the team.
2. The channel is not in the team's list, because it is private or shared. Teams does not reliably give apps the
   messages there that do not mention them (Microsoft message center item MC1197145).
3. Switchboard may not read the channel ([Read access](#read-access)).

**Assignment** happens only in the web app, by admins. When a channel goes to an agent of another crew, or to nobody, the
registrations for its threads end. Within a crew they stay. The agent that had it and the
agent that gets it both receive a message; the new one learns in how many threads people wait. A channel carries no other
setup: how an agent treats its channel stands in its prompt.

## Messages of people

Every message in a channel with an agent counts, posts and replies alike; mentioning Switchboard is not needed.

**Who gets it:**

1. The agent that is registered for the thread.
2. Otherwise the agent the channel is assigned to.
3. In a channel without an agent nobody. A mention of the bot gets a short answer that says so. The thread is marked as
   waiting all the same, so an agent that gets the channel later finds it.

A registration counts only while the channel is assigned to an agent of the same crew.

**How it arrives.** The agent gets the text as Markdown below one header line:

```
[teams] channel="Example › ops" channel_id="chan_…" thread="Import fails" thread_id="chan_…/1766480000000" registered="you" from="Jane Doe" person="00000000-0000-0000-0000-000000000000" message_id="1766480000000" at="2026-01-02T08:00:00.000Z" url="https://teams.microsoft.com/l/message/…"
```

| Field | Meaning |
|---|---|
| `thread` | The title agents gave the thread, else its subject or first words |
| `registered` | `you`, or `nobody`: then the agent got the message because it has the channel, or because the clicked card is its own |
| `person` | The Entra object ID, verified by Microsoft |
| `not_passed_on` | Names of attachments the agent does not get, with the reason |
| `card` | The ID of the clicked card |
| `event` | News of Switchboard about a channel instead of a person's message: `channel-assigned`, `channel-withdrawn` or `channel-removed` |
| `by` | Who assigned the channel or took it away, with such news |

Only Switchboard writes such lines. All values are quoted, and human text that looks like a header arrives as
`[user-typed …]`.

**Once, on any pod.** Teams may deliver an activity twice and to different pods; the first one handles it. Switchboard
keeps every activity from its arrival until it is handled, and empties it then. This is no copy of the messages: what
stays for eight days is the ID, which tells that the activity was there. When a pod dies or a passing error stops it (the
database does not answer), any pod goes on with it later, five attempts in all. The agent gets the message once all the
same, because it carries the activity's ID. If nothing helps, or the activity cannot even be kept, the message gets an
answer that asks to send it again. Only answers of Switchboard itself, such as the one to `status` or the note about
attachments, may appear twice or not at all after an error.

**Edits and deletions.** An edit of a message Switchboard never received is handled like the message itself, once. That
covers messages Teams did not deliver, and a mention that was added afterwards. Other edits, edits of messages older than
seven days, and deletions are not passed on; whoever reads the thread sees it as it is.

**Attachments.** Pictures in a message (JPEG, PNG, GIF, WebP) become files of the message; they are scaled down when they
exceed what models take. Files lie in the team's SharePoint, which Switchboard cannot open: they are only named, for the
agent and once in the thread. So are pictures above `ATTACHMENT_MAX_MB`. Teams tells a bot nothing of a message's files,
so Switchboard reads the message once more to learn their names; when that read fails, for example without
[read access](#read-access), the message arrives without them.

**Elsewhere.** In personal and group chats Switchboard only says that it works in channels.

## Commands

A message that mentions Switchboard and consists only of the word `status` or `help` is a command. It never reaches an
agent. The answer says who has the channel, whether that agent works, is ready or cannot go on and why, what is wrong
with the channel, and links to the web app. It checks the read access on the spot. Everyone may ask.

## Threads and registrations

- **The first one wins.** One conditional write decides, whichever pods the agents run on. Everybody else is told who is
  registered.
- **Writing registers.** An agent that replies, posts a card or tells the admins in a thread nobody is registered for is
  registered by that. What Switchboard or Teams refuses, a card or a picture for example, registers nobody. When Teams
  does not say whether it took a message, the agent is registered and told so. An agent that opens a thread is
  registered for it, unless another one was faster: then it learns that it opened the thread, but may not write there.
- **It lasts** until the agent releases the thread, the agent is deleted, or the channel goes to another crew or to
  nobody. It never ends because nothing happens.
- **Waiting.** A thread waits for an answer from a person's message or click until an agent posts something that is not
  marked as an interim message, or notes that no answer is needed. That settles what people wrote before; what comes
  while the agent writes still waits.
- **Descriptions.** Agents give threads a title, a summary and tags. Only agents see them, and only the registered agent
  changes those of a thread that has one.
- **The list of threads** comes from Teams: Switchboard keeps an index and brings it up to date when an agent lists
  threads. One look reads at most 200 threads per channel, news first, then older ones; Switchboard remembers where to go
  on, and the list says when older threads are still missing. A thread that was deleted in Teams disappears from it.

## Tools

Every agent of a crew has these tools as long as one of them has a channel. They reach the channels of the crew and
nothing else. What an agent writes in its own turn never appears in Teams; only these tools write there.

| Tool | Input | Effect |
|---|---|---|
| `teams_reply` | `thread_id`, `text`, `mentions`, `pictures`, `more_follows` | Posts in a thread. `more_follows` marks an interim message: the thread keeps waiting. |
| `teams_open_thread` | `channel_id`, `text`, `mentions`, `pictures`, `title`, `summary`, `tags` | Starts a thread and registers the agent |
| `teams_register` | `thread_id` | Registers the agent and answers with the latest messages |
| `teams_release` | `thread_id` | Ends the registration and says who is told from now on |
| `teams_list_threads` | `channel_id`, `waiting`, `registered` (`me`, `anyone`, `nobody` or an agent's ID), `tags`, `text`, `page` | Threads by latest activity, 20 per page |
| `teams_read_thread` | `thread_id`, `before`, `with_images` | 30 messages, oldest first; `before` reads the ones before a message, `with_images` puts the latest 10 pictures of the page into the sandbox |
| `teams_describe_thread` | `thread_id`, `title`, `summary`, `tags`, `no_answer_needed` | Notes for the crew |
| `teams_react` | `thread_id`, `message_id`, `reaction`, `remove` | Adds a reaction to a message or takes the bot's away. It is no answer and registers nobody; where an agent is registered, only that one reacts. |
| `teams_post_card` | `thread_id`, `card` | Posts a card and returns its ID |
| `teams_update_card` | `card_id`, `card` | Replaces a card in place and opens it for clicks again |
| `teams_notify_admins` | `channel_id`, `thread_id`, `text` | Posts a message that mentions the admins of the channel's tenant: in a new thread, which registers the agent, or with `thread_id` in that thread, where it counts like a reply |

`channel_id` can be left out when the crew has one channel, and with `thread_id`. Results say what happened, for
example that the agent is registered now, or that only a part of a long text was posted.

**Text** is Markdown, at most 100,000 characters. A long text becomes several messages. Mentions (at most 20) go to the
end of the last one.

**Pictures** come from the sandbox, at most five per message and `ATTACHMENT_MAX_MB` each, and show in the message. A
large one is scaled down, and the agent is told so. Teams does not let bots attach other files in channels.

**Artifacts.** Everything else goes into an artifact, whose address the agent writes into its message or card. An
address opens nothing by itself. So the result of posting says when somebody the message mentions cannot open the
artifact, and when it is not shared with the channel's team as a whole. For private and shared channels nobody can say
who is in them, and the result says that. When the artifacts' service does not answer, the message is posted all the
same.

An address in a message of a person works like an attachment: the agent that gets the message may use the artifact as
long as the person may. Addresses the agent only finds in a thread's history give nothing, and neither do those it wrote
on a card itself when someone clicks there.

## Cards

Agents design their cards freely. Buttons have to be `Action.Execute`, because only these change the card in place;
`Action.Submit` is refused. A card has version 1.0 to 1.5 and at most 25 kB. Switchboard adds two things to it and changes
nothing else:

- **Always:** `switchboard_card` in the data of every `Action.Execute`. It names the card, the version of its content and
  the button. The agent does not get it back.
- **While the card is answered:** `isEnabled: false` at every `Action.Execute`, and a line at the end: "✅ Jane Doe chose
  "Yes"". Adaptive Cards can disable buttons since 1.5, so a card with a lower version is shown as 1.5 then.

How clicks work:

- **The first click counts.** It locks the card with a conditional write, and everyone sees it answered. A Teams client may
  let people click all the same: such a click changes nothing and shows the card as it is.
- **It has to be made on the card as it is now.** Every update gives the content a new version. A click on an older one
  shows the current card and changes nothing.
- **It has to come from the card's own thread.** Who clicked is what Microsoft verified, never what the card's data says.
  Data in a card is not verified.
- **It reaches one agent:** the one registered for the thread, else the one whose card it is, else the one the channel is
  assigned to. The message carries the card's ID and, as its data, the button's data, the values of the fields and the
  `verb`.
- **When it cannot be delivered at once,** the card stays answered and Switchboard tries again, like with a message. When
  it gives up, the card opens again, and a message in the thread asks the clicker to try again.
- **Updating the card** opens it again, with new buttons or none. While a click is on its way to the agent, an update is
  refused. When Teams does not take the update, the card counts as it was before.

Approvals of tool calls are not cards: people decide on them in the web app.

## What people see of the work

Nothing by itself: Switchboard posts no sign that an agent works, so that Teams notifies people of what an agent has to
say and of nothing else. An agent can show that it has read a message, or works on it, with a reaction to the message;
whether and when it does stands in its prompt. Reactions have the names of
[Microsoft's reference](https://learn.microsoft.com/en-us/microsoftteams/platform/agents-in-teams/teams-reactions-reference).
Teams takes two a second from a bot.

**When the agent cannot go on** (its budget is used up, the model fails, …), Switchboard posts the reason in every
thread where people wait for it: once per reason and message.

It is told as soon as the agent is blocked while people still wait for it, also when it waits for subagents or calls;
once it rests, what blocks it later concerns nobody in the thread. Signals of the agents trigger the look at who waits;
a sweep every minute makes up for lost ones.

## Read access

Teams can withdraw the team's consent to `ChannelMessage.Read.Group` while the app stays installed, for example when the
app is updated in place. Posting and mentions keep working, but messages without a mention do not arrive any more and
every read is refused. Nothing fails loudly, so Switchboard checks:

- **Regularly:** every 15 minutes one pod reads the latest thread of every channel. An outage (anything other than a
  refusal) changes nothing.
- **On every refused read** of a tool, and on `status`.

While reading is refused, the channel shows the problem. A channel with an agent also gets a thread that says since when,
what it means and how to fix it, and mentions the admins; at most once per day (UTC). When reading works again, a note in
the latest of these threads says so. Agents are told that reading is refused and that the admins know.

Private and shared channels get no such warning: the consent of a team does not cover them.

## Several pods

Everything above holds for any number of pods; the tables decide.

| What | How it happens once |
|---|---|
| An activity | The first pod to insert its key into `teams_activities` has it for some minutes; then any pod may go on with it |
| What an agent gets because of an activity | The activity's key is the message's delivery key, which the log of events has once |
| A warning, the regular look, the cleanup | The first pod to insert its key into `teams_seen` |
| A registration | Conditional write on the thread |
| An assignment | Conditional write on the channel, with the agents locked first |
| A click | Conditional write `open → locked` on the card, which notes the activity: whoever handles that one again goes on |
| Telling people of a block | The first conditional write per thread and kind of block (`teams_threads.told_block`) |
