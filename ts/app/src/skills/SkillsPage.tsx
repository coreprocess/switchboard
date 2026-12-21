import { Button } from '@fluentui/react-components';
import { ArrowUploadRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Skill } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useNavigate } from 'react-router';
import { api } from '../api.ts';
import { skillsQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import type { Column } from '../ui/DataTable.tsx';
import { ListPage } from '../ui/ListPage.tsx';
import { Moment } from '../ui/Moment.tsx';
import { UploadDialog } from './UploadDialog.tsx';

const columns: Column<Skill>[] = [
    { label: 'Name', render: ({ name }) => name },
    { label: 'Description', render: ({ description }) => description },
    { label: 'Version', isNumber: true, render: ({ latest_version }) => latest_version },
    { label: 'Changed', render: ({ updated_at }) => <Moment time={updated_at} /> },
];

export function SkillsPage() {
    const navigate = useNavigate();
    const space = useSpace();
    const canConfigure = useCan('configure');
    const [isUploading, setIsUploading] = useState(false);
    return (
        <>
            <ListPage
                title="Skills"
                about="Folders with instructions and scripts that an agent reads when a task calls for them."
                actions={
                    canConfigure && (
                        <Button appearance="primary" icon={<ArrowUploadRegular />} onClick={() => setIsUploading(true)}>
                            Upload skill
                        </Button>
                    )
                }
                query={useQuery(skillsQuery(space.id))}
                columns={columns}
                rowKey={({ id }) => id}
                rowLink={({ id }) => `/skills/${id}`}
                rowText={(skill) => `${skill.name} ${skill.description} ${skill.id}`}
                empty="There are no skills yet."
            />
            {isUploading && (
                <UploadDialog
                    title="Upload a skill"
                    submitLabel="Upload"
                    submit={(files) => answer(api.POST('/v1/skills', { body: { space_id: space.id, files } }))}
                    onDone={({ id }) => navigate(`/skills/${id}`)}
                    onClose={() => setIsUploading(false)}
                />
            )}
        </>
    );
}
