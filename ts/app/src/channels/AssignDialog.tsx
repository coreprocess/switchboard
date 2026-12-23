import { Button, Field, MessageBar, MessageBarBody, SearchBox } from '@fluentui/react-components';
import { useInfiniteQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Channel } from '@this/switchboard-api/types.ts';
import { useDeferredValue, useState } from 'react';
import { api } from '../api.ts';
import { crewsQuery } from '../queries.ts';
import { useSpaces } from '../spaces/SpaceContext.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { FormDialog } from '../ui/FormDialog.tsx';
import { ChoiceField } from '../ui/fields.tsx';
import { assignable } from './assignable.ts';

/** As many crews as the server gives at once, newest first. */
const CREWS = 100;

/** Chooses the agent a channel belongs to, from any workspace. */
export function AssignDialog({ channel, onClose }: { channel: Channel; onClose: () => void }) {
    const { spaces, current } = useSpaces();
    const [spaceId, setSpaceId] = useState(current?.id ?? '');
    const [agentId, setAgentId] = useState('');
    const [search, setSearch] = useState('');
    const name = useDeferredValue(search.trim());
    const filter = { space_id: spaceId, limit: CREWS, name: name === '' ? undefined : name };
    const crews = useInfiniteQuery(crewsQuery(filter));
    const views = crews.data?.pages.flatMap(({ data }) => data) ?? [];
    const choices = assignable(views, name);
    return (
        <FormDialog
            title={`Agent of “${channel.name}”`}
            submitLabel="Assign"
            submit={async () => {
                // only what is offered now: another workspace or search may have been chosen since
                if (!choices.some(({ value }) => value === agentId)) {
                    throw new Error('Choose an agent first.');
                }
                const params = { path: { id: channel.id } };
                return answer(api.PUT('/v1/channels/{id}/agent', { params, body: { agent_id: agentId } }));
            }}
            onClose={onClose}
        >
            {spaces.length > 1 && (
                <ChoiceField
                    label="Workspace"
                    choices={spaces.map(({ id, name }) => ({ value: id, label: name }))}
                    value={spaceId}
                    onChange={(id) => {
                        setSpaceId(id);
                        setAgentId('');
                    }}
                />
            )}
            <Field label="Search">
                <SearchBox
                    placeholder="Name or ID of an agent"
                    value={search}
                    onChange={(_, data) => {
                        setSearch(data.value);
                        setAgentId('');
                    }}
                />
            </Field>
            <ChoiceField
                label="Agent"
                isRequired
                placeholder={crews.isPending ? 'Loading' : choices.length === 0 ? 'No agents' : 'Choose an agent'}
                choices={choices}
                value={agentId}
                onChange={setAgentId}
            />
            {crews.hasNextPage && (
                <Button disabled={crews.isFetchingNextPage} onClick={() => crews.fetchNextPage()}>
                    Also offer agents of older crews
                </Button>
            )}
            <ErrorMessage error={crews.error} />
            {channel.agent_id && (
                <MessageBar intent="warning" layout="multiline">
                    <MessageBarBody>
                        The agent that has the channel loses it. If the new one is of another crew, all registrations
                        for threads in it end.
                    </MessageBarBody>
                </MessageBar>
            )}
        </FormDialog>
    );
}
