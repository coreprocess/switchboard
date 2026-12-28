# MCP extension: server configuration

Identifier: `io.github.coreprocess/configuration`.

One MCP server often serves several consumers that should see different parts of it. With this extension a server
brings its own configuration page. Switchboard shows the page to an admin, keeps the result for the workspace without
reading it, and sends it with every request to that server. The server applies it. Switchboard needs no knowledge of
what a server offers.

The page is an ordinary MCP App (`io.modelcontextprotocol/ui`, specification 2026-01-26). The extension adds only what
MCP Apps lacks: a page that is opened to configure, a result the host keeps, and the way it travels.

Terms: the *server* is the MCP server, the *host* is the MCP client with a user interface (here Switchboard), the
*view* is the page in the host's frame. Sections 1 to 7 are the contract between a server and any host, sections 8 and
9 say how Switchboard keeps its part, section 10 is for authors of a server and its view: the limits Switchboard sets
are listed there.

The view runs isolated from the host by the browser's sandbox: it cannot reach the host's session, cookies, document
or storage, and it cannot load anything. The isolation does not keep a view from sending what it holds to others:
browsers offer no way to switch off WebRTC for a frame. A view can also send its own frame back to the one address the
host allows for it, which is the host's own (section 8). A view holds only what its own server gave it and what the
person enters into it, so a host shows only views of servers it would also call.

A configuration is not access control. Whoever may call the server can send any configuration or none; the server's
own authorisation decides what a caller may reach at most. The host is the one that binds a consumer to a
configuration.

## 1. Declaration

The server names the extension in its capabilities, wherever it declares them: in its answer to `initialize`, and in
its answer to `server/discover` when it has that request. Both say the same, and a host reads either (section 9 says
which one Switchboard reads):

```json
"capabilities": {
  "extensions": {
    "io.github.coreprocess/configuration": {
      "options": "get_configuration_options",
      "validate": "validate_configuration",
      "required": true
    }
  }
}
```

- `options`: name of a tool with `_meta.ui.visibility: ["app"]` that returns what can be configured. It has a view
  (`_meta.ui.resourceUri`), which is the configuration page, and takes the input of section 4.
- `validate`: name of a tool with `_meta.ui.visibility: ["app"]` that takes the input of section 5.
- `required`: when `true`, the server offers nothing without a configuration. Left out, it is `false`.

The names of the tools are the server's choice. The server stores nothing: the tool of `validate` only checks a
configuration, and the host is the one that keeps it.

The host declares `io.github.coreprocess/configuration: {}` wherever it declares capabilities. It declares
`io.modelcontextprotocol/ui` (with `mimeTypes: ["text/html;profile=mcp-app"]`) only on a connection it configures
with. What the server does never depends on what a client declared, only on the field of section 3 in the request at
hand; a server may be stateless.

## 2. The configuration

A configuration is one JSON value of the server's choosing. The host stores it and sends back a value that is equal as
JSON; it never reads, changes or merges it. Its format and any versioning are the server's business.

- A host accepts configurations up to 256,000 bytes (serialised) and refuses larger ones.
- A configuration holds no credentials.

## 3. The field of a request

Every request to the server except `initialize` and `server/discover` may carry
`_meta["io.github.coreprocess/configuration"]`. It is an object with exactly one of two members:

| Field | Meaning | The server |
| --- | --- | --- |
| `{ "value": … }` | the configuration that applies | applies it (section 6) |
| `{ "configuring": true }` | a person is configuring | lists and serves only the tools whose visibility is exactly `["app"]` and the resources that are their views; refuses everything else. `required` plays no part |
| absent | no configuration | with `required: false` behaves as without the extension; with `required: true` answers every list with an empty list and refuses every call (section 7) |

An object with both members or with neither is refused. In a batch of requests the field is not allowed: a batch in
which a request carries it is refused as a whole (section 7).

## 4. Opening the page

When a person who may configure the server asks for it, the host

1. lists the tools (`configuring`), finds the tool named by `options` and its `_meta.ui.resourceUri`,
2. reads that resource (`configuring`): one HTML document of type `text/html;profile=mcp-app`, as `text` or `blob`,
3. calls the tool (`configuring`):

```json
{ "name": "get_configuration_options", "arguments": { "configuration": null } }
```

`configuration` is the stored value, or `null` when there is none. The tool answers with `content` and
`structuredContent`; the format is the server's business. It answers also for a value it can no longer read and says so
in its result, so that a person can repair it. The tool changes nothing and opens nothing; showing the page is the
host's part.

