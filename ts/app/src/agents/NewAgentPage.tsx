import { useNavigate } from 'react-router';
import { useSpace } from '../spaces/SpaceContext.ts';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { AgentEditor } from './AgentEditor.tsx';
import { NEW_AGENT } from './agentForm.ts';
import { createAgent } from './saveAgent.ts';

export function NewAgentPage() {
    const navigate = useNavigate();
    const notify = useNotify();
    const space = useSpace();
    return (
        <Page title="New agent" parent={{ label: 'Agents', to: '/agents' }}>
            <AgentEditor
                start={NEW_AGENT}
                save={(spec) => createAgent(space.id, spec)}
                onSaved={(agent) => {
                    notify(`Created ${agent.name}`);
                    navigate(`/agents/${agent.id}`);
                }}
            />
        </Page>
    );
}
