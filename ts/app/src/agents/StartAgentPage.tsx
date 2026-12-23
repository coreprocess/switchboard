import { Button, mergeClasses } from '@fluentui/react-components';
import { PlayRegular } from '@fluentui/react-icons';
import { useMutation, useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { ProfessionSummary } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router';
import { api } from '../api.ts';
import { BudgetFields, OverrideFields } from '../budget/BudgetFields.tsx';
import { AttachButton, AttachedFiles, useAttachments } from '../message/AttachmentPicker.tsx';
import { toMessage } from '../message/attachments.ts';
import { professionQuery, professionsQuery } from '../queries.ts';
import { OtherDeviations } from '../setup/DeviationFields.tsx';
import { InheritedModel } from '../setup/InheritedModel.tsx';
import { SetupFields } from '../setup/SetupFields.tsx';
import { useCan, useCanStart, useSpace } from '../spaces/SpaceContext.ts';
import { Disclosure } from '../ui/Disclosure.tsx';
import { EditingContext } from '../ui/Editing.ts';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { AreaField, ChoiceField, TextField } from '../ui/fields.tsx';
import { AFTER_DONE, LeaveGuard } from '../ui/LeaveGuard.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { isSame } from '../ui/mergeChanges.ts';
import { Page } from '../ui/Page.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { FREE, NEW_START, type StartForm, startProblem, toStart, withProfession } from './startForm.ts';

type PartProps = { form: StartForm; change: (change: Partial<StartForm>) => void };

/** For who configures the workspace: everything else the agent can have other than its profession. */
function FurtherDeviations({ form, change, profession }: PartProps & { profession: ProfessionSummary }) {
    const { column } = useLayoutStyles();
    const query = useQuery(professionQuery(profession.id));
    return (
        <Disclosure header="Let it differ from the profession">
            {() => (
                <Loaded query={query}>
                    {(complete) => (
                        <div className={column}>
                            <OtherDeviations
                                inherited={complete}
                                from={`the profession “${profession.name}”`}
                                value={form.deviations}
                                onChange={(deviations) => change({ deviations: { ...form.deviations, ...deviations } })}
                            />
                            <Section title="Budget">
                                <OverrideFields
                                    hasProfession
                                    value={form.override}
                                    onChange={(override) => change({ override })}
                                />
                            </Section>
                        </div>
                    )}
                </Loaded>
            )}
        </Disclosure>
    );
}

/** For who configures the workspace: an agent that has everything from here. */
function FreeSetup({ form, change }: PartProps) {
    return (
        <>
            <SetupFields value={form.setup} onChange={(setup) => change({ setup: { ...form.setup, ...setup } })} />
            <Section title="Budget">
                <BudgetFields hint="Empty: no limit." value={form.limit} onChange={(limit) => change({ limit })} />
            </Section>
        </>
    );
}

function Start({ professions }: { professions: ProfessionSummary[] }) {
    const { column, rowCentered, small, flush } = useLayoutStyles();
    const navigate = useNavigate();
    const space = useSpace();
    const canConfigure = useCan('configure');
    const [params] = useSearchParams();
    const [initial] = useState<StartForm>(() => {
        const asked = params.get('profession') ?? '';
        const only = professions.length === 1 ? professions[0]?.id : undefined;
        const known = professions.some(({ id }) => id === asked) ? asked : undefined;
        return { ...NEW_START, profession: known ?? only ?? '' };
    });
    const [form, setForm] = useState(initial);
    const attachments = useAttachments();
    const change = (changed: Partial<StartForm>) => setForm((before) => ({ ...before, ...changed }));
    const start = useMutation({
        mutationFn: async () => {
            const { file_ids = [] } = await toMessage(form.text, attachments.files);
            return answer(api.POST('/v1/crews', { body: toStart(form, space.id, file_ids) }));
        },
        onSuccess: ({ id }) => navigate(`/agents/${id}`, AFTER_DONE),
    });
    const chosen = professions.find(({ id }) => id === form.profession);
    const choices = professions.map(({ id, name }) => ({ value: id, label: name }));
    const problem = startProblem(form, attachments.files.length);
    const isStarted = start.isPending || start.isSuccess;
    return (
        // what is changed after the start would be lost with the page
        <EditingContext value={!isStarted}>
            <div className={column}>
                <Section title="Task">
                    <ChoiceField
                        label="Profession"
                        isRequired
                        placeholder="Choose a profession"
                        choices={
                            canConfigure ? [...choices, { value: FREE, label: 'None: assemble it freely' }] : choices
                        }
                        value={form.profession}
                        onChange={(profession) => setForm(withProfession(form, profession))}
                    />
                    {chosen?.description && <p className={mergeClasses(flush, small)}>{chosen.description}</p>}
                    <AreaField
                        label="Message"
                        isRequired
                        rows={6}
                        hint="What the agent should do. It begins at once."
                        value={form.text}
                        onChange={(text) => change({ text })}
                    />
                    <AttachedFiles attachments={attachments} disabled={isStarted} />
                    <div>
                        <AttachButton attachments={attachments} disabled={isStarted} />
                    </div>
                    <TextField
                        label="Name"
                        isRequired={form.profession === FREE}
                        placeholder={chosen?.name}
                        hint={chosen && 'Optional: how the agent is called in lists and by others.'}
                        value={form.name}
                        onChange={(name) => change({ name })}
                    />
                    {chosen !== undefined && (
                        <InheritedModel
                            inherited={chosen.model}
                            from="the profession"
                            value={form.deviations}
                            onChange={(model) => change({ deviations: { ...form.deviations, ...model } })}
                        />
                    )}
                </Section>
                {canConfigure && chosen !== undefined && (
                    <FurtherDeviations key={chosen.id} form={form} change={change} profession={chosen} />
                )}
                {canConfigure && form.profession === FREE && <FreeSetup form={form} change={change} />}
                <ErrorMessage error={start.error} title="Not started" />
                <div className={rowCentered}>
                    <Button
                        appearance="primary"
                        icon={<PlayRegular />}
                        disabled={problem !== undefined || isStarted}
                        onClick={() => start.mutate()}
                    >
                        Start
                    </Button>
                    {problem !== undefined && <span className={small}>{problem}</span>}
                </div>
                <LeaveGuard isDirty={!isSame(form, initial) || attachments.files.length > 0} />
            </div>
        </EditingContext>
    );
}

export function StartAgentPage() {
    const canStart = useCanStart();
    const canConfigure = useCan('configure');
    const query = useQuery(professionsQuery(useSpace().id));
    return (
        <Page title="Start an agent" parent={{ label: 'Agents', to: '/agents' }}>
            {canStart ? (
                <Loaded query={query}>
                    {(professions) =>
                        professions.length === 0 && !canConfigure ? (
                            <EmptyNote>There are no professions in this workspace yet.</EmptyNote>
                        ) : (
                            <Start professions={professions} />
                        )
                    }
                </Loaded>
            ) : (
                <EmptyNote>You may not start agents in this workspace.</EmptyNote>
            )}
        </Page>
    );
}