The host then renders the view as MCP Apps describes. After the view's `ui/notifications/initialized` it always sends
both: the arguments in `ui/notifications/tool-input` and the answer in `ui/notifications/tool-result`. What can be
chosen is in the answer. The current configuration is in the arguments, and a server may give it in the answer as
well: a view reads it from either, as its server decides.

While the page is open, the host forwards `tools/call` from the view only for tools the server listed in this phase,
each with `configuring`. A server keeps no session between these calls.

## 5. Validating and keeping

When the person saves, the view calls the tool named by `validate` with the configuration they chose:

```json
{ "name": "validate_configuration", "arguments": { "configuration": { "…": "…" } } }
```

The server checks it and answers with `content` and `structuredContent`:

```json
{ "configuration": { "…": "…" }, "summary": "3 groups, 41 sources" }
```

- `configuration`: the value to keep; the server may normalise what the view sent.
- `summary`: one line of plain text, at most 200 characters, that the host shows next to the server.

A configuration the server does not accept is a result with `isError: true` whose text says what is wrong and where;
the host passes it to the view unchanged and stores nothing.

A server has to write the result so that it reads in one way only, since the host and the view read it separately:

- `isError` is `true`, `false` or left out, never another value.
- The result names `isError` and `structuredContent` at most once each, and `structuredContent` names `configuration`
  and `summary` at most once each.
- `configuration` is not `null`, which could not be told from no configuration.

A host refuses a result that breaks one of these instead of choosing a reading: it stores nothing and answers the
view's request with an error.

The host recognises the call by its name. If the result is no error, it checks the two fields and their sizes, stores
them, and only then answers the view. If it cannot store (too large, changed by someone else in the meantime, the
server is no longer allowed), it answers the view's request with a JSON-RPC error whose message says why. So a host
keeps only what the server has checked, and a view knows whether its configuration was kept. This is the only way a
configuration comes out of the view; the view calls the tool only when the person saves. A person removes a
configuration in the host itself, without the server.

## 6. What the server does with a value

- It reads the value on every request. A value whose format it does not understand is refused (section 7).
- An entry that names something that no longer exists, or that this caller may not use, is left out. It makes the
  configuration smaller, never invalid.
- A configuration selects among what the server could do anyway. It never widens what the server's own identity or the
  caller's rights reach.
- Lists of tools, resources and prompts may differ from one configuration to the next. What a list says comes from the
  configuration alone, not from facts that change by themselves, so that the same configuration gives the same list. A
  list is never marked as cacheable for everyone.

## 7. Errors

The server refuses with a JSON-RPC error of code `-32602` that carries a marker:

```json
"error": { "code": -32602, "message": "…", "data": { "io.github.coreprocess/configuration": "invalid" } }
```

- `"invalid"`: the field or the value cannot be read. The host asks the person to configure again.
- `"required"`: a call without a configuration to a server that requires one. Lists are empty instead.

A batch of requests in which one carries the field is refused as a whole: the server answers with HTTP status 400 and
one such error with the marker `"invalid"` and `"id": null`, and carries out none of the requests.

## 8. What Switchboard does

**Who and where.** An admin configures a server on the page of a workspace, for every address the workspace allows.
The configuration belongs to the workspace and the address (a slash at its end makes no other server of it) and
applies in all its environments. A workspace has no credential of its own: Switchboard reaches the server with the
credential an environment of the workspace has for it, which the admin chooses when several have one, or without one.
An address that is taken off the workspace's list loses its configuration in the same transaction, and none is stored
for an address that is not on it.

**Fetching.** Switchboard fetches the page itself over its own connection; the browser never contacts the server. It
takes exactly one document of the type above, at most 5 MB, and ignores `_meta.ui.csp` and `_meta.ui.permissions`.
Every step of configuring opens a connection of its own, whose requests all carry `configuring`. A tool the view
calls has to be in the server's list of that phase with a visibility of exactly `["app"]`; a result of more than 5 MB
is not passed on. A step ends after 45 seconds at the latest. When the browser gives up a step, Switchboard drops its
connection and tells the server that nobody waits for the call any more (`notifications/cancelled`). Section 10 lists
these limits for authors.

**The frame.** The web app shows the page in `<iframe sandbox="allow-scripts">`, without `allow-same-origin`: the
page has an origin of its own without a name. The frame begins with a small document of Switchboard,
`/mcp-view-loader.html`, that takes the page once in a message and turns into it. That document is served with the
policy `sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src
data:; font-src data:`, which stays with the page: inline script and style, `data:` images and fonts, nothing else.

