import type { Channel } from '@this/switchboard-api/types.ts';

/** Channels under what they belong to (a team), both in the order of their names. */
export function byGroup(channels: Channel[]): { name: string; channels: Channel[] }[] {
    const names = [...new Set(channels.map(({ group_name }) => group_name))];
    const inOrder = (one: string, other: string) => one.localeCompare(other, 'en');
    return names.sort(inOrder).map((name) => ({
        name,
        channels: channels
            .filter(({ group_name }) => group_name === name)
            .sort((one, other) => inOrder(one.name, other.name)),
    }));
}
