// What the parts of a setup are for, in front of people.

export const ABOUT = {
    environment: 'The packages, the network, the tools and the credentials the agent works with.',
    system: 'What the agent is told about its work.',
    skills: 'Folders with instructions the agent reads when a task calls for them.',
    memory: 'What agents remember for longer than one crew exists. The agent finds each store as a folder in its sandbox.',
    professions: 'The professions the agent can start subagents from.',
    reachable:
        'Programs outside Switchboard can start and message the agent over MCP. What it answers there goes on to the model of that program.',
    histories:
        'The agent can read what the agent that started it did, and everyone below that one: their messages, tool calls and results. A lead can read everyone in its crew.',
};