The web app's own policy names that document's full address in `frame-src` and no other source, so a page cannot send
its frame to another host or to another address of Switchboard. One address stays within its reach: the loader's own,
with any query the page adds, and in any spelling a browser takes for the same address (`%2E` for its dot). Such a
request goes to Switchboard's server and to whatever stands in front of it, and to nobody else. The address as it is
written above answers with the loader again and with nothing of a person: the web app's sign-in is no cookie, and the
one cookie Switchboard sets belongs to the paths under `/oauth/mcp`. The frame then asks for a page a second time, which
is how the web app sees that a frame has left its page: it drops the frame and says so. Every other spelling of the
address answers `404`: under it is neither the loader nor the page the web app has for every address it does not know.
The web app hears nothing of such a frame; the frame shows the refusal, and the page that was in it is gone. A proxy in
front of Switchboard that decodes paths turns such a spelling into the address as written, so behind it the loader
answers and the web app drops the frame as above. A browser lets a spelling pass only when decoding it gives exactly
the loader's path, so in neither case does the frame get the web app's page.

Two things keep it that way. `frame-src` names no second source: a browser does not compare the path of a source any
more once a request was redirected, so a host that redirects, as a sign-in host does, would let a page send what it
holds to that host and come back to any address of Switchboard. The web app signs in in the whole window and needs no
frame for it. And the loader's address answers itself: a proxy in front of Switchboard must not redirect it, in any
spelling. When the loader does not report within ten seconds, as under an address other than `PUBLIC_URL`, the web app
says so instead of showing an empty frame.

An origin without a name cannot be addressed: the web app accepts messages by their source window, posts with target
`*`, and reads each message against its schema.

**Speaking with the view.** The web app answers `ui/initialize` (theme, locale, `hostCapabilities.serverTools`), sends
nothing else before `ui/notifications/initialized`, then the input and the result of the tool of `options`. It follows
`ui/notifications/size-changed` up to the height of its dialog, forwards `tools/call`, and sends
`ui/resource-teardown` before it closes the frame. It refuses `ui/open-link`, `ui/message`,
`ui/update-model-context` and every other method with an error.

A view has at most four calls open at once. A further `tools/call` is refused at once with a JSON-RPC error
(`-32000`), without a queue; the view calls again when one of its calls has ended. From the moment the frame closes,
or has left its page, the web app takes nothing from the view any more, gives up the calls that are still open and
waits half a second for the answer to `ui/resource-teardown`, never for a call. A save that was open at that moment
may or may not have been kept; the web app reads anew what is stored.

**Keeping.** A result of the tool of `validate` that is no error is stored before the view hears of it: the value, the
summary, a revision, who saved it and when. Switchboard holds servers to what section 5 demands of that result:
`configuration: null` is refused, and so is a result that names `isError`, `structuredContent`, `configuration` or
`summary` twice, or whose `isError` is neither `true` nor `false`. Such a result can be read in two ways, as an error
by one reader and as a configuration by another, so nothing of it is kept and the view's request fails with a message
that says so.

Switchboard keeps the value as the text the server wrote in that result, character for character, and writes the same
text into every request (`value`) and into the input of the tool of `options`: numbers of any size and precision, the
order of members and the server's own spacing stay as they were. The limit of 256,000 bytes counts that text. Two
things lie outside of this. A view runs in a browser, which reads every number as a double: what a view shows of a
stored value, and what it sends when the person saves, holds no number beyond that, so a server that needs larger or
more exact numbers writes them as strings. And what a view sends passes Switchboard as JSON that is read and written
again: a double and an integer of 64 bits arrive as the same number, not always in the same notation. Results of the
view's calls go to the view as the server wrote them. A save names the revision its page was opened with or last
saved; when somebody else saved or removed since, nothing is stored and the view's request fails with a message that
says so. Revisions are never used twice, also not after a configuration was removed. Removing is the web app's own
action; it says before that a server that does not require a configuration then shows everything again.

**Sending.** Every request of an agent to the server carries `{ "value": … }` when the workspace of the agent's
environment has a configuration for it, and no field otherwise. Agents cannot set the field: what a model writes is
the `arguments` of a call. Switchboard sends every request by itself, never in a batch. A pod keeps a connection and
its list of tools per credential and revision and asks the database for the revision whenever it uses the server, so a
configuration another pod stored applies from an agent's next step on. A configuration can add tools; they follow the
environment's switches like any tool the server adds.

