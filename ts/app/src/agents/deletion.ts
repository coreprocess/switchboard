import type { Agent, Places } from '@this/switchboard-api/types.ts';
import { type Branch, descendantsOf } from './crewTree.ts';
import { countText } from './words.ts';

/** What is lost with an agent: whoever it started, and what all of them had. Nothing when it stands alone. */
export function lossText(branch: Branch, { channels, threads }: Places): string | undefined {
    const below = descendantsOf(branch);
    const loops = [branch.agent, ...below].reduce((sum: number, one: Agent) => sum + one.loops, 0);
    const lost = [
        below.length > 0 &&
            `${countText(below.length, 'agent')} below it (${below.map(({ name }) => name).join(', ')})`,
        loops > 0 && countText(loops, 'loop'),
        ...channels.map(({ name }) => `the channel “${name}”`),
        threads.length > 0 && `${countText(threads.length, 'registration')} for threads`,
    ].filter((part) => part !== false);
    return lost.length === 0 ? undefined : `It takes with it: ${lost.join('; ')}.`;
}
