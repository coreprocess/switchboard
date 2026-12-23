import { Button, makeStyles, Subtitle2, Tab, TabList } from '@fluentui/react-components';
import { AddRegular, DeleteRegular, EditRegular } from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { MemoryStore } from '@this/switchboard-api/types.ts';
import { useState } from 'react';
import { useParams, useSearchParams } from 'react-router';
import { AffectedNote, affectedNote } from '../affected/AffectedNote.tsx';
import { api } from '../api.ts';
import { memoriesQuery, memoryQuery, memoryStoreQuery } from '../queries.ts';
import { useCan } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { CopyableId } from '../ui/CopyableId.tsx';
import { FilePanes } from '../ui/FilePanes.tsx';
import { FileTree } from '../ui/FileTree.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { Page } from '../ui/Page.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { MemoryEditor } from './MemoryEditor.tsx';
import { MemoryHistory } from './MemoryHistory.tsx';
import { NewFileDialog } from './NewFileDialog.tsx';
import { StoreDialog } from './StoreDialog.tsx';

const parent = { label: 'Memory', to: '/memory' };

const useStyles = makeStyles({
    path: { margin: 0, overflowWrap: 'anywhere' },
    content: {
        display: 'flex',
        flexDirection: 'column',
        gap: '12px',
        '&[hidden]': { display: 'none' },
    },
});

type FileProps = { storeId: string; path: string; exists: boolean; canEdit: boolean };

function FileView({ storeId, path, exists, canEdit }: FileProps) {
    const styles = useStyles();
    const { quiet } = useLayoutStyles();
    const [chosen, setChosen] = useState<'content' | 'history'>('content');
    const memory = useQuery({ ...memoryQuery(storeId, path), enabled: exists });
    // what someone is writing here outlives the file and a look at its history
    const [hasDraft, setHasDraft] = useState(false);
    const hasContent = exists || hasDraft;
    const tab = hasContent ? chosen : 'history';
    return (
        <>
            <Subtitle2 as="h2" className={styles.path}>
                {path}
            </Subtitle2>
            {!hasContent && (
                <span className={quiet}>This file does not exist now. Its history shows what it held.</span>
            )}
            <TabList
                size="small"
                selectedValue={tab}
                onTabSelect={(_, data) => setChosen(data.value === 'history' ? 'history' : 'content')}
            >
                <Tab value="content" disabled={!hasContent}>
                    Content
                </Tab>
                <Tab value="history">History</Tab>
            </TabList>
            {hasContent && (
                <div className={styles.content} hidden={tab !== 'content'}>
                    <Loaded query={exists ? memory : { ...memory, error: null }}>
                        {(current) => (
                            <MemoryEditor
                                storeId={storeId}
                                memory={current}
                                isDeleted={!exists}
                                canEdit={canEdit}
                                onDraft={setHasDraft}
                            />
                        )}
                    </Loaded>
                </div>
            )}
            {tab === 'history' && (
                <MemoryHistory
                    storeId={storeId}
                    path={path}
                    current={exists ? memory.data : undefined}
                    canEdit={canEdit && (!exists || memory.data !== undefined)}
                />
            )}
        </>
    );
}

function StoreView({ store }: { store: MemoryStore }) {
    const { quiet } = useLayoutStyles();
    const [params, setParams] = useSearchParams();
    const path = params.get('path') ?? undefined;
    const canEdit = useCan('configure');
    const [isAdding, setIsAdding] = useState(false);
    // the store as it was when the person began to change it
    const [edited, setEdited] = useState<MemoryStore>();
    const files = useQuery(memoriesQuery(store.id));
    const id = { path: { id: store.id } };
    const show = (chosen: string) => setParams({ path: chosen });
    return (
        <Page
            title={store.name}
            parent={parent}
            about={
                <>
                    {store.description && <div>{store.description}</div>}
                    <CopyableId id={store.id} />
                </>
            }
            actions={
                canEdit && (
                    <>
                        <Button appearance="primary" icon={<AddRegular />} onClick={() => setIsAdding(true)}>
                            New file
                        </Button>
                        <Button icon={<EditRegular />} onClick={() => setEdited(store)}>
                            Change
                        </Button>
                        <ConfirmButton
                            label="Delete"
                            icon={<DeleteRegular />}
                            question={`Delete the memory store “${store.name}”?`}
                            consequence={(queries) =>
                                affectedNote(
                                    queries,
                                    'memory-stores',
                                    store.id,
                                    'They lose it at once and are told so. All of its files are removed for good.'
                                )
                            }
                            action={() => answer(api.DELETE('/v1/memory-stores/{id}', { params: id }))}
                            leaveTo={parent.to}
                        />
                    </>
                )
            }
        >
            <Loaded query={files}>
                {(memories) => {
                    const paths = memories.map((memory) => memory.path);
                    return (
                        <FilePanes
                            files={
                                paths.length === 0 ? (
                                    <span className={quiet}>The store is empty.</span>
                                ) : (
                                    <FileTree label="Files" paths={paths} selected={path} onSelect={show} />
                                )
                            }
                        >
                            {path === undefined ? (
                                <span className={quiet}>Choose a file to read it.</span>
                            ) : (
                                <FileView
                                    key={path}
                                    storeId={store.id}
                                    path={path}
                                    exists={paths.includes(path)}
                                    canEdit={canEdit}
                                />
                            )}
                        </FilePanes>
                    );
                }}
            </Loaded>
            {isAdding && (
                <NewFileDialog
                    storeId={store.id}
                    onDone={(memory) => show(memory.path)}
                    onClose={() => setIsAdding(false)}
                />
            )}
            {edited !== undefined && (
                <StoreDialog
                    title={`Change “${edited.name}”`}
                    submitLabel="Save"
                    store={edited}
                    notice={
                        <AffectedNote kind="memory-stores" id={store.id}>
                            Agents that have it see the new name and description from their next step on.
                        </AffectedNote>
                    }
                    submit={(spec) => {
                        const body = { ...spec, expected_updated_at: edited.updated_at };
                        return answer(api.PUT('/v1/memory-stores/{id}', { params: id, body }));
                    }}
                    onClose={() => setEdited(undefined)}
                />
            )}
        </Page>
    );
}

export function MemoryStorePage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(memoryStoreQuery(id))} parent={parent}>
            {(store) => (
                <OfSpace spaceId={store.space_id}>
                    <StoreView key={store.id} store={store} />
                </OfSpace>
            )}
        </Loaded>
    );
}
