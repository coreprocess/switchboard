import {
    Button,
    Menu,
    MenuItem,
    MenuList,
    MenuPopover,
    MenuTrigger,
    MessageBar,
    MessageBarBody,
} from '@fluentui/react-components';
import { ArchiveRegular, HistoryRegular, MoreHorizontalRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Agent } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate, useParams } from 'react-router';
import { api } from '../api.ts';
import { agentQuery } from '../queries.ts';
import { useCan } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { CopyableId } from '../ui/CopyableId.tsx';
import { downloadText } from '../ui/download.ts';
import { Loaded } from '../ui/Loaded.tsx';
import { Moment } from '../ui/Moment.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { AgentEditor } from './AgentEditor.tsx';
import { toForm, toSpec } from './agentForm.ts';
import { ImportDialog } from './ImportDialog.tsx';
import { updateAgent } from './saveAgent.ts';

function exportAgent(agent: Agent) {
    downloadText(`${agent.name}.json`, `${JSON.stringify(toSpec(toForm(agent)), null, 2)}\n`, 'application/json');
}

function AgentActions({ agent, onImport }: { agent: Agent; onImport: () => void }) {
    const navigate = useNavigate();
    const canEdit = useCan('configure') && !agent.archived_at;
    return (
        <>
            <Button icon={<HistoryRegular />} onClick={() => navigate(`/agents/${agent.id}/versions`)}>
                Versions
            </Button>
            {canEdit && (
                <ConfirmButton
                    label="Archive"
                    icon={<ArchiveRegular />}
                    question={`Archive the agent “${agent.name}”?`}
                    consequence="No new session can use it. Sessions that exist go on."
                    action={() => answer(api.POST('/v1/agents/{id}/archive', { params: { path: { id: agent.id } } }))}
                    onDone={() => navigate('/agents')}
                />
            )}
            <Menu>
                <MenuTrigger disableButtonEnhancement>
                    <Button icon={<MoreHorizontalRegular />} aria-label="More" />
                </MenuTrigger>
                <MenuPopover>
                    <MenuList>
                        <MenuItem onClick={() => exportAgent(agent)}>Export as JSON</MenuItem>
                        {canEdit && <MenuItem onClick={onImport}>Import JSON as new version</MenuItem>}
                    </MenuList>
                </MenuPopover>
            </Menu>
        </>
    );
}

function AgentView({ agent }: { agent: Agent }) {
    const notify = useNotify();
    const [isImporting, setIsImporting] = useState(false);
    const onSaved = ({ version }: Agent) => notify(`Saved as version ${version}`);
    return (
        <Page
            title={agent.name}
            parent={{ label: 'Agents', to: '/agents' }}
            about={
                <>
                    Version {agent.version}, saved <Moment time={agent.updated_at} /> · <CopyableId id={agent.id} />
                </>
            }
            actions={<AgentActions agent={agent} onImport={() => setIsImporting(true)} />}
        >
            {agent.archived_at && (
                <MessageBar>
                    <MessageBarBody>This agent is archived and cannot be changed.</MessageBarBody>
                </MessageBar>
            )}
            <AgentEditor
                agent={agent}
                start={agent}
                save={(spec, basedOn) => updateAgent(agent.id, basedOn, spec)}
                onSaved={onSaved}
            />
            {isImporting && (
                <ImportDialog
                    title={`Import a definition into “${agent.name}”`}
                    submitLabel="Save as new version"
                    submit={(spec) => updateAgent(agent.id, agent.version, spec)}
                    onDone={onSaved}
                    onClose={() => setIsImporting(false)}
                />
            )}
        </Page>
    );
}

export function AgentPage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(agentQuery(id))}>
            {(agent) => (
                <OfSpace spaceId={agent.space_id}>
                    <AgentView key={agent.id} agent={agent} />
                </OfSpace>
            )}
        </Loaded>
    );
}
