import { Button, MessageBar, MessageBarBody } from '@fluentui/react-components';
import { ArchiveRegular, PlayRegular } from '@fluentui/react-icons';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Deployment } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate, useParams } from 'react-router';
import { api } from '../api.ts';
import { deploymentQuery } from '../queries.ts';
import { StartSessionDialog } from '../sessions/StartSessionDialog.tsx';
import { useIsAdmin } from '../signin/SignInContext.ts';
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
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { DeploymentFields } from './DeploymentFields.tsx';
import { DEPLOYMENT_NAMES, NEW_DEPLOYMENT, toForm, toSpec } from './deploymentForm.ts';

const parent = { label: 'Deployments', to: '/deployments' };

export function NewDeploymentPage() {
    const navigate = useNavigate();
    const notify = useNotify();
    const space = useSpace();
    return (
        <Page title="New deployment" parent={parent}>
            <DefinitionEditor
                current={NEW_DEPLOYMENT}
                names={DEPLOYMENT_NAMES}
                canEdit={useCan('configure')}
                save={(form) => answer(api.POST('/v1/deployments', { body: { ...toSpec(form), space_id: space.id } }))}
                onSaved={({ id, name }) => {
                    notify(`Created ${name}`);
                    navigate(`/deployments/${id}`);
                }}
            >
                {(form, change) => <DeploymentFields form={form} onChange={change} />}
            </DefinitionEditor>
        </Page>
    );
}

function DeploymentView({ deployment }: { deployment: Deployment }) {
    const navigate = useNavigate();
    const notify = useNotify();
    const queries = useQueryClient();
    const { flush } = useLayoutStyles();
    const canConfigure = useCan('configure');
    const canRun = useCan('run');
    const [isStarting, setIsStarting] = useState(false);
    const isAdmin = useIsAdmin();
    const canArchive = canConfigure && !deployment.archived_at;
    // what local agents reach leaves Switchboard: only administrators change such a deployment
    const isForAdmins = deployment.for_local_agents === true && !isAdmin;
    const canEdit = canArchive && !isForAdmins;
    const params = { path: { id: deployment.id } };
    return (
        <Page
            title={deployment.name}
            parent={parent}
            about={
                <>
                    <ArchivedBadge archivedAt={deployment.archived_at} /> Saved <Moment time={deployment.updated_at} />{' '}
                    · <TextLink to={`/sessions?deployment=${deployment.id}`}>Sessions</TextLink> ·{' '}
                    <CopyableId id={deployment.id} />
                </>
            }
            actions={
                <>
                    {canRun && !deployment.archived_at && (
                        <Button appearance="primary" icon={<PlayRegular />} onClick={() => setIsStarting(true)}>
                            Start session
                        </Button>
                    )}
                    {canArchive && (
                        <ConfirmButton
                            label="Archive"
                            icon={<ArchiveRegular />}
                            question={`Archive the deployment “${deployment.name}”?`}
                            consequence="No new session can be started from it. Sessions that exist go on."
                            action={() => answer(api.POST('/v1/deployments/{id}/archive', { params }))}
                            onDone={() => navigate(parent.to)}
                        />
                    )}
                </>
            }
        >
            {!canConfigure && <p className={flush}>{deployment.description}</p>}
            {!canConfigure && deployment.for_local_agents && (
                <p className={flush}>Local agents can talk to this deployment.</p>
            )}
            {canConfigure && isForAdmins && (
                <MessageBar>
                    <MessageBarBody>
                        Local agents can talk to this deployment, so only administrators of Switchboard change it.
                    </MessageBarBody>
                </MessageBar>
            )}
            {/* who may not configure the workspace gets the deployment without its parts: there is nothing to show */}
            {canConfigure && (
                <DefinitionEditor
                    current={toForm(deployment)}
                    updatedAt={deployment.updated_at}
                    names={DEPLOYMENT_NAMES}
                    canEdit={canEdit}
                    save={(form, basedOn) => {
                        const body = { ...toSpec(form), expected_updated_at: basedOn };
                        return answer(api.PUT('/v1/deployments/{id}', { params, body }));
                    }}
                    onSaved={(saved) => {
                        // until it is read again, the old state would look like someone else's change
                        queries.setQueryData(deploymentQuery(saved.id).queryKey, saved);
                        notify(`Saved ${saved.name}`);
                    }}
                >
                    {(form, change) => <DeploymentFields form={form} onChange={change} />}
                </DefinitionEditor>
            )}
            {isStarting && <StartSessionDialog deploymentId={deployment.id} onClose={() => setIsStarting(false)} />}
        </Page>
    );
}

export function DeploymentPage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(deploymentQuery(id))}>
            {(deployment) => (
                <OfSpace spaceId={deployment.space_id}>
                    <DeploymentView key={deployment.id} deployment={deployment} />
                </OfSpace>
            )}
        </Loaded>
    );
}
