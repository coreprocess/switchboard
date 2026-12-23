import type { Agent, CrewView } from '@this/switchboard-api/types.ts';

/** “Reviewer (crew of Night watch), agent_…”: many agents have the name of their profession. */
function label(agent: Agent, crew: Agent[]): string {
    const lead = crew.find(({ caller_id }) => !caller_id);
    const place = lead === undefined || lead === agent ? '' : ` (crew of ${lead.name})`;
    return `${agent.name}${place}, ${agent.id}`;
}

/** The agents whose own name or ID matches; the server finds whole crews, by any of their agents. */
export function assignable(views: CrewView[], search: string) {
    const wanted = search.toLowerCase();
    return views.flatMap(({ agents }) =>
        agents
            .filter(({ id, name }) => name.toLowerCase().includes(wanted) || id === search)
            .map((agent) => ({ value: agent.id, label: label(agent, agents) }))
    );
}
