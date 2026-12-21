import { Field, makeStyles, Select } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import { useState } from 'react';
import { useNavigate } from 'react-router';
import { api } from '../api.ts';
import { deploymentsQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { FormDialog } from '../ui/FormDialog.tsx';
import { AreaField, TextField } from '../ui/fields.tsx';
import { AttachButton, AttachedFiles, useAttachments } from './AttachmentPicker.tsx';
import { messageContent } from './attachments.ts';
import { textOf } from './conversation.ts';

const useStyles = makeStyles({ attach: { alignSelf: 'flex-start' } });

type Props = {
    /** The deployment to start; the person chooses one when it is absent. */
    deploymentId?: string;
    onClose: () => void;
};

export function StartSessionDialog({ deploymentId = '', onClose }: Props) {
    const styles = useStyles();
    const navigate = useNavigate();
    const deployments = useQuery(deploymentsQuery(useSpace().id));
    const [chosen, setChosen] = useState(deploymentId);
    const [title, setTitle] = useState('');
    const [message, setMessage] = useState('');
    const attachments = useAttachments();
    const deployment = deployments.data?.find(({ id }) => id === chosen);
    const opening = textOf(deployment?.initial_message ?? []);

    const start = async () => {
        const content = await messageContent(message, attachments.files);
        const body = { deployment_id: chosen, title: title.trim() || null, content };
        return answer(api.POST('/v1/sessions', { body }));
    };
    return (
        <FormDialog
            title="Start a session"
            submitLabel="Start"
            submit={start}
            onDone={(session) => navigate(`/sessions/${session.id}`)}
            onClose={onClose}
        >
            <ErrorMessage error={deployments.error} />
            <Field label="Deployment" required hint={deployment?.description ?? undefined}>
                <Select required value={chosen} onChange={(event) => setChosen(event.target.value)}>
                    <option value="" disabled>
                        Choose a deployment
                    </option>
                    {deployments.data?.map(({ id, name }) => (
                        <option key={id} value={id}>
                            {name}
                        </option>
                    ))}
                </Select>
            </Field>
            <TextField label="Title" value={title} onChange={setTitle} hint="Optional; it helps to find the session." />
            <AreaField
                label="First message"
                value={message}
                onChange={setMessage}
                rows={5}
                hint={
                    opening === ''
                        ? 'Without a message the session waits until someone writes.'
                        : `The deployment begins with: “${opening}”. Your message follows.`
                }
            />
            <AttachedFiles attachments={attachments} />
            <div className={styles.attach}>
                <AttachButton attachments={attachments} />
            </div>
        </FormDialog>
    );
}
