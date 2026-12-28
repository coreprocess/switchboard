import { Checkbox } from '@fluentui/react-components';
import { DeleteRegular, PersonDeleteRegular } from '@fluentui/react-icons';
import { useMutation, useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Member, Rights, SpaceView } from '@this/switchboard-api/types.ts';
import { useParams } from 'react-router';
import { api } from '../api.ts';
import { membersQuery, peopleQuery, spacesQuery } from '../queries.ts';
import { AddChoice } from '../ui/AddChoice.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { CopyableId } from '../ui/CopyableId.tsx';
import { type Column, DataTable } from '../ui/DataTable.tsx';
import { DefinitionEditor } from '../ui/DefinitionEditor.tsx';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { LinesField, TextField } from '../ui/fields.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { Moment } from '../ui/Moment.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { Section } from '../ui/Section.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { AdminsOnly } from './AdminsOnly.tsx';
import { ServerConfigurations } from './configuration/ServerConfigurations.tsx';
import { isLastRight, RIGHTS, rightsOf, withRight } from './rights.ts';
import { daysProblem, SPACE_NAMES, spaceProblem, toForm, toSpec } from './spaceForm.ts';

const parent = { label: 'Workspaces', to: '/workspaces' };

function Members({ space }: { space: SpaceView }) {
    const { flush, quiet } = useLayoutStyles();
    const members = useQuery(membersQuery(space.id));
    const people = useQuery(peopleQuery);
    const allow = useMutation({
        mutationFn: ({ person, before, rights }: { person: string; before?: Rights; rights: Rights }) => {
            const params = { path: { id: space.id, person_id: person } };
            const body = { ...rights, based_on: before };
            return answer(api.PUT('/v1/spaces/{id}/members/{person_id}', { params, body }));
        },
    });
    // known only once both lists are there
    const others = members.data && people.data?.filter(({ id }) => !members.data.some((member) => member.id === id));

    const columns: Column<Member>[] = [
        { label: 'Name', render: ({ name }) => <strong>{name}</strong> },
        ...RIGHTS.map(
            ({ right, label }): Column<Member> => ({
                label,
                hasControls: true,
                render: (member) => (
                    <Checkbox
                        aria-label={`${member.name}: ${label}`}
                        checked={member[right] === true}
                        disabled={allow.isPending || isLastRight(member, right)}
                        title={
                            isLastRight(member, right) ? 'Remove the member to take the last right away.' : undefined
                        }
                        onChange={(_, data) =>
                            allow.mutate({
                                person: member.id,
                                before: rightsOf(member),
                                rights: withRight(rightsOf(member), right, data.checked === true),
                            })
                        }
                    />
                ),
            })
        ),
        {
            label: 'Remove',
            hasControls: true,
            render: ({ id, name }) => (
                <ConfirmButton
                    label="Remove"
                    isIconOnly
                    size="small"
                    appearance="subtle"
                    icon={<PersonDeleteRegular />}
                    question={`Remove ${name} from “${space.name}”?`}
                    consequence="They lose all rights in this workspace at once. Their agents stay."
                    action={() => {
                        const params = { path: { id: space.id, person_id: id } };
                        return answer(api.DELETE('/v1/spaces/{id}/members/{person_id}', { params }));
                    }}
                />
            ),
        },
    ];

    return (
        <Section
            title="Members"
            about="What each person may do in this workspace. Administrators are not listed: they may do everything in every workspace."
        >
            <ul className={flush}>
                {RIGHTS.map(({ right, label, allows }) => (
                    <li key={right} className={quiet}>
                        <strong>{label}</strong>: {allows}
                    </li>
                ))}
            </ul>
            <Loaded query={members}>
                {(all) =>
                    all.length === 0 ? (
                        <EmptyNote>Nobody but the administrators can use this workspace yet.</EmptyNote>
                    ) : (
                        <DataTable label="Rights of the members" rows={all} columns={columns} rowKey={({ id }) => id} />
                    )
                }
            </Loaded>
            <ErrorMessage error={allow.error ?? people.error} />
            {others !== undefined && (
                <AddChoice
                    label="Add a member"
                    empty="Everyone who signed in is a member"
                    choices={others.map(({ id, name }) => ({ value: id, label: name }))}
                    onAdd={(person) => allow.mutate({ person, rights: { run: true } })}
                />
            )}
            <p className={quiet}>People can be added once they have signed in to Switchboard for the first time.</p>
        </Section>
    );
}

function SpaceEditor({ space }: { space: SpaceView }) {
    const notify = useNotify();
    const params = { path: { id: space.id } };
    return (
        <Page
            title={space.name}
            parent={parent}
            about={
                <>
                    Changed <Moment time={space.updated_at} /> · <CopyableId id={space.id} />
                </>
            }
            actions={
                <ConfirmButton
                    label="Delete"
                    icon={<DeleteRegular />}
                    question={`Delete the workspace “${space.name}”?`}
                    consequence="Only a workspace that holds nothing but members can be deleted. Its members lose their rights in it."
                    action={() => answer(api.DELETE('/v1/spaces/{id}', { params }))}
                    leaveTo={parent.to}
                />
            }
        >
            <DefinitionEditor
                current={toForm(space)}
                revision={space.revision}
                names={SPACE_NAMES}
                canEdit
                problem={spaceProblem}
                save={(form, basedOn = space.revision) =>
                    answer(api.PUT('/v1/spaces/{id}', { params, body: { ...toSpec(form), based_on: basedOn } }))
                }
                revisionOf={(saved) => saved.revision}
                onSaved={({ name }) => notify(`Saved ${name}`)}
            >
                {(form, change) => (
                    <Section title="Workspace">
                        <TextField
                            label={SPACE_NAMES.name}
                            isRequired
                            value={form.name}
                            onChange={(name) => change({ name })}
                        />
                        <TextField
                            label={SPACE_NAMES.days}
                            type="number"
                            hint="An agent that did nothing for this long is deleted with everything it wrote, unless it has a loop, a channel or subagents."
                            problem={daysProblem(form.days)}
                            value={form.days}
                            onChange={(days) => change({ days })}
                        />
                        <LinesField
                            label={SPACE_NAMES.servers}
                            hint="One address per line. Environments and credentials of this workspace may name these MCP servers and no others; Switchboard calls them from inside its network."
                            rows={4}
                            placeholder="https://mcp.example.com/mcp"
                            value={form.servers}
                            onChange={(servers) => change({ servers })}
                        />
                    </Section>
                )}
            </DefinitionEditor>
            <ServerConfigurations space={space} />
            <Members space={space} />
        </Page>
    );
}

function Space() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(spacesQuery)}>
            {(spaces) => {
                const space = spaces.find((one) => one.id === id);
                return space === undefined ? (
                    <Page title="Workspace" parent={parent}>
                        <EmptyNote>There is no such workspace.</EmptyNote>
                    </Page>
                ) : (
                    <SpaceEditor key={space.id} space={space} />
                );
            }}
        </Loaded>
    );
}

export function SpacePage() {
    return (
        <AdminsOnly title="Workspaces">
            <Space />
        </AdminsOnly>
    );
}
