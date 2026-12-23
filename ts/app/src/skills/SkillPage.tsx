import { Button, makeStyles, Subtitle2 } from '@fluentui/react-components';
import { ArrowDownloadRegular, ArrowUploadRegular, DeleteRegular, HistoryRegular } from '@fluentui/react-icons';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { EncodedFile, Skill } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useParams, useSearchParams } from 'react-router';
import { AffectedNote, affectedNote } from '../affected/AffectedNote.tsx';
import { api } from '../api.ts';
import { skillFilesQuery, skillQuery } from '../queries.ts';
import { useCan } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { CodeBlock } from '../ui/CodeBlock.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { CopyableId } from '../ui/CopyableId.tsx';
import { download } from '../ui/download.ts';
import { FilePanes } from '../ui/FilePanes.tsx';
import { FileTree } from '../ui/FileTree.tsx';
import { ChoiceField } from '../ui/fields.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { Moment } from '../ui/Moment.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { fromBase64, textContent } from './skillFiles.ts';
import { UploadDialog } from './UploadDialog.tsx';

const parent = { label: 'Skills', to: '/skills' };

const useStyles = makeStyles({
    path: { margin: 0, flex: 1, overflowWrap: 'anywhere' },
    version: { width: '200px' },
});

function FileView({ file }: { file: EncodedFile }) {
    const styles = useStyles();
    const { rowCentered, quiet } = useLayoutStyles();
    const text = textContent(file);
    const save = () => download(file.path.split('/').at(-1) ?? file.path, new Blob([fromBase64(file.content)]));
    return (
        <>
            <div className={rowCentered}>
                <Subtitle2 as="h2" className={styles.path}>
                    {file.path}
                </Subtitle2>
                <Button size="small" icon={<ArrowDownloadRegular />} onClick={save}>
                    Download
                </Button>
            </div>
            {text === undefined ? (
                <span className={quiet}>This file is not text.</span>
            ) : (
                <CodeBlock key={file.path} label="Content" text={text} />
            )}
        </>
    );
}

function SkillView({ skill }: { skill: Skill }) {
    const styles = useStyles();
    const { row } = useLayoutStyles();
    const queries = useQueryClient();
    const notify = useNotify();
    const canConfigure = useCan('configure');
    const [params, setParams] = useSearchParams();
    // the version the upload is based on, as the person saw it
    const [uploadBase, setUploadBase] = useState<number>();
    const latest = skill.latest_version;
    const version = Number(params.get('version')) || latest;
    const path = params.get('path') ?? 'SKILL.md';
    const ids = { path: { id: skill.id } };
    const save = (files: EncodedFile[], based_on: number) =>
        answer(api.PUT('/v1/skills/{id}', { params: ids, body: { files, based_on } }));
    const versions = Array.from({ length: latest }, (_, index) => String(latest - index));
    return (
        <Page
            title={skill.name}
            parent={parent}
            about={
                <>
                    <div>{skill.description}</div>
                    Changed <Moment time={skill.updated_at} /> · <CopyableId id={skill.id} />
                </>
            }
            actions={
                canConfigure && (
                    <>
                        <Button
                            appearance="primary"
                            icon={<ArrowUploadRegular />}
                            onClick={() => setUploadBase(latest)}
                        >
                            Upload new version
                        </Button>
                        <ConfirmButton
                            label="Delete"
                            icon={<DeleteRegular />}
                            question={`Delete the skill “${skill.name}”?`}
                            consequence={(queries) =>
                                affectedNote(
                                    queries,
                                    'skills',
                                    skill.id,
                                    'They lose it at once and are told so. All of its versions are removed for good.'
                                )
                            }
                            action={() => answer(api.DELETE('/v1/skills/{id}', { params: ids }))}
                            leaveTo={parent.to}
                        />
                    </>
                )
            }
        >
            <div className={row}>
                <ChoiceField
                    className={styles.version}
                    label="Version"
                    choices={versions.map((number) => ({
                        value: number,
                        label: number === String(latest) ? `${number} (newest)` : number,
                    }))}
                    value={String(version)}
                    onChange={(number) => setParams({ version: number, path }, { replace: true })}
                />
                {canConfigure && version !== latest && (
                    <ConfirmButton
                        label="Restore as new version"
                        icon={<HistoryRegular />}
                        question={`Restore version ${version} of “${skill.name}”?`}
                        consequence={(queries) =>
                            affectedNote(
                                queries,
                                'skills',
                                skill.id,
                                `Its files are saved again as version ${latest + 1}, and agents use them from their next step on. No version is lost.`
                            )
                        }
                        action={async () =>
                            save(await queries.ensureQueryData(skillFilesQuery(skill.id, version)), latest)
                        }
                        onDone={() => {
                            notify(`Restored version ${version}`);
                            setParams({}, { replace: true });
                        }}
                    />
                )}
            </div>
            <Loaded query={useQuery(skillFilesQuery(skill.id, version))}>
                {(files) => {
                    const file = files.find((one) => one.path === path) ?? files[0];
                    return (
                        <FilePanes
                            files={
                                <FileTree
                                    key={version}
                                    label="Files"
                                    paths={files.map((one) => one.path)}
                                    selected={file?.path}
                                    onSelect={(chosen) => setParams({ version: String(version), path: chosen })}
                                />
                            }
                        >
                            {file !== undefined && <FileView file={file} />}
                        </FilePanes>
                    );
                }}
            </Loaded>
            {uploadBase !== undefined && (
                <UploadDialog
                    title={`New version of “${skill.name}”`}
                    notice={
                        <AffectedNote kind="skills" id={skill.id}>
                            Agents that have it use the new version from their next step on.
                        </AffectedNote>
                    }
                    submitLabel="Upload"
                    submit={(files) => save(files, uploadBase)}
                    onDone={({ latest_version }) => {
                        notify(
                            latest_version === uploadBase ? 'Nothing changed' : `Saved as version ${latest_version}`
                        );
                        setParams({}, { replace: true });
                    }}
                    onClose={() => setUploadBase(undefined)}
                />
            )}
        </Page>
    );
}

export function SkillPage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(skillQuery(id))} parent={parent}>
            {(skill) => (
                <OfSpace spaceId={skill.space_id}>
                    <SkillView key={skill.id} skill={skill} />
                </OfSpace>
            )}
        </Loaded>
    );
}
