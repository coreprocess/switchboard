import { useQuery, useQueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Agent, AgentSetup, AgentUpdate, Setup } from '@this/switchboard-api/types.ts';
import { useParams } from 'react-router';
import { api } from '../api.ts';
import { agentQuery, agentSetupQuery, crewQuery, professionsQuery } from '../queries.ts';
import { ModelDeviation, OtherDeviations } from '../setup/DeviationFields.tsx';
import { setupProblem } from '../setup/deviations.ts';
import { SetupFields } from '../setup/SetupFields.tsx';
import {
    DEVIATION_FORM_NAMES,
    deviationUpdate,
    nameProblem,
    OWN_FORM_NAMES,
    ownUpdate,
    toDeviationForm,
    toOwnForm,
} from '../setup/setupForms.ts';
import { useCan } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { DefinitionEditor } from '../ui/DefinitionEditor.tsx';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { TextField } from '../ui/fields.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { Section } from '../ui/Section.tsx';
import { inheritedFrom } from './origins.ts';

/** Saves the name and the setup, and shows at once what the server made of them. */
function useSave(id: string) {
    const queries = useQueryClient();
    const notify = useNotify();
    return {
        save: async (body: AgentUpdate): Promise<AgentSetup> =>
            answer(api.PUT('/v1/agents/{id}', { params: { path: { id } }, body })),
        onSaved: (setup: AgentSetup) => {
            const { name } = setup;
            // until both are read again, the old state would look like someone else's change
            queries.setQueryData(agentSetupQuery(id).queryKey, setup);
            queries.setQueryData(agentQuery(id).queryKey, (before) => before && { ...before, name });
            notify(`Saved ${name}`);
        },
    };
}

type EditorProps = { agent: Agent; setup: AgentSetup };

function NameField({ name, onChange }: { name: string; onChange: (name: string) => void }) {
    return (
        <Section title="Agent">
            <TextField label="Name" isRequired value={name} onChange={onChange} />
        </Section>
    );
}

/** An agent that has a source: every part is inherited, or differs. */
function InheritingEditor({ agent, setup, inherited }: EditorProps & { inherited: Setup }) {
    const { save, onSaved } = useSave(agent.id);
    const crew = useQuery(crewQuery(agent.crew_id)).data;
    const professions = useQuery(professionsQuery(agent.space_id)).data ?? [];
    const from = inheritedFrom(agent, crew?.agents ?? [], professions) ?? 'its source';
    return (
        <DefinitionEditor
            current={toDeviationForm(setup.name, setup.deviations)}
            revision={setup.revision}
            names={DEVIATION_FORM_NAMES}
            canEdit
            problem={nameProblem}
            save={(form, basedOn = setup.revision) => save(deviationUpdate(form, basedOn))}
            revisionOf={(saved) => saved.revision}
            onSaved={onSaved}
        >
            {({ name, ...deviations }, change) => {
                const props = { inherited, from, value: deviations, onChange: change };
                return (
                    <>
                        <NameField name={name} onChange={(changed) => change({ name: changed })} />
                        <ModelDeviation {...props} />
                        <OtherDeviations {...props} />
                    </>
                );
            }}
        </DefinitionEditor>
    );
}

/** An agent without a source: its setup is complete. */
function OwnEditor({ agent, setup }: EditorProps) {
    const { save, onSaved } = useSave(agent.id);
    return (
        <DefinitionEditor
            current={toOwnForm(setup.name, setup.setup)}
            revision={setup.revision}
            names={OWN_FORM_NAMES}
            canEdit
            problem={(form) => nameProblem(form) ?? setupProblem(form)}
            save={(form, basedOn = setup.revision) => save(ownUpdate(form, basedOn))}
            revisionOf={(saved) => saved.revision}
            onSaved={onSaved}
        >
            {({ name, ...own }, change) => (
                <>
                    <NameField name={name} onChange={(changed) => change({ name: changed })} />
                    <SetupFields value={own} onChange={change} />
                </>
            )}
        </DefinitionEditor>
    );
}

function SetupView({ agent }: { agent: Agent }) {
    const canConfigure = useCan('configure');
    const query = useQuery({ ...agentSetupQuery(agent.id), enabled: canConfigure });
    return (
        <Page
            title={`Setup of ${agent.name}`}
            parent={{ label: agent.name, to: `/agents/${agent.id}` }}
            about="A change applies from the agent’s next step of work on. Subagents that inherit from it follow."
        >
            {canConfigure ? (
                <Loaded query={query}>
                    {(setup) =>
                        setup.inherited === null ? (
                            <OwnEditor agent={agent} setup={setup} />
                        ) : (
                            <InheritingEditor agent={agent} setup={setup} inherited={setup.inherited} />
                        )
                    }
                </Loaded>
            ) : (
                <EmptyNote>Only who may configure the workspace sees how an agent is set up.</EmptyNote>
            )}
        </Page>
    );
}

export function AgentSetupPage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(agentQuery(id))} parent={{ label: 'Agents', to: '/agents' }}>
            {(agent) => (
                <OfSpace spaceId={agent.space_id}>
                    <SetupView key={agent.id} agent={agent} />
                </OfSpace>
            )}
        </Loaded>
    );
}
