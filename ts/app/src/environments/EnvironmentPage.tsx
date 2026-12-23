import { DeleteRegular } from '@fluentui/react-icons';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Environment } from '@this/switchboard-api/types.ts';
import { useNavigate, useParams } from 'react-router';
import { affectedNote } from '../affected/AffectedNote.tsx';
import { useSaveWarning } from '../affected/useSaveWarning.ts';
import { api } from '../api.ts';
import { Credentials } from '../credentials/Credentials.tsx';
import { environmentQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { CopyableId } from '../ui/CopyableId.tsx';
import { DefinitionEditor } from '../ui/DefinitionEditor.tsx';
import { AFTER_DONE } from '../ui/LeaveGuard.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { Moment } from '../ui/Moment.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { EnvironmentFields } from './EnvironmentFields.tsx';
import { ENVIRONMENT_NAMES, NEW_ENVIRONMENT, toForm, toSpec } from './environmentForm.ts';

const parent = { label: 'Environments', to: '/environments' };

export function NewEnvironmentPage() {
    const navigate = useNavigate();
    const notify = useNotify();
    const space = useSpace();
    return (
        <Page title="New environment" parent={parent}>
            <DefinitionEditor
                current={NEW_ENVIRONMENT}
                names={ENVIRONMENT_NAMES}
                canEdit={useCan('configure')}
                save={(form) => answer(api.POST('/v1/environments', { body: { ...toSpec(form), space_id: space.id } }))}
                revisionOf={(saved) => saved.updated_at}
                onSaved={({ id, name }) => {
                    notify(`Created ${name}`);
                    navigate(`/environments/${id}`, AFTER_DONE);
                }}
            >
                {(form, change) => <EnvironmentFields form={form} onChange={change} />}
            </DefinitionEditor>
        </Page>
    );
}

function EnvironmentView({ environment }: { environment: Environment }) {
    const notify = useNotify();
    const queries = useQueryClient();
    const canEdit = useCan('configure');
    const params = { path: { id: environment.id } };
    const warn = useSaveWarning('environments', environment.id);
    return (
        <Page
            title={environment.name}
            parent={parent}
            about={
                <>
                    Saved <Moment time={environment.updated_at} /> · <CopyableId id={environment.id} />
                </>
            }
            actions={
                canEdit && (
                    <ConfirmButton
                        label="Delete"
                        icon={<DeleteRegular />}
                        question={`Delete the environment “${environment.name}”?`}
                        consequence={(queries) =>
                            affectedNote(
                                queries,
                                'environments',
                                environment.id,
                                'An environment can only be deleted when nobody works with it. Its credentials are deleted for good, too.'
                            )
                        }
                        action={() => answer(api.DELETE('/v1/environments/{id}', { params }))}
                        leaveTo={parent.to}
                    />
                )
            }
        >
            <DefinitionEditor
                current={toForm(environment)}
                revision={environment.updated_at}
                warn={warn}
                names={ENVIRONMENT_NAMES}
                canEdit={canEdit}
                save={(form, basedOn = environment.updated_at) => {
                    const body = { ...toSpec(form), expected_updated_at: basedOn };
                    return answer(api.PUT('/v1/environments/{id}', { params, body }));
                }}
                revisionOf={(saved) => saved.updated_at}
                onSaved={(saved) => {
                    // until it is read again, the old state would look like someone else's change
                    queries.setQueryData(environmentQuery(saved.id).queryKey, saved);
                    notify(`Saved ${saved.name}`);
                }}
            >
                {(form, change) => <EnvironmentFields form={form} onChange={change} />}
            </DefinitionEditor>
            <Credentials environment={environment} />
        </Page>
    );
}

export function EnvironmentPage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(environmentQuery(id))} parent={parent}>
            {(environment) => (
                <OfSpace spaceId={environment.space_id}>
                    <EnvironmentView key={environment.id} environment={environment} />
                </OfSpace>
            )}
        </Loaded>
    );
}
