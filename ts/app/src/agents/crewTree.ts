// A crew as people see it: the lead, and below every agent those it started.

import type { Agent, CrewView } from '@this/switchboard-api/types.ts';

export type Branch = { agent: Agent; children: Branch[] };

/** Smaller crews are shown completely. */
const FOLDED_FROM = 9;

const byAge = (one: Agent, other: Agent) => Date.parse(one.created_at) - Date.parse(other.created_at);

/** The tree of a crew; nothing when its lead was deleted a moment ago. */
export function toTree({ crew, agents }: CrewView): Branch | undefined {
    const lead = agents.find(({ id }) => id === crew.lead_id);
    if (lead === undefined) {
        return undefined;
    }
    const known = new Set(agents.map(({ id }) => id));
    const others = agents.filter((agent) => agent !== lead).sort(byAge);
    // an agent whose caller is missing stays visible
    const above = ({ caller_id }: Agent) => (caller_id && known.has(caller_id) ? caller_id : lead.id);
    const branch = (agent: Agent): Branch => ({
        agent,
        children: others.filter((other) => above(other) === agent.id).map(branch),
    });
    return branch(lead);
}

export function descendantsOf({ children }: Branch): Agent[] {
    return children.flatMap((child) => [child.agent, ...descendantsOf(child)]);
}

export function findBranch(tree: Branch, id: string): Branch | undefined {
    if (tree.agent.id === id) {
        return tree;
    }
    return tree.children.map((child) => findBranch(child, id)).find((found) => found !== undefined);
}

/** Whether something goes on that ends when the agent is stopped. */
export function canBeStopped(agent: Agent): boolean {
    const { status, waiting_approvals, running_calls, loops, is_stopped } = agent;
    return status !== 'sleeping' || waiting_approvals > 0 || running_calls > 0 || (loops > 0 && !is_stopped);
}

/** Whether someone looking for what goes on wants to see the agent. */
function isBusy(agent: Agent): boolean {
    return canBeStopped(agent) || agent.loops > 0 || agent.channels.length > 0;
}

/**
 * The tree of a large crew without its idle agents, and how many were left out. Whoever stands above a busy agent
 * stays.
 */
export function foldIdle(tree: Branch): { tree: Branch; hidden: number } {
    const total = descendantsOf(tree).length + 1;
    if (total < FOLDED_FROM) {
        return { tree, hidden: 0 };
    }
    const shorten = (branch: Branch): Branch => ({
        agent: branch.agent,
        children: branch.children.map(shorten).filter(({ agent, children }) => children.length > 0 || isBusy(agent)),
    });
    const short = shorten(tree);
    return { tree: short, hidden: total - descendantsOf(short).length - 1 };
}
