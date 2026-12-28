import { Button, MessageBar, MessageBarBody, makeStyles, Select, tokens } from '@fluentui/react-components';
import { SettingsRegular } from '@fluentui/react-icons';
import { useMutation, useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Environment, McpConfiguration, SpaceView } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { api } from '../../api.ts';
import { environmentsQuery, mcpConfigurationsQuery } from '../../queries.ts';
import { ConfirmButton } from '../../ui/ConfirmButton.tsx';
import { EmptyNote } from '../../ui/EmptyNote.tsx';
import { ErrorMessage } from '../../ui/ErrorMessage.tsx';
import { Loaded } from '../../ui/Loaded.tsx';
import { Moment } from '../../ui/Moment.tsx';
import { Section } from '../../ui/Section.tsx';
import { useLayoutStyles } from '../../ui/useLayoutStyles.ts';
import { ConfigurationView } from './ConfigurationView.tsx';
import { configurationOf, environmentsUsing } from './servers.ts';

const useStyles = makeStyles({
    server: {
        display: 'flex',
        flexDirection: 'column',
        gap: '8px',
        padding: '12px',
        borderRadius: tokens.borderRadiusLarge,
        backgroundColor: tokens.colorNeutralBackground2,
    },
    address: { fontWeight: tokens.fontWeightSemibold, overflowWrap: 'anywhere' },
    summary: { overflowWrap: 'anywhere' },
    through: { maxWidth: '360px' },
    list: { display: 'flex', flexDirection: 'column', gap: '12px', margin: 0, padding: 0, listStyleType: 'none' },
});

type ServerProps = { space: SpaceView; server: string; stored?: McpConfiguration; using: Environment[] };

function Server({ space, server, stored, using }: ServerProps) {
    const styles = useStyles();
    const { rowCentered, small } = useLayoutStyles();
    const [chosen, setChosen] = useState<string>();
    const [isOpen, setIsOpen] = useState(false);
    // a workspace has no credential of its own: an environment that uses the server lends its one
    const environment = using.find(({ id }) => id === chosen) ?? using[0];
    const choice = { server, environment_id: environment?.id };
    const params = { path: { id: space.id } };
    const probe = useMutation({
        mutationFn: () => answer(api.POST('/v1/spaces/{id}/mcp_configurations/probe', { params, body: choice })),
        onSuccess: (offer) => setIsOpen(offer.has_page),
        meta: { changesNothing: true },
    });
    const offer = probe.data;

    return (
        <li className={styles.server} aria-label={server}>
            <span className={styles.address}>{server}</span>
            {stored === undefined ? (
                <span className={small}>No configuration is stored.</span>
            ) : (
                <>
                    <span className={styles.summary}>{stored.summary || 'A configuration is stored.'}</span>
                    <span className={small}>
                        Saved <Moment time={stored.saved_at} /> by {stored.saved_by.name}
                    </span>
                </>
            )}
            {using.length > 1 && (
                <Select
                    className={styles.through}
                    aria-label={`Environment whose credential reaches ${server}`}
                    value={environment?.id}
                    onChange={(event) => setChosen(event.target.value)}
                >
                    {using.map(({ id, name }) => (
                        <option key={id} value={id}>
                            With the credential of “{name}”
                        </option>
                    ))}
                </Select>
            )}
            {using.length === 1 && <span className={small}>Reached with the credential of “{environment?.name}”.</span>}
            {using.length === 0 && (
                <span className={small}>No environment uses this server yet: it is reached without a credential.</span>
            )}
            {offer?.has_page === false && (
                <MessageBar>
                    <MessageBarBody>This server brings no configuration page.</MessageBarBody>
                </MessageBar>
            )}
            {offer?.is_required === true && stored === undefined && (
                <MessageBar intent="warning">
                    <MessageBarBody>
                        This server requires a configuration. Without one, agents get no tools from it.
                    </MessageBarBody>
                </MessageBar>
            )}
            <ErrorMessage error={probe.error} />
            <div className={rowCentered}>
                <Button icon={<SettingsRegular />} disabled={probe.isPending} onClick={() => probe.mutate()}>
                    Configure
                </Button>
                {stored !== undefined && (
                    <ConfirmButton
                        label="Remove configuration"
                        appearance="subtle"
                        question={`Remove the configuration of ${server}?`}
                        consequence="Agents of this workspace then send no configuration to the server. A server that does not require one shows everything it has again, in every environment that uses it; a server that requires one offers nothing."
                        action={() => {
                            const query = { server };
                            return answer(
                                api.DELETE('/v1/spaces/{id}/mcp_configurations', { params: { ...params, query } })
                            );
                        }}
                    />
                )}
            </div>
            {isOpen && <ConfigurationView spaceId={space.id} choice={choice} onClose={() => setIsOpen(false)} />}
        </li>
    );
}

/** The MCP servers the workspace allows, each with the configuration its own page produced. */
export function ServerConfigurations({ space }: { space: SpaceView }) {
    const styles = useStyles();
    const stored = useQuery(mcpConfigurationsQuery(space.id));
    const environments = useQuery(environmentsQuery(space.id));
    const servers = space.mcp_servers;
    return (
        <Section
            title="Configuration of MCP servers"
            about="A server can bring a page of its own to choose what it offers to this workspace. Switchboard keeps the result and sends it with every request to that server. A configuration can add tools: they are switched on in every environment whose default for the server is “enabled”."
        >
            {servers.length === 0 ? (
                <EmptyNote>This workspace allows no MCP server yet.</EmptyNote>
            ) : (
                <Loaded query={stored}>
                    {(configurations) => (
                        <ul className={styles.list}>
                            {servers.map((server) => (
                                <Server
                                    key={server}
                                    space={space}
                                    server={server}
                                    stored={configurationOf(configurations, server)}
                                    using={environmentsUsing(environments.data ?? [], server)}
                                />
                            ))}
                        </ul>
                    )}
                </Loaded>
            )}
            <ErrorMessage error={environments.error} />
        </Section>
    );
}
