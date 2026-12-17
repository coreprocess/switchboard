import { Button, MessageBar, MessageBarBody, makeStyles, Tag, TagGroup } from '@fluentui/react-components';
import { AttachRegular } from '@fluentui/react-icons';
import { useRef, useState } from 'react';
import { fileProblem } from './attachments.ts';

const useStyles = makeStyles({
    tags: { flexWrap: 'wrap', gap: '4px' },
    input: { display: 'none' },
});

export type Attachments = {
    files: File[];
    problems: string[];
    add: (files: Iterable<File>) => Promise<void>;
    remove: (index: number) => void;
    clear: () => void;
};

export function useAttachments(): Attachments {
    const [files, setFiles] = useState<File[]>([]);
    const [problems, setProblems] = useState<string[]>([]);
    return {
        files,
        problems,
        add: async (added) => {
            const checked = await Promise.all(
                [...added].map(async (file) => ({ file, problem: await fileProblem(file) }))
            );
            setFiles((before) => [...before, ...checked.flatMap(({ file, problem }) => (problem ? [] : [file]))]);
            setProblems(checked.flatMap(({ problem }) => problem ?? []));
        },
        remove: (index) => setFiles((before) => before.filter((_, position) => position !== index)),
        clear: () => {
            setFiles([]);
            setProblems([]);
        },
    };
}

export function AttachButton({ attachments, disabled }: { attachments: Attachments; disabled?: boolean }) {
    const styles = useStyles();
    const input = useRef<HTMLInputElement>(null);
    return (
        <>
            <Button
                icon={<AttachRegular />}
                appearance="subtle"
                disabled={disabled}
                onClick={() => input.current?.click()}
            >
                Attach
            </Button>
            <input
                ref={input}
                className={styles.input}
                type="file"
                multiple
                aria-label="Files to attach"
                onChange={(event) => {
                    attachments.add(event.target.files ?? []);
                    // so that the same file can be chosen again
                    event.target.value = '';
                }}
            />
        </>
    );
}

export function AttachedFiles({ attachments }: { attachments: Attachments }) {
    const styles = useStyles();
    const { files, problems, remove } = attachments;
    return (
        <>
            {files.length > 0 && (
                <TagGroup
                    className={styles.tags}
                    size="small"
                    aria-label="Attached files"
                    onDismiss={(_, data) => remove(Number(data.value))}
                >
                    {files.map((file, index) => (
                        <Tag
                            // the same file may be attached twice
                            key={`${index}-${file.name}`}
                            value={String(index)}
                            dismissible
                            dismissIcon={{ 'aria-label': `Remove ${file.name}` }}
                        >
                            {file.name}
                        </Tag>
                    ))}
                </TagGroup>
            )}
            {problems.map((problem) => (
                <MessageBar key={problem} intent="warning" layout="multiline">
                    <MessageBarBody>{problem}</MessageBarBody>
                </MessageBar>
            ))}
        </>
    );
}
