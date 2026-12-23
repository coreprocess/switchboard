import { Button, MessageBar, MessageBarBody } from '@fluentui/react-components';
import { DismissRegular } from '@fluentui/react-icons';
import { useQueries, useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Agent, Channel } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { api } from '../api.ts';
import { agentQuery, channelsQuery } from '../queries.ts';
import { AdminsOnly } from '../spaces/AdminsOnly.tsx';
import { useSpaces } from '../spaces/SpaceContext.ts';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { type Column, DataTable } from '../ui/DataTable.tsx';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { Page } from '../ui/Page.tsx';
import { Section } from '../ui/Section.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { WebLink } from '../ui/WebLink.tsx';
import { AssignDialog } from './AssignDialog.tsx';
import { byGroup } from './byGroup.ts';

/** The agents channels belong to, by their IDs; the API names them one by one. */
function useAgents(channels: Channel[]): Map<string, Agent> {
    const ids = [...new Set(channels.flatMap(({ agent_id }) => agent_id ?? []))];
    const agents = useQueries({ queries: ids.map((id) => agentQuery(id)) });
    return new Map(agents.flatMap(({ data }) => (data ? [[data.id, data]] : [])));
}

function ChannelName({ channel: { name, url, problem } }: { channel: Channel }) {
    return (
        <>
            <WebLink to={url}>{name}</WebLink>
            {problem && (
                <MessageBar intent="warning" layout="multiline">
                    <MessageBarBody>{problem}</MessageBarBody>
                </MessageBar>
            )}
        </>
    );
}

function AgentOf({ channel: { agent_id }, agent }: { channel: Channel; agent: Agent | undefined }) {
    const { small, quiet } = useLayoutStyles();
    const { spaces } = useSpaces();
    if (!agent_id) {
        return <span className={quiet}>None</span>;
    }
    const space = spaces.find(({ id }) => id === agent?.space_id);
    return (
        <>
            <TextLink to={`/agents/${agent_id}`}>{agent?.name ?? agent_id}</TextLink>
            {space && <div className={small}>Workspace {space.name}</div>}
        </>
    );
}

function TakeAway({ channel }: { channel: Channel }) {
    return (
        <ConfirmButton
            label="Take away"
            size="small"
            icon={<DismissRegular />}
            question={`Take the channel “${channel.name}” from its agent?`}
            consequence="Nobody gets new threads of this channel any more, and all registrations of the crew for threads in it end."
            action={() => {
                const params = { path: { id: channel.id } };
                return answer(api.PUT('/v1/channels/{id}/agent', { params, body: { agent_id: null } }));
            }}
        />
    );
}

function Channels({ channels }: { channels: Channel[] }) {
    const { rowCentered } = useLayoutStyles();
    const agents = useAgents(channels);
    const [assigned, setAssigned] = useState<Channel>();
    const columns: Column<Channel>[] = [
        { label: 'Channel', render: (channel) => <ChannelName channel={channel} /> },
        {
            label: 'Agent',
            render: (channel) => <AgentOf channel={channel} agent={agents.get(channel.agent_id ?? '')} />,
        },
        {
            label: 'Actions',
            hasControls: true,
            render: (channel) => (
                <div className={rowCentered}>
                    <Button size="small" onClick={() => setAssigned(channel)}>
                        {channel.agent_id ? 'Give to another agent' : 'Choose an agent'}
                    </Button>
                    {channel.agent_id && <TakeAway channel={channel} />}
                </div>
            ),
        },
    ];
    if (channels.length === 0) {
        return <EmptyNote>Switchboard was not added to any channel yet.</EmptyNote>;
    }
    return (
        <>
            {byGroup(channels).map(({ name, channels: ofGroup }) => (
                <Section key={name} title={name}>
                    <DataTable label={`Channels of ${name}`} rows={ofGroup} columns={columns} rowKey={({ id }) => id} />
                </Section>
            ))}
            {assigned !== undefined && <AssignDialog channel={assigned} onClose={() => setAssigned(undefined)} />}
        </>
    );
}

function AllChannels() {
    return (
        <Page
            title="Channels"
            about="The channels Switchboard was added to. The agent of a channel gets every message nobody else is registered for."
        >
            <Loaded query={useQuery(channelsQuery)}>{(channels) => <Channels channels={channels} />}</Loaded>
        </Page>
    );
}

export function ChannelsPage() {
    return (
        <AdminsOnly title="Channels">
            <AllChannels />
        </AdminsOnly>
    );
}
