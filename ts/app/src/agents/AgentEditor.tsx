import { Button, MessageBar, MessageBarActions, MessageBarBody } from '@fluentui/react-components';
import { useMutation } from '@tanstack/react-query';
import type { Agent, AgentSpec } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useIsAdmin } from '../signin/SignInContext.ts';
import { EditingContext } from '../ui/Editing.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { LeaveGuard } from '../ui/LeaveGuard.tsx';
import { NewerNotice } from '../ui/NewerNotice.tsx';
import { SaveBar } from '../ui/SaveBar.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { AgentComparison } from './AgentComparison.tsx';
import { AgentFields } from './AgentFields.tsx';
import { isSameSpec, mergeSpecs, schemaProblem, toForm, toSpec } from './agentForm.ts';
import { PART_NAMES } from './agentParts.ts';

type Props = {
    /** The newest version the server has; absent for a new agent. */
    agent?: Agent;
    /** What a new agent begins with. */
    start: AgentSpec;
    /** Saves the definition on top of the version it is based on. */
    save: (spec: AgentSpec, basedOn: number) => Promise<Agent>;
    onSaved: (agent: Agent) => void;
};

/** Edits an agent. When someone else saves meanwhile, both changes come together here. */
export function AgentEditor({ agent, start, save, onSaved }: Props) {
    const { column } = useLayoutStyles();
    const isAdmin = useIsAdmin();
    const canEdit = isAdmin && !agent?.archived_at;
    const [base, setBase] = useState({ version: agent?.version ?? 0, spec: agent ?? start });
    const [form, setForm] = useState(() => toForm(base.spec));
    const [clashes, setClashes] = useState<ReturnType<typeof mergeSpecs>['clashes']>([]);
    const spec = toSpec(form);
    const isDirty = !isSameSpec(spec, base.spec);

    const adopt = (saved: Agent, kept: AgentSpec) => {
        setBase({ version: saved.version, spec: saved });
        setForm(toForm(kept));
    };
    const saving = useMutation({
        mutationFn: (sent: { spec: AgentSpec; basedOn: number }) => save(sent.spec, sent.basedOn),
        onSuccess: (saved, sent) => {
            // the form stays as it is: typing goes on while saving. A version after the next one is someone else's.
            setBase({ version: Math.min(saved.version, sent.basedOn + 1), spec: sent.spec });
            setClashes([]);
            onSaved(saved);
        },
    });
    // what was just saved arrives here as the newest version, too
    const newer = agent !== undefined && agent.version > base.version && !saving.isPending ? agent : undefined;
    if (newer !== undefined && !isDirty) {
        adopt(newer, newer);
    }
    const combine = (latest: Agent) => {
        const merged = mergeSpecs(base.spec, spec, latest);
        adopt(latest, merged.spec);
        setClashes(merged.clashes);
        saving.reset();
    };
    const hasProblem = form.tools.some((tool) => tool.kind === 'custom' && schemaProblem(tool.schema) !== undefined);

    return (
        <EditingContext value={canEdit}>
            <div className={column}>
                <AgentFields
                    form={form}
                    agentId={agent?.id}
                    onChange={(change) => setForm((before) => ({ ...before, ...change }))}
                />
            </div>
            {canEdit && (
                <SaveBar
                    isDirty={isDirty}
                    isPending={saving.isPending}
                    problem={hasProblem ? 'Correct the schema of the custom tool first' : undefined}
                    saveLabel={agent === undefined ? 'Create agent' : 'Save as new version'}
                    onSave={() => saving.mutate({ spec, basedOn: base.version })}
                    onDiscard={
                        agent &&
                        (() => {
                            setForm(toForm(base.spec));
                            setClashes([]);
                            saving.reset();
                        })
                    }
                >
                    {newer === undefined ? (
                        <ErrorMessage error={saving.error} title="Not saved" />
                    ) : (
                        <NewerNotice what={`version ${newer.version}`} onTakeOver={() => combine(newer)} />
                    )}
                    {clashes.length > 0 && (
                        <>
                            <MessageBar intent="warning" layout="multiline">
                                <MessageBarBody>
                                    You both changed: {clashes.map((part) => PART_NAMES[part]).join(', ')}. Your text
                                    was kept. This is how it differs from version {base.version}; nothing is saved yet.
                                </MessageBarBody>
                                <MessageBarActions>
                                    <Button onClick={() => setClashes([])}>Understood</Button>
                                </MessageBarActions>
                            </MessageBar>
                            <AgentComparison before={base.spec} after={spec} parts={clashes} />
                        </>
                    )}
                </SaveBar>
            )}
            <LeaveGuard isDirty={isDirty && canEdit && !saving.isPending} />
        </EditingContext>
    );
}
