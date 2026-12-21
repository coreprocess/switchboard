import { ArchiveRegular } from '@fluentui/react-icons';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Environment } from '@this/switchboard-api/types.ts';
import { useNavigate, useParams } from 'react-router';
import { api } from '../api.ts';
import { environmentQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { ArchivedBadge } from '../ui/ArchivedBadge.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { CopyableId } from '../ui/CopyableId.tsx';
import { DefinitionEditor } from '../ui/DefinitionEditor.tsx';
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
                onSaved={({ id, name }) => {
                    notify(`Created ${name}`);
                    navigate(`/environments/${id}`);
                }}
            >
                {(form, change) => <EnvironmentFields form={form} onChange={change} />}
            </DefinitionEditor>
        </Page>
    );
}

function EnvironmentView({ environment }: { environment: Environment }) {
    const navigate = useNavigate();
    const notify = useNotify();
    const queries = useQueryClient();
    const canEdit = useCan('configure') && !environment.archived_at;
    const params = { path: { id: environment.id } };
    return (
        <Page
            title={environment.name}
            parent={parent}
            about={
                <>
                    <ArchivedBadge archivedAt={environment.archived_at} /> Saved{' '}
                    <Moment time={environment.updated_at} /> · <CopyableId id={environment.id} />
                </>
            }
            actions={
                canEdit && (
                    <ConfirmButton
                        label="Archive"
                        icon={<ArchiveRegular />}
                        question={`Archive the environment “${environment.name}”?`}
                        consequence="No new session can use it. Sessions that exist keep what they started with."
                        action={() => answer(api.POST('/v1/environments/{id}/archive', { params }))}
                        onDone={() => navigate(parent.to)}
                    />
                )
            }
        >
            <DefinitionEditor
                current={toForm(environment)}
                updatedAt={environment.updated_at}
                names={ENVIRONMENT_NAMES}
                canEdit={canEdit}
                save={(form, basedOn) => {
                    const body = { ...toSpec(form), expected_updated_at: basedOn };
                    return answer(api.PUT('/v1/environments/{id}', { params, body }));
                }}
                onSaved={(saved) => {
                    // until it is read again, the old state would look like someone else's change
                    queries.setQueryData(environmentQuery(saved.id).queryKey, saved);
                    notify(`Saved ${saved.name}`);
                }}
            >
                {(form, change) => <EnvironmentFields form={form} onChange={change} />}
            </DefinitionEditor>
        </Page>
    );
}

export function EnvironmentPage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(environmentQuery(id))}>
            {(environment) => (
                <OfSpace spaceId={environment.space_id}>
                    <EnvironmentView key={environment.id} environment={environment} />
                </OfSpace>
            )}
        </Loaded>
    );
}
