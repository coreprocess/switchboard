import { Button, MessageBar, MessageBarBody, makeStyles, mergeClasses } from '@fluentui/react-components';
import { FolderOpenRegular } from '@fluentui/react-icons';
import type { EncodedFile, Skill } from '@this/switchboard-api/types.ts';
import { type ReactNode, useRef, useState } from 'react';
import { CodeBlock } from '../ui/CodeBlock.tsx';
import { FormDialog } from '../ui/FormDialog.tsx';
import { formatBytes } from '../ui/format.ts';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { encodeFiles, type FolderFile, folderFiles } from './skillFiles.ts';

const MAIN_FILE = 'SKILL.md';

const useStyles = makeStyles({ input: { display: 'none' }, choose: { alignSelf: 'flex-start' } });

type Props = {
    title: string;
    submitLabel: string;
    /** Who feels the change. */
    notice?: ReactNode;
    submit: (files: EncodedFile[]) => Promise<Skill>;
    onDone: (skill: Skill) => void;
    onClose: () => void;
};

/** Takes a whole folder and shows what is in it before it is sent. */
export function UploadDialog({ title, submitLabel, notice, submit, onDone, onClose }: Props) {
    const styles = useStyles();
    const { flush, quiet } = useLayoutStyles();
    const input = useRef<HTMLInputElement>(null);
    const [files, setFiles] = useState<FolderFile[]>([]);
    const size = files.reduce((sum, { file }) => sum + file.size, 0);
    const send = async () => {
        if (files.length === 0) {
            throw new Error('Choose a folder first.');
        }
        return submit(await encodeFiles(files));
    };
    return (
        <FormDialog title={title} submitLabel={submitLabel} submit={send} onDone={onDone} onClose={onClose}>
            <p className={mergeClasses(flush, quiet)}>
                A skill is a folder with a file {MAIN_FILE} at its top, which begins with the skill’s name and
                description.
            </p>
            {notice !== undefined && <p className={flush}>{notice}</p>}
            <Button className={styles.choose} icon={<FolderOpenRegular />} onClick={() => input.current?.click()}>
                Choose a folder
            </Button>
            <input
                ref={input}
                className={styles.input}
                type="file"
                webkitdirectory=""
                aria-label="Folder of the skill"
                onChange={(event) => setFiles(folderFiles(event.target.files ?? []))}
            />
            {files.length > 0 && (
                <>
                    <p className={flush}>
                        {files.length === 1 ? '1 file' : `${files.length} files`}, {formatBytes(size)}
                    </p>
                    <CodeBlock label="Files" text={files.map(({ path }) => path).join('\n')} />
                    {!files.some(({ path }) => path === MAIN_FILE) && (
                        <MessageBar intent="warning" layout="multiline">
                            <MessageBarBody>
                                There is no {MAIN_FILE} at the top of this folder. Choose the folder that contains it.
                            </MessageBarBody>
                        </MessageBar>
                    )}
                </>
            )}
        </FormDialog>
    );
}
