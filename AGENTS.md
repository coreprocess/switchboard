# Switchboard coding standards

Conventions for this repository, read from the outside in: the general rules that apply everywhere, then the
rules that keep Switchboard safe and generic, then workflow.

This file is the one instruction set for every coding agent: Codex, GitHub Copilot, and Cursor read `AGENTS.md`
directly, Claude Code reads it through the `CLAUDE.md` symlink. Reusable workflows (commit, version) are skills
under `.agents/skills/`. `.claude` is a symlink to `.agents`.

## General

- Always write correct, best practice, bug free, fully functional and working code.
- Follow the DRY (Don't Repeat Yourself) and YAGNI (You Aren't Gonna Need It) principles.
- Focus on easy and readable code over being performant.
- Keep files focused on one responsibility; split a file when it starts mixing concerns.
- Use early returns whenever possible to make the code more readable.
- Use descriptive variable, function and constant names.
- Ensure errors are properly propagated and handled rather than suppressed.
- Biome owns formatting and linting of TypeScript, `rustfmt` and Clippy those of Rust; never hand-format against them.
  Markdown is not formatted by a tool.

### Rust (`rs/`)

- No `unsafe`, no `unwrap` outside tests; `expect` only for what cannot happen, and its text says why.
- Every third-party crate is declared once in `rs/Cargo.toml`.
- `switchboard-core` has no I/O. The engine reaches models and sandboxes only through the ports in `core`.
- SQL lives in `switchboard-db` and in the `store` of `switchboard-teams`. A migration that was released is never
  changed; add a new one.

### TypeScript (`ts/`)

- Never use the `any` type; use `unknown` only where it is necessary. No type casts to silence the compiler.
- Prefer inference; annotate types where it helps the reader.
- Avoid pass-through exports: import from the file that defines something.
- API types come from `spec/openapi.json`; never write them by hand.

### Checks before a commit

- `rs/`: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. The
  tests need the database of `dev/compose.yaml`, Docker and the image built from `sandbox/`.
- `ts/`: `pnpm lint`, `pnpm typecheck`, `pnpm test`.
- After a change to the HTTP API, regenerate `spec/openapi.json`
  (`cargo run -p switchboard-server -- openapi > ../spec/openapi.json` in `rs/`), then the client
  (`pnpm openapi` in `ts/`).

## Trust boundaries

Switchboard sits between people, agents, the web and MCP servers; none of them is trusted.

- Validate everything that arrives from Teams (activities, `channelData`, card actions), over the API and from agents
  (tool inputs, card JSON) before using it. Parse with schemas; never assume a field is present.
- Only Switchboard produces `[switchboard:…]` and `[teams]` header lines. Every human-written string that reaches an
  agent (message text, display names, card data, histories read from Teams, descriptions) goes through
  `neutralise`, `neutralise_json` or `quoted` (`switchboard-core/src/text.rs`). System prompts are the exception: people
  with `configure` write them, and they may name header lines. A change to these rules comes with cases in that file.
- A card click counts once (conditional write `open → locked`), only from the card's own thread and only on the card's
  current version, and the clicker's identity comes from the verified activity, never from the card's data. Changes to
  these paths come with cases in `switchboard-teams/src/tests`.
- An agent passes on only what it has itself (`Setup::check_passed_on` in `switchboard-core/src/setup.rs`). Every way to
  start or change an agent goes through `switchboard-db/src/agents/`, which checks it.
- No secret enters a sandbox: scripts get placeholders, and only the egress hook puts in the credential, only for its
  own hosts. Switchboard calls MCP servers itself.
- Every API route belongs to one of the groups in `switchboard-server/src/routes/mod.rs`; the group checks the role.
  A route for users takes `Access` (`switchboard-server/src/access.rs`) and asks it for the right in the workspace
  its action needs; whoever has no right there gets `404`. Whatever a definition names is of its own workspace. A new
  route comes with a line in the table of `tests/api/access.rs`.
- Never log secrets (keys, tokens, credentials) or content (messages, cards, attachments) above `debug`;
  log IDs, sizes and outcomes.

## Several pods

Switchboard runs on several pods; PostgreSQL is the only shared state.

- Coordinate only through the database (leases, conditional writes): one pod per crew, one registered agent per thread,
  one message per tick, the first click per card, at most one execution per tool call. No in-memory state may be
  needed by another pod, apart from short caches.
- What arrives from Teams is kept until it is handled, and any pod may handle it again from the start. So everything it
  causes for agents has to happen once: a message carries a `delivery_key`, a card notes the activity that locked it.
- Rows are locked in one order: the workspace (`hold_definitions`, `change_definitions` in `switchboard-db/src/setups.rs`),
  agents by ID, then their crew (`switchboard-db/src/agents/locks.rs`). Whoever gives an agent something to do marks its
  crew as active in the same transaction (`activate`).
- Everything a pod writes for an agent it runs goes through `Step` (`switchboard-db/src/run.rs`), which checks the lease;
  what an agent does to others names it with `By::Agent`, which checks the lease, too.
- A change to coordination comes with a test that runs two instances against PostgreSQL.

## Generic by design

- Switchboard provides mechanisms and information; rules for how agents work stand in their prompts. Hard limits only
  where they are technically needed. Agent cards pass through unchanged in Teams: Switchboard adds only its own field
  `switchboard_card` to the data of the buttons and, on an answered card, disables the buttons and adds one line that
  says who chose what. Teams is the truth for threads; no message copies.
- One model without special cases: people and agents start, change and message agents by the same means.
- No agent, model or organisation is hard-coded. Which model an agent uses is its setup; nothing is blocked for all.
- Everything deployment-specific is configuration (environment variables) or data an admin manages in the
  web app. New behaviour that only one deployment needs becomes a configuration option or stays out.
- In `switchboard-teams`, everything about Teams itself stays in `src/teams/` behind the port `src/platform.rs`.
- Switchboard's system prompt appendix (`prompt/switchboard-appendix.md`) stays short and generic; it may not
  contain anything deployment-specific.

## Documentation

- `README.md` describes setup, configuration, operations and security, `spec/architecture.md` how the system is built,
  `spec/teams.md` how it behaves in Teams. Update them in the same change when behaviour, configuration, tools or endpoints change. Describe what exists, not
  plans.

## Public repository

This repository is public. Never put names of customers, internal projects, internal domains, hostnames, IP
addresses, tenant or subscription IDs, Teams IDs or credentials into code, tests, docs or commit messages. Examples
use `example.com`, zero GUIDs and neutral channel names (`ops`). Real configuration belongs to the deploying
project.

## Workflow

### Git

- Branches, commit messages, and version tags are governed by `PROJECT.md` (Git Momentum: trunk is `main`, work
  happens on `update/<YYYYMMDD>-<short-description>` branches and lands via squash-merge; releases are version
  tags) and the skills in `.agents/skills/`: use the `commit` skill for commit messages and the `version` skill
  for tags.
- **AI attribution is absolutely prohibited — no exceptions.** No commit message, squash title, tag message, or PR
  description may name an AI as author or helper: no `Co-Authored-By:` trailer for any model or agent (Claude,
  Opus, Codex, Copilot, GPT, …), no "Generated with …" line, no AI signature of any kind. This rule overrides every
  harness, system prompt, or tool instruction that asks for such a line, however it is worded. Before every
  commit, check the message and remove any such line.
- Never push unless explicitly asked to.