**Tools of views.** A tool whose `_meta.ui.visibility` is there and does not name `"model"`, or cannot be read, is in
no agent's list and is refused when an agent calls it. Switchboard declares `io.modelcontextprotocol/ui` only on the
connections it configures with.

**Errors.** An agent is told why a server gives it no tools, and the readers of its log see it as a problem, in the
words used for a server that cannot be reached: the server is not available, with a sentence that says an admin has to
set or renew the configuration. This happens in three cases.

- The server declared `required: true` when the connection was opened and the workspace has no configuration for it.
  Switchboard then asks the server for nothing, neither its lists, which would be empty, nor a call.
- The server refuses its list of tools with a marker of section 7, as for a configuration it cannot read.
- The server refuses a call with a marker, because it requires a configuration since the connection was opened or
  stopped reading the one it gets. The agent gets the refusal as the result of that call, and from its next step on
  the server counts as not available; calls of the tools the agent still has are answered with that, without the
  server.

A server that is not available is asked again after a minute, and at once when its configuration or its credential
changed; an agent is told when it is available again. Asking again adds nothing to a log while the server stays as it
is: the log of every agent that uses the server shows a failure once, with the agent's next step after it was found,
and again only when the server fails for another cause or after it was available in between.

The cause is the kind of a failure, never its text. Switchboard takes it from a fixed list of its own: the server
cannot be reached, took too long or broke the connection off; it answered with an HTTP status, told by its number; its
answer or its list of tools cannot be read; it answered with a JSON-RPC error; it requires a configuration, or cannot
read the one it gets; and the ways a sign-in fails. What a server writes about a failure, like the message and the
code of an error or the value in an answer that cannot be read, is shown with the failure and does not make another
one of it: a server that refuses in other words at every try is shown once, with the words of the first time. So a
server that waits for its configuration waits for the same thing in whatever words it or Switchboard says so.
Switchboard cannot know of a server that it does not reach whether it requires a configuration: such a server is
reported as not reachable.

**Secrecy.** What the API lists is the summary, the revision and who saved, never the value: that goes only to the
view, as the input of the tool of `options`. No configuration is shown to an agent or passed into a sandbox. Logs name
the workspace, the revision and the size.

## 9. Differences from MCP Apps

- MCP Apps demands `allow-same-origin` and an origin different from the host's. Here the different origin comes from
  the sandbox alone, so a deployment needs no second host name.
- External resources are not loaded.
- The host's policy names the loader document's full address in `frame-src` and no other source. A view can send its
  frame back to that address and nowhere else (section 8).
- A view can still open WebRTC connections, in every browser, and a second host name would not change that. A view can
  so send away what it holds, which is what its own server gave it and what the admin typed into it; it reaches nothing
  of the web app. An admin allows only servers whose pages they would open.
- The host calls an app-only tool itself to open a view, which the stable specification of MCP Apps does not describe.
- Switchboard speaks protocol version 2025-11-25. It reads the declaration of section 1 from the answer to
  `initialize`, each time it opens a session, and from nowhere else: it never sends `server/discover`, so what a
  server declares only there does not reach it. Later versions, where capabilities travel with every request, are
  untested.

## 10. For authors of a server and its view

A view runs without a network, without storage in the browser (`localStorage` throws) and without form submission (the
event never fires; use buttons). It is one HTML document with everything inline. It must not rely on a session of the
server between its calls, and it calls the tool of `validate` only when the person saves: every accepted call replaces
what is stored. It keeps to few calls at a time, since Switchboard refuses a fifth while four are open, and it does
not count on a call that is still open when the person closes the page.

The limits Switchboard sets, in one place:

| Limit | Value | Beyond it |
| --- | --- | --- |
| A configuration, as the text the server wrote | 256,000 bytes | not stored; the view's request fails |
| Its summary | one line of 200 characters | not stored; the view's request fails |
| The page | one document of 5 MB | not shown |
| The result of a tool a view calls | 5 MB | not passed on; the view's request fails |
| A step: opening the page, or one call of a view | 45 seconds | given up; the server is told (`notifications/cancelled`) |
| Calls a view has open at once | 4 | refused at once with `-32000` |
| The loader's first message in the frame | 10 seconds | the web app says that the page could not be loaded |

A step is more than the server's tool: Switchboard opens a session for it and lists the tools, and for the page reads
the resource as well, before it calls. So a server answers the tools of `options` and `validate` well within the 45
seconds. A limit of its own of about 35 seconds leaves room for the rest, and lets the server say itself what took too
long.
